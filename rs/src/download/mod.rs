//! Downloading: `telluride <URL>` and `telluride -a <URL>`.
//!
//! The default mode mirrors yt-dlp's `bestvideo*+bestaudio/best` (video and
//! audio streams merged by the system ffmpeg, else the best muxed file); `-a`
//! mirrors `bestaudio/best` plus `FFmpegExtractAudio` to mp3/192. Everything
//! printed follows yt-dlp's wording because FrostWire's `TellurideParser`
//! reads it (see [`progress`]).

pub mod ffmpeg;
pub mod filename;
pub mod progress;
pub mod select;
pub mod transfer;

use crate::error::{Error, Result};
use crate::extractor::Context;
use crate::http::Fetcher;
use crate::model::{Format, Info};
use progress::Reporter;
use select::{Plan, Protocol};
use std::io::Write;
use std::path::{Path, PathBuf};
use transfer::{Job, TransferConfig};

/// Where files go and which tools to use.
#[derive(Debug, Clone)]
pub struct Config {
    /// Output directory; FrostWire sets the process cwd, so `.`.
    pub dir: PathBuf,
    /// The ffmpeg binary, if one was found.
    pub ffmpeg: Option<PathBuf>,
    /// HTTP transfer knobs.
    pub transfer: TransferConfig,
}

impl Config {
    /// The cwd, the ffmpeg next to the executable or on `PATH`, default knobs.
    pub fn from_env() -> Self {
        Config {
            dir: PathBuf::from("."),
            ffmpeg: ffmpeg::find_ffmpeg(),
            transfer: TransferConfig::default(),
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

/// [`download`] with explicit [`Config`] (tests use a temp directory).
pub fn download_with<W: Write>(
    ctx: &Context<'_>,
    info: &Info,
    audio_only: bool,
    out: &mut W,
    cfg: &Config,
) -> Result<()> {
    let mut rep = Reporter::new(out, cfg.transfer.progress_interval);
    if audio_only {
        download_audio(ctx.fetcher, info, cfg, &mut rep)
    } else {
        download_video(ctx.fetcher, info, cfg, &mut rep)
    }
}

fn no_format() -> Error {
    Error::Download("Requested format is not available".to_string())
}

fn download_video(
    fetcher: &dyn Fetcher,
    info: &Info,
    cfg: &Config,
    rep: &mut Reporter<'_>,
) -> Result<()> {
    if cfg.ffmpeg.is_none() {
        rep.line(
            "WARNING: ffmpeg not found. The downloaded format may not be the best available. \
             Installing ffmpeg is strongly recommended: https://github.com/yt-dlp/yt-dlp#dependencies",
        );
    }
    match select::choose(info, cfg.ffmpeg.is_some()).ok_or_else(no_format)? {
        Plan::Single(fmt) => {
            let name = filename::output_filename(&info.title, &info.id, &fmt.ext);
            fetch_format(fetcher, info, &fmt, &cfg.path(&name), cfg, rep)?;
            Ok(())
        }
        Plan::Merge { video, audio, ext } => {
            let ffmpeg = cfg.ffmpeg.as_deref().ok_or_else(ffmpeg::missing)?;
            merge_formats(fetcher, info, (&*video, &*audio, &ext), ffmpeg, cfg, rep)
        }
    }
}

/// Downloads both halves as `<name>.f<id>.<ext>`, merges them into `<name>.<ext>`
/// and removes the halves.
fn merge_formats(
    fetcher: &dyn Fetcher,
    info: &Info,
    (video, audio, ext): (&Format, &Format, &str),
    ffmpeg: &Path,
    cfg: &Config,
    rep: &mut Reporter<'_>,
) -> Result<()> {
    let final_name = filename::output_filename(&info.title, &info.id, ext);
    let final_path = cfg.path(&final_name);
    let mut parts = Vec::new();
    for fmt in [video, audio] {
        let name = filename::output_filename(&info.title, &info.id, &fmt.ext);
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
    let merged = ffmpeg::merge(ffmpeg, &parts[0], &parts[1], &temp);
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

fn download_audio(
    fetcher: &dyn Fetcher,
    info: &Info,
    cfg: &Config,
    rep: &mut Reporter<'_>,
) -> Result<()> {
    rep.line("Audio-only download.");
    // Fail before spending bandwidth; yt-dlp only notices after the download.
    let ffmpeg = cfg.ffmpeg.as_deref().ok_or_else(ffmpeg::missing)?;
    let fmt = select::choose_audio(info).ok_or_else(no_format)?;
    let src_name = filename::output_filename(&info.title, &info.id, &fmt.ext);
    let src = cfg.path(&src_name);
    fetch_format(fetcher, info, &fmt, &src, cfg, rep)?;
    let mp3_name = filename::replace_extension(&src_name, "mp3");
    let mp3 = cfg.path(&mp3_name);
    let temp = cfg.path(&filename::replace_extension(&src_name, "temp.mp3"));
    rep.line(&format!("[ExtractAudio] Destination: {}", mp3.display()));
    if let Err(e) = ffmpeg::extract_mp3(ffmpeg, &src, &temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    std::fs::rename(&temp, &mp3)?;
    if src != mp3 {
        rep.line(&format!(
            "Deleting original file {} (pass -k to keep)",
            src.display()
        ));
        let _ = std::fs::remove_file(&src);
    }
    Ok(())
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
    match select::protocol_of(fmt) {
        Protocol::Http => {
            let headers = transfer::merge_headers(&info.http_headers, &fmt.http_headers);
            let job = Job {
                url: &fmt.url,
                headers: &headers,
                chunk_size: fmt.http_chunk_size,
                dest,
            };
            transfer::download_file(fetcher, &job, &cfg.transfer, rep)
        }
        other => Err(Error::Unsupported(format!(
            "{other:?} formats cannot be downloaded yet"
        ))),
    }
}
