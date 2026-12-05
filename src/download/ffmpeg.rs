//! The system `ffmpeg`: finding it, converting audio to 192 kbit/s mp3 like
//! yt-dlp's `FFmpegExtractAudio`, and (as a fallback only) merging and
//! remuxing like `FFmpegMergerPP` and `FFmpegFixupM3u8PP`.
//!
//! **Only mp3 extraction needs ffmpeg.** Merging a video file and an audio file
//! and rewrapping HLS (MPEG-TS) as MP4 are done in pure Rust by
//! [`crate::container`]; [`merge`] and [`remux_ts_to_mp4`] run only when that
//! code refuses a rare input (a WebM pair destined for MP4, HEVC or AC-3 in
//! MPEG-TS, ...) and an ffmpeg happens to be installed.
//!
//! Telluride does not link a media library and FrostWire does not ship ffmpeg:
//! the binary is looked up next to the Telluride executable and then on
//! `PATH`, which is where a user who installed it put it. Every invocation is
//! `ffmpeg -y -hide_banner -loglevel error <args>` with stdin closed; a
//! failure becomes [`Error::Postprocessing`] carrying the last line of
//! ffmpeg's stderr (truncated, so no output path or token floods the log).
//!
//! | Function | yt-dlp equivalent | ffmpeg operation | Needed? |
//! |---|---|---|---|
//! | [`extract_mp3`] | `FFmpegExtractAudio` | `-vn -acodec libmp3lame -b:a 192k` | always (a real encode) |
//! | [`merge`] | `FFmpegMergerPP` | `-c copy -map 0:v:0 -map 1:a:0` | fallback only |
//! | [`remux_ts_to_mp4`] | `FFmpegFixupM3u8PP` | `-c copy -f mp4` (+ `aac_adtstoasc`) | fallback only |
//!
//! # Example
//!
//! ```
//! use std::ffi::OsStr;
//! use telluride::download::ffmpeg::find_in;
//! // No candidate directory holds an ffmpeg: nothing is found, no panic.
//! assert!(find_in(Some(OsStr::new("/nonexistent-dir")), None).is_none());
//! ```

use crate::error::{Error, Result};
use crate::util::truncate_for_log;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// yt-dlp's wording when it cannot post-process; FrostWire matches on it to
/// tell the user to install ffmpeg.
pub const MISSING_MESSAGE: &str =
    "ffprobe and ffmpeg not found. Please install or provide the path using --ffmpeg-location";

/// The error to report when ffmpeg is needed and absent (mp3 extraction, or a
/// merge the pure-Rust code refused)
/// ([`Error::Postprocessing`] with [`MISSING_MESSAGE`]).
///
/// ```
/// use telluride::download::ffmpeg::{missing, MISSING_MESSAGE};
/// assert!(missing().to_string().contains(MISSING_MESSAGE));
/// ```
pub fn missing() -> Error {
    Error::Postprocessing(MISSING_MESSAGE.to_string())
}

/// Looks for `ffmpeg` in `exe_dir` first (next to `telluride`, where a user
/// may have put one), then in each directory of `path_var`.
///
/// Taking both locations as arguments (rather than reading the environment)
/// keeps the search pure and testable; [`find_ffmpeg`] supplies the real
/// values. The platform's executable suffix (`.exe` on Windows) is added. Only
/// regular files qualify; the first hit wins.
pub fn find_in(path_var: Option<&OsStr>, exe_dir: Option<&Path>) -> Option<PathBuf> {
    let name = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    let beside = exe_dir.map(Path::to_path_buf).into_iter();
    let on_path = path_var
        .into_iter()
        .flat_map(|p| std::env::split_paths(p).collect::<Vec<_>>());
    beside
        .chain(on_path)
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
}

/// `ffmpeg` next to this executable or on `PATH`, `None` when neither has
/// one. See [`find_in`].
pub fn find_ffmpeg() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    find_in(std::env::var_os("PATH").as_deref(), exe_dir.as_deref())
}

/// A path that ffmpeg will not mistake for an option.
fn arg_path(p: &Path) -> PathBuf {
    if p.to_string_lossy().starts_with('-') {
        Path::new(".").join(p)
    } else {
        p.to_path_buf()
    }
}

/// Runs ffmpeg with the fixed quiet/overwrite flags plus `args`; on failure
/// reports the exit status and the last non-empty stderr line.
fn run(ffmpeg: &Path, args: &[&OsStr]) -> Result<()> {
    let out = Command::new(ffmpeg)
        .args(["-y", "-hide_banner", "-loglevel", "error"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_err(|e| Error::Postprocessing(format!("could not run ffmpeg: {}", e.kind())))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let tail = stderr.lines().rev().find(|l| !l.trim().is_empty());
    Err(Error::Postprocessing(format!(
        "ffmpeg failed ({}): {}",
        out.status,
        truncate_for_log(tail.unwrap_or("no output"), 300)
    )))
}

/// Fallback for [`crate::container::merge_files`]: copies the first video stream of `video` and the first audio stream of
/// `audio` into `out` without re-encoding. `out`'s extension picks the
/// container; the caller chose one both codecs fit (see
/// [`super::select::merge_ext`]).
///
/// # Errors
/// [`Error::Postprocessing`] when ffmpeg cannot run or exits non-zero.
pub fn merge(ffmpeg: &Path, video: &Path, audio: &Path, out: &Path) -> Result<()> {
    let (v, a, o) = (arg_path(video), arg_path(audio), arg_path(out));
    run(
        ffmpeg,
        &[
            OsStr::new("-i"),
            v.as_os_str(),
            OsStr::new("-i"),
            a.as_os_str(),
            OsStr::new("-c"),
            OsStr::new("copy"),
            OsStr::new("-map"),
            OsStr::new("0:v:0"),
            OsStr::new("-map"),
            OsStr::new("1:a:0"),
            o.as_os_str(),
        ],
    )
}

/// Re-encodes the audio of `src` as mp3 at 192 kbit/s into `out`
/// (`-vn -acodec libmp3lame -b:a 192k`).
///
/// # Errors
/// [`Error::Postprocessing`] when ffmpeg cannot run or exits non-zero.
pub fn extract_mp3(ffmpeg: &Path, src: &Path, out: &Path) -> Result<()> {
    let (i, o) = (arg_path(src), arg_path(out));
    run(
        ffmpeg,
        &[
            OsStr::new("-i"),
            i.as_os_str(),
            OsStr::new("-vn"),
            OsStr::new("-acodec"),
            OsStr::new("libmp3lame"),
            OsStr::new("-b:a"),
            OsStr::new("192k"),
            o.as_os_str(),
        ],
    )
}

/// True when `path` starts with MPEG-TS packets (sync byte 0x47 every 188
/// bytes), which is what HLS segments usually are. Unreadable or short files
/// are simply "no".
///
/// ```
/// use telluride::download::ffmpeg::looks_like_mpegts;
/// assert!(!looks_like_mpegts(std::path::Path::new("/nonexistent/file.ts")));
/// ```
pub fn looks_like_mpegts(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 189 * 2];
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let n = f.read(&mut head).unwrap_or(0);
    crate::container::ts::looks_like_mpegts(&head[..n])
}

/// Fallback for [`crate::container::remux_ts_file`]: rewraps MPEG-TS as MP4
/// without re-encoding. AAC from TS is ADTS, which MP4
/// wants as raw AAC, so `aac_adtstoasc` is tried first and dropped when the
/// audio is not AAC (as yt-dlp's `FFmpegFixupM3u8PP` decides with ffprobe).
///
/// # Errors
/// [`Error::Postprocessing`] when both attempts fail.
pub fn remux_ts_to_mp4(ffmpeg: &Path, src: &Path, out: &Path) -> Result<()> {
    let (i, o) = (arg_path(src), arg_path(out));
    let base = |extra: &[&'static str]| -> Result<()> {
        let mut args: Vec<&OsStr> = vec![
            OsStr::new("-i"),
            i.as_os_str(),
            OsStr::new("-c"),
            OsStr::new("copy"),
        ];
        args.extend(extra.iter().map(OsStr::new));
        args.extend([OsStr::new("-f"), OsStr::new("mp4"), o.as_os_str()]);
        run(ffmpeg, &args)
    };
    base(&["-bsf:a", "aac_adtstoasc"]).or_else(|_| base(&[]))
}
