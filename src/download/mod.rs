//! Downloading: `telluride <URL>` and `telluride -a <URL>`.
//!
//! The default mode mirrors yt-dlp's `bestvideo*+bestaudio/best` (video and
//! audio streams merged by [`crate::container`], pure Rust, else the best muxed
//! file); `-a` mirrors `bestaudio/best`: the best audio stream is saved as it
//! is (MP3 copied through, AAC as `.m4a`, Opus as `.webm`/`.opus`), never
//! transcoded, so the extension is not always `mp3` (see [`audio_ext`]).
//! Everything printed follows yt-dlp's wording because FrostWire's
//! `TellurideParser` reads it (see [`progress`]).
//!
//! # Pipeline
//!
//! ```text
//!   Info.formats
//!     │ expand_manifests   bare .m3u8/.mpd URLs -> the streams they list
//!     ▼                    (formats::m3u8 / formats::mpd)
//!   select::choose / choose_audio ──▶ Plan::Single(fmt) | Plan::Merge{video,audio}
//!     │
//!     ▼ per format, by select::protocol_of
//!   Http : transfer::download_file     (resume, retries, ranged chunks)
//!   Hls  : hls::plan  ─┐
//!   Dash : dash::plan ─┴▶ fragments::download_fragments (concatenate,
//!                          AES-128 decrypt, skip 404/410 fragments)
//!     │
//!     ▼
//!   Merge : container::merge (video + audio -> <name>.<ext>, halves deleted;
//!           ffmpeg::merge only for pairs the pure-Rust code refuses)
//!   Audio : the stream as it is (audio_ext names it), or container::extract_audio_file
//!   Hls   : FixupM3u8 (container::remux_ts_file, MPEG-TS -> MP4; ffmpeg only
//!           for streams the demuxer refuses)
//! ```
//!
//! Output file names come from [`filename`]; every line printed while this
//! runs is built by [`progress`] (see its format contract).
//!
//! # Modules
//!
//! - [`select`]: which format (or video+audio pair) to download.
//! - [`transfer`]: one HTTP file, resumable, with retries and throttling.
//! - [`hls`] and [`dash`]: turn a manifest format into fragment jobs.
//! - [`fragments`]: download fragment jobs into one file.
//! - [`ffmpeg`]: locate and drive the system ffmpeg (mp3 extraction, and the
//!   fallback for the rare merge or remux the pure-Rust code refuses).
//! - [`crate::container`]: MP4, WebM/Matroska and MPEG-TS in pure Rust.
//! - [`filename`]: yt-dlp-compatible output names.
//! - [`progress`]: the `[download]` lines FrostWire parses.

pub mod dash;
pub mod ffmpeg;
pub mod filename;
pub mod fragments;
pub mod hls;
pub mod progress;
pub mod select;
pub mod transfer;

use crate::container;
use crate::error::{Error, Result};
use crate::extractor::Context;
use crate::formats::m3u8::{parse_master, M3u8Options};
use crate::formats::mpd::{parse_mpd, MpdOptions};
use crate::http::Fetcher;
use crate::model::{Format, Info};
use progress::Reporter;
use select::{Plan, Protocol};
use std::io::Write;
use std::path::{Path, PathBuf};
use transfer::{Job, TransferConfig};

/// Where files go and which tools to use: everything [`download_with`] needs
/// besides the extracted [`Info`].
///
/// ```
/// use telluride::download::Config;
/// let cfg = Config::from_env();
/// assert_eq!(cfg.dir, std::path::PathBuf::from("."));
/// assert!(cfg.skip_unavailable_fragments);
/// ```
#[derive(Debug, Clone)]
pub struct Config {
    /// Output directory; FrostWire sets the process cwd, so `.`.
    pub dir: PathBuf,
    /// The ffmpeg binary, if one was found. Needed for `-a` (mp3) and as the
    /// fallback for merges and HLS fix-ups the pure-Rust container code
    /// refuses; ordinary downloads never touch it.
    pub ffmpeg: Option<PathBuf>,
    /// HTTP transfer knobs.
    pub transfer: TransferConfig,
    /// Skip HLS/DASH media fragments that answer 404/410 (yt-dlp's default)
    /// instead of failing the download.
    pub skip_unavailable_fragments: bool,
}

impl Config {
    /// The cwd, the ffmpeg next to the executable or on `PATH` (see
    /// [`ffmpeg::find_ffmpeg`]), default knobs.
    pub fn from_env() -> Self {
        Config {
            dir: PathBuf::from("."),
            ffmpeg: ffmpeg::find_ffmpeg(),
            transfer: TransferConfig::default(),
            skip_unavailable_fragments: true,
        }
    }

    /// How a file of this directory is named in output lines: bare names for
    /// the cwd, like yt-dlp.
    fn path(&self, name: &str) -> PathBuf {
        if self.dir == Path::new(".") {
            PathBuf::from(name)
        } else {
            self.dir.join(name)
        }
    }
}

/// Downloads the best format of `info` into the current directory, printing
/// `[download] Destination:` and progress lines to `out`.
///
/// `audio_only` selects `-a` behaviour: the best audio stream saved as it is
/// (see [`audio_ext`]; nothing is transcoded). Otherwise the best video and best audio are fetched
/// separately and merged in pure Rust (or the best muxed file is saved when
/// there are no separate streams, or nothing can join them). The saved file is named
/// `<title>-[<id>].<ext>` (see [`filename::output_filename`]); an existing
/// complete file is not downloaded again.
///
/// # Errors
/// [`Error::Download`], [`Error::Io`], [`Error::Postprocessing`] and friends;
/// the caller prints them as `ERROR: ...`.
pub fn download<W: Write>(
    ctx: &Context<'_>,
    info: &Info,
    audio_only: bool,
    out: &mut W,
) -> Result<()> {
    download_with(ctx, info, audio_only, out, &Config::from_env())
}

/// [`download`] with explicit [`Config`] (tests use a temp directory, a mock
/// fetcher and a fake ffmpeg).
///
/// Manifest-level formats are expanded first so that an HLS master playlist
/// offered as a single format still yields separate video and audio streams.
///
/// # Errors
/// As [`download`]; "Requested format is not available" when nothing in
/// `info` can be downloaded.
pub fn download_with<W: Write>(
    ctx: &Context<'_>,
    info: &Info,
    audio_only: bool,
    out: &mut W,
    cfg: &Config,
) -> Result<()> {
    let mut rep = Reporter::new(out, cfg.transfer.progress_interval);
    let info = &expand_manifests(ctx.fetcher, info)?;
    if audio_only {
        download_audio(ctx.fetcher, info, cfg, &mut rep)
    } else {
        download_video(ctx.fetcher, info, cfg, &mut rep)
    }
}

/// yt-dlp's wording for "nothing to download", which FrostWire shows.
fn no_format() -> Error {
    Error::Download("Requested format is not available".to_string())
}

/// The default mode: either download one muxed file, or a video and an audio
/// stream and merge them. A pair the pure-Rust merge refuses is merged by
/// ffmpeg when there is one; without it the best muxed file is taken, with
/// yt-dlp's warning.
fn download_video(
    fetcher: &dyn Fetcher,
    info: &Info,
    cfg: &Config,
    rep: &mut Reporter<'_>,
) -> Result<()> {
    let has_ffmpeg = cfg.ffmpeg.is_some();
    let joinable =
        |v: &Format, a: &Format, ext: &str| has_ffmpeg || select::native_merge_supported(v, a, ext);
    let plan = select::choose_with(info, &joinable).ok_or_else(no_format)?;
    if matches!(plan, Plan::Single(_))
        && matches!(select::choose(info, true), Some(Plan::Merge { .. }))
    {
        rep.line(
            "WARNING: ffmpeg not found. The downloaded format may not be the best available. \
             Installing ffmpeg is strongly recommended: https://github.com/yt-dlp/yt-dlp#dependencies",
        );
    }
    match plan {
        Plan::Single(fmt) => {
            let name = filename::output_filename(&info.title, &info.id, saved_ext(&fmt));
            fetch_format(fetcher, info, &fmt, &cfg.path(&name), cfg, rep)?;
            Ok(())
        }
        Plan::Merge { video, audio, ext } => {
            merge_formats(fetcher, info, (&*video, &*audio, &ext), cfg, rep)
        }
    }
}

/// Downloads both halves as `<name>.f<id>.<ext>`, merges them into `<name>.<ext>`
/// and removes the halves.
fn merge_formats(
    fetcher: &dyn Fetcher,
    info: &Info,
    (video, audio, ext): (&Format, &Format, &str),
    cfg: &Config,
    rep: &mut Reporter<'_>,
) -> Result<()> {
    let final_name = filename::output_filename(&info.title, &info.id, ext);
    let final_path = cfg.path(&final_name);
    let mut parts = Vec::new();
    for fmt in [video, audio] {
        let name = filename::output_filename(&info.title, &info.id, saved_ext(fmt));
        let part = cfg.path(&filename::prepend_extension(
            &name,
            &format!("f{}", fmt.format_id),
        ));
        fetch_format(fetcher, info, fmt, &part, cfg, rep)?;
        parts.push(part);
    }
    rep.line(&format!("[Merger] Merging formats into \"{final_name}\""));
    let temp = cfg.path(&filename::replace_extension(
        &final_name,
        &format!("temp.{ext}"),
    ));
    let merged = join(&parts[0], &parts[1], &temp, ext, cfg.ffmpeg.as_deref());
    if let Err(e) = merged {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    std::fs::rename(&temp, &final_path)?;
    for part in &parts {
        rep.line(&format!("Deleting original file {}", part.display()));
        let _ = std::fs::remove_file(part);
    }
    Ok(())
}

/// Joins a video file and an audio file into `out` (a `ext` container) in pure
/// Rust; when [`container::merge_files`] refuses the pair or fails, ffmpeg gets
/// one try if it is installed. Without ffmpeg a refused pair reports
/// [`ffmpeg::missing`] (installing ffmpeg would fix it) and any other failure
/// reports its own text.
fn join(video: &Path, audio: &Path, out: &Path, ext: &str, ffmpeg: Option<&Path>) -> Result<()> {
    let native = match container::Target::from_ext(ext) {
        Some(target) => container::merge_files(video, audio, out, target),
        None => Err(container::MuxError::Unsupported(format!(
            "the {ext} container"
        ))),
    };
    let Err(e) = native else {
        return Ok(());
    };
    let _ = std::fs::remove_file(out);
    match (ffmpeg, e) {
        (Some(ff), _) => ffmpeg::merge(ff, video, audio, out),
        (None, container::MuxError::Unsupported(_)) => Err(ffmpeg::missing()),
        (None, other) => Err(other.into()),
    }
}

/// The extension an audio file is saved with, by what it holds, so the name
/// never lies about the content: MP3 stays `mp3`, any MP4-family container
/// (also the MP4 that an HLS or DASH audio stream is rewrapped into) is `m4a`,
/// WebM audio is `webm`, and everything else (`ogg`, `opus`, `flac`, `wav`,
/// `aac`, `mka`, ...) keeps its own extension. Nothing is ever transcoded, so
/// the extension is **not always `mp3`**.
///
/// ```
/// use telluride::download::audio_ext;
/// use telluride::model::Format;
/// let mut f = Format::new("a", "https://e.example/a.mp3", "mp3");
/// f.acodec = "mp3".into();
/// assert_eq!(audio_ext(&f), "mp3");
/// let mut f = Format::new("a", "https://e.example/a.mp4", "mp4");
/// f.acodec = "mp4a.40.2".into();
/// assert_eq!(audio_ext(&f), "m4a");
/// let f = Format::new("a", "https://e.example/a.webm", "webm");
/// assert_eq!(audio_ext(&f), "webm");
/// let f = Format::new("a", "https://e.example/a.opus", "opus");
/// assert_eq!(audio_ext(&f), "opus");
/// ```
pub fn audio_ext(fmt: &Format) -> String {
    let ext = saved_ext(fmt).to_ascii_lowercase();
    let mp3_codec = fmt.acodec.to_ascii_lowercase().starts_with("mp3");
    match ext.as_str() {
        "mp3" | "mpga" => "mp3".to_string(),
        // the stream behind a playlist: MPEG audio is a plain .mp3, the rest is rewrapped as MP4
        "mp4" if mp3_codec && select::protocol_of(fmt) != Protocol::Http => "mp3".to_string(),
        "m4a" | "mp4" | "m4b" | "m4p" | "m4r" | "m4v" | "mov" | "isma" | "ismv" => {
            "m4a".to_string()
        }
        "webm" | "weba" => "webm".to_string(),
        "" => "m4a".to_string(),
        other => other.to_string(),
    }
}

/// True when the chosen stream holds only sound, so saving it is all there is
/// to do: no video codec, or an extension that only audio files have.
fn audio_only_stream(fmt: &Format) -> bool {
    const AUDIO_EXTS: [&str; 12] = [
        "mp3", "m4a", "m4b", "opus", "ogg", "oga", "flac", "wav", "aac", "weba", "mka", "mpga",
    ];
    !fmt.has_video() || AUDIO_EXTS.contains(&fmt.ext.to_ascii_lowercase().as_str())
}

/// `-a` mode: the best audio stream, saved as it is. An audio-only stream is
/// downloaded under its truthful extension ([`audio_ext`]): an MP3 is copied
/// through untouched, AAC stays `.m4a`, Opus stays `.webm` or `.opus`; nothing
/// is decoded or encoded. When the site only has muxed files, the whole file
/// is downloaded and its audio track is copied out in pure Rust
/// ([`container::extract_audio_file`]), printing `[ExtractAudio] Destination:`
/// like yt-dlp does when the final file differs from the download.
fn download_audio(
    fetcher: &dyn Fetcher,
    info: &Info,
    cfg: &Config,
    rep: &mut Reporter<'_>,
) -> Result<()> {
    rep.line("Audio-only download.");
    let fmt = select::choose_audio(info).ok_or_else(no_format)?;
    if audio_only_stream(&fmt) {
        let name = filename::output_filename(&info.title, &info.id, &audio_ext(&fmt));
        fetch_format(fetcher, info, &fmt, &cfg.path(&name), cfg, rep)?;
        return Ok(());
    }
    // a muxed file: download it next to the name the audio will get, then copy the sound out
    let video_name = filename::output_filename(&info.title, &info.id, saved_ext(&fmt));
    let src = cfg.path(&filename::prepend_extension(
        &video_name,
        &format!("f{}", fmt.format_id),
    ));
    fetch_format(fetcher, info, &fmt, &src, cfg, rep)?;
    let temp = cfg.path(&filename::replace_extension(&video_name, "temp.audio"));
    let target = match container::extract_audio_file(&src, &temp) {
        Ok(target) => target,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            return Err(e.into());
        }
    };
    let ext = match target {
        container::Target::Mp4 => "m4a",
        container::Target::WebM => "webm",
        container::Target::Matroska => "mka",
    };
    let final_name = filename::replace_extension(&video_name, ext);
    let dest = cfg.path(&final_name);
    rep.line(&format!("[ExtractAudio] Destination: {}", dest.display()));
    std::fs::rename(&temp, &dest)?;
    rep.line(&format!(
        "Deleting original file {} (pass -k to keep)",
        src.display()
    ));
    let _ = std::fs::remove_file(&src);
    Ok(())
}

/// Replaces manifest-level formats (a bare `.m3u8` or `.mpd` URL, as the
/// generic extractor lists them) by the streams the manifest describes, so the
/// default selection can pick and merge the best video and audio.
fn expand_manifests(fetcher: &dyn Fetcher, info: &Info) -> Result<Info> {
    let mut out = info.clone();
    out.formats.clear();
    for fmt in &info.formats {
        let headers = transfer::merge_headers(&info.http_headers, &fmt.http_headers);
        match (select::protocol_of(fmt), fmt.ext.as_str()) {
            (Protocol::Hls, "m3u8") => {
                let (url, text) = hls::fetch_text(fetcher, &fmt.url, &headers, "m3u8")?;
                let base = crate::url::Url::parse(&url)?;
                let master = parse_master(&text, &base, &M3u8Options::default())?;
                out.formats
                    .extend(master.formats.into_iter().map(|m| carry(fmt, m.format)));
            }
            (Protocol::Dash, "mpd") => {
                let (url, text) = hls::fetch_text(fetcher, &fmt.url, &headers, "MPD")?;
                let base = crate::url::Url::parse(&url)?;
                let mpd = parse_mpd(&text, &base, &MpdOptions::default())?;
                out.formats
                    .extend(mpd.usable().map(|m| carry(fmt, m.format.clone())));
            }
            _ => out.formats.push(fmt.clone()),
        }
    }
    Ok(out)
}

/// An expanded stream inherits the headers of the manifest format.
fn carry(parent: &Format, mut f: Format) -> Format {
    f.http_headers = transfer::merge_headers(&parent.http_headers, &f.http_headers);
    f
}

/// The container a format is saved as: manifests say `m3u8`/`mpd`, the
/// downloaded media is mp4.
fn saved_ext(fmt: &Format) -> &str {
    match (select::protocol_of(fmt), fmt.ext.as_str()) {
        (Protocol::Hls | Protocol::Dash, "m3u8" | "mpd") => "mp4",
        (_, ext) => ext,
    }
}

/// Downloads the HLS stream of `fmt` to `dest` and fixes up the container.
fn fetch_hls(
    fetcher: &dyn Fetcher,
    fmt: &Format,
    headers: &std::collections::BTreeMap<String, String>,
    dest: &Path,
    cfg: &Config,
    on_missing: fragments::OnMissing,
    rep: &mut Reporter<'_>,
) -> Result<u64> {
    let jobs = hls::plan(fetcher, &fmt.url, headers)?;
    let n = fragments::download_fragments(
        fetcher,
        &jobs,
        headers,
        dest,
        &cfg.transfer,
        on_missing,
        rep,
    )?;
    fixup_m3u8(cfg, dest, rep);
    Ok(n)
}

/// Downloads one format to `dest` with the downloader for its protocol.
fn fetch_format(
    fetcher: &dyn Fetcher,
    info: &Info,
    fmt: &Format,
    dest: &Path,
    cfg: &Config,
    rep: &mut Reporter<'_>,
) -> Result<u64> {
    let headers = transfer::merge_headers(&info.http_headers, &fmt.http_headers);
    let on_missing = if cfg.skip_unavailable_fragments {
        fragments::OnMissing::Skip
    } else {
        fragments::OnMissing::Fail
    };
    match select::protocol_of(fmt) {
        Protocol::Http => {
            let job = Job {
                url: &fmt.url,
                headers: &headers,
                chunk_size: fmt.http_chunk_size,
                dest,
            };
            match transfer::download_file(fetcher, &job, &cfg.transfer, rep) {
                // the link is a stream behind a .mp4 name: download it as one
                Err(Error::Download(m)) if m == transfer::PLAYLIST_MESSAGE => {
                    fetch_hls(fetcher, fmt, &headers, dest, cfg, on_missing, rep)
                }
                other => other,
            }
        }
        Protocol::Hls | Protocol::Dash if transfer::already_downloaded(dest, rep).is_some() => {
            Ok(transfer::len_of(dest))
        }
        Protocol::Hls => fetch_hls(fetcher, fmt, &headers, dest, cfg, on_missing, rep),
        Protocol::Dash => {
            let jobs = dash::plan(fetcher, fmt, &headers)?;
            fragments::download_fragments(
                fetcher,
                &jobs,
                &headers,
                dest,
                &cfg.transfer,
                on_missing,
                rep,
            )
        }
        other => Err(Error::Unsupported(format!(
            "{other:?} formats cannot be downloaded"
        ))),
    }
}

/// yt-dlp's `FFmpegFixupM3u8PP`: HLS segments are usually MPEG-TS, which does
/// not belong in an `.mp4`; remux it (no re-encoding) in pure Rust. A stream
/// the demuxer refuses (HEVC, MP3, AC-3, ...) goes to ffmpeg when installed;
/// otherwise the file stays as downloaded, with a warning.
fn fixup_m3u8(cfg: &Config, dest: &Path, rep: &mut Reporter<'_>) {
    let in_mp4_family = dest
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e, "mp4" | "m4a" | "mov" | "m4v"));
    if !in_mp4_family || !ffmpeg::looks_like_mpegts(dest) {
        return;
    }
    rep.line(&format!(
        "[FixupM3u8] Fixing MPEG-TS in MP4 container of \"{}\"",
        dest.display()
    ));
    let mut temp = dest.as_os_str().to_os_string();
    temp.push(".fixup.mp4");
    let temp = PathBuf::from(temp);
    let native = container::remux_ts_file(dest, &temp);
    if native.is_ok() && std::fs::rename(&temp, dest).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&temp);
    let refused = matches!(native, Err(container::MuxError::Unsupported(_)));
    match cfg.ffmpeg.as_deref() {
        Some(ff) => {
            if ffmpeg::remux_ts_to_mp4(ff, dest, &temp).is_ok()
                && std::fs::rename(&temp, dest).is_ok()
            {
                return;
            }
            let _ = std::fs::remove_file(&temp);
            rep.line("WARNING: could not fix the MPEG-TS container; keeping the file as downloaded");
        }
        None if refused => rep.line(
            "WARNING: ffmpeg not found. The downloaded HLS file is MPEG-TS inside an .mp4 name; install ffmpeg to fix the container",
        ),
        None => rep.line("WARNING: could not fix the MPEG-TS container; keeping the file as downloaded"),
    }
}
