//! The progressive HTTP downloader: streams the body through a fixed 64 KiB
//! buffer into `<file>.part`, resumes with `Range`, retries with backoff and
//! renames atomically when complete. Mirrors `yt_dlp/downloader/http.py`.
//!
//! ```text
//!   download_file
//!     ├─ dest exists?  ─▶ "[download] <dest> has already been downloaded"
//!     ├─ print "[download] Destination: <dest>"
//!     └─ loop attempt():
//!          GET (Range: bytes=<part length>- when resuming, or bytes=a-b per chunk)
//!            ├─ 200   body from 0 (server ignored Range: part is truncated)
//!            ├─ 206   Content-Range must start at our offset
//!            ├─ 416   part already whole? done : stale, restart
//!            ├─ 5xx / network / short body ─▶ retry with exponential backoff
//!            └─ other 4xx ─▶ fatal ("HTTP Error 403: Forbidden")
//!          first 1 KiB sniffed: a web page or a playlist is refused
//!        success ─▶ rename <dest>.part -> <dest>, print the 100% line
//! ```
//!
//! # Guarantees
//!
//! - Memory is bounded: one [`BUFFER_SIZE`] buffer, whatever the file size.
//! - A half-written file never carries the final name: bytes go to
//!   `<dest>.part` and the rename is the commit.
//! - Retries are for *consecutive* failures; any progress resets the count,
//!   and the delay doubles up to 16 times the base ([`backoff_for`]).
//! - A link that serves HTML (a login or error page) or an HLS/DASH
//!   manifest is not saved as a video: it fails with [`WEB_PAGE_MESSAGE`] or
//!   [`PLAYLIST_MESSAGE`], and the caller reroutes playlists to the HLS
//!   downloader.
//!
//! # Example
//!
//! ```
//! use std::path::Path;
//! use std::time::Duration;
//! use telluride::download::transfer::{backoff_for, parse_content_range, part_path, TransferConfig};
//!
//! assert_eq!(part_path(Path::new("clip.mp4")), Path::new("clip.mp4.part"));
//! assert_eq!(parse_content_range("bytes 100-199/1000"), Some((Some(100), Some(1000))));
//!
//! let cfg = TransferConfig::default();
//! assert_eq!(backoff_for(&cfg, 1), Duration::from_millis(500));
//! assert_eq!(backoff_for(&cfg, 3), Duration::from_millis(2000));
//! ```

use super::progress::Reporter;
use crate::error::{Error, Result};
use crate::http::{Fetcher, Request, Stream};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Size of the single copy buffer; a download never holds more than this.
pub const BUFFER_SIZE: usize = 64 * 1024;

/// yt-dlp's `http_chunk_size` for sites that throttle long requests: 10 MiB.
/// Extractors opt in per format through
/// [`Format::http_chunk_size`](crate::model::Format::http_chunk_size).
pub const CHUNK_SIZE: u64 = 10 * 1024 * 1024;

/// Consecutive failed attempts tolerated before giving up (yt-dlp's
/// `retries` default).
pub const DEFAULT_RETRIES: u32 = 5;

/// Knobs of a transfer; tests shrink the delays.
///
/// ```
/// use telluride::download::transfer::{TransferConfig, DEFAULT_RETRIES};
/// let c = TransferConfig::default();
/// assert_eq!(c.retries, DEFAULT_RETRIES);
/// ```
#[derive(Debug, Clone)]
pub struct TransferConfig {
    /// Consecutive failures (network, truncation, 5xx) before giving up.
    pub retries: u32,
    /// First backoff; it doubles per consecutive failure, capped at 16x.
    pub backoff: Duration,
    /// Minimum time between progress lines.
    pub progress_interval: Duration,
}

/// 5 retries, 500 ms base backoff, a progress line at most every 500 ms.
impl Default for TransferConfig {
    fn default() -> Self {
        TransferConfig {
            retries: DEFAULT_RETRIES,
            backoff: Duration::from_millis(500),
            progress_interval: Duration::from_millis(500),
        }
    }
}

/// What to fetch and where to put it: one progressive HTTP download, handed to
/// [`download_file`]. Borrows everything, so a job is cheap to build per file.
pub struct Job<'a> {
    /// Media URL.
    pub url: &'a str,
    /// Request headers (already merged, format over info).
    pub headers: &'a BTreeMap<String, String>,
    /// Ranged-chunk mode: fetch the file in pieces of this many bytes.
    pub chunk_size: Option<u64>,
    /// Final file; data lands in `dest` + `.part` first.
    pub dest: &'a Path,
}

/// The error text for a link that serves a web page instead of a video
/// (a login wall, an error page with status 200). Matched by tests and shown
/// to the user.
pub const WEB_PAGE_MESSAGE: &str = "the server answered with a web page, not a video";

/// The error text for a link that serves an HLS playlist or a DASH manifest
/// instead of a file. The caller downloads a playlist as HLS (see
/// `download::fetch_format`).
pub const PLAYLIST_MESSAGE: &str = "the server answered with a playlist, not a video file";

/// Why one attempt ended without a finished file (internal retry policy).
enum Fail {
    /// Worth another try (network error, truncated body, 5xx).
    Retry(String),
    /// Give up now.
    Fatal(Error),
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Fail::Fatal(Error::from(e))
    }
}

/// Result of one successful request.
enum Step {
    /// The file is complete with this many bytes.
    Complete(u64),
    /// A chunk landed; ask for the next.
    More,
}

/// `<dest>.part`: where bytes land until the file is complete.
///
/// ```
/// use std::path::Path;
/// use telluride::download::transfer::part_path;
/// assert_eq!(part_path(Path::new("a/b.mp4")), Path::new("a/b.mp4.part"));
/// ```
pub fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

/// Merges header maps case-insensitively, `over` winning (format headers over
/// the video's default headers).
///
/// ```
/// use std::collections::BTreeMap;
/// use telluride::download::transfer::merge_headers;
/// let base = BTreeMap::from([("User-Agent".to_string(), "a".to_string())]);
/// let over = BTreeMap::from([("user-agent".to_string(), "b".to_string())]);
/// let merged = merge_headers(&base, &over);
/// assert_eq!(merged.len(), 1);
/// assert_eq!(merged["user-agent"], "b");
/// ```
pub fn merge_headers(
    base: &BTreeMap<String, String>,
    over: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = base.clone();
    for (k, v) in over {
        out.retain(|existing, _| !existing.eq_ignore_ascii_case(k));
        out.insert(k.clone(), v.clone());
    }
    out
}

/// The standard reason phrase of the statuses a media server answers with
/// (`Unknown` for the rest), for yt-dlp-style `HTTP Error 403: Forbidden`.
///
/// ```
/// use telluride::download::transfer::reason;
/// assert_eq!(reason(403), "Forbidden");
/// assert_eq!(reason(299), "Unknown");
/// ```
pub fn reason(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        410 => "Gone",
        416 => "Requested Range Not Satisfiable",
        429 => "Too Many Requests",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Unknown",
    }
}

/// The fatal error for an HTTP status, with a hint for 429.
pub(crate) fn http_failure(status: u16) -> Error {
    let hint = if status == 429 {
        " (rate limited, try again later)"
    } else {
        ""
    };
    Error::Download(format!(
        "unable to download video data: HTTP Error {status}: {}{hint}",
        reason(status)
    ))
}

/// Size of a file, 0 when it does not exist or cannot be read.
pub(crate) fn len_of(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

/// A numeric header (names are stored lower-cased), `None` if absent/garbled.
fn header_u64(headers: &BTreeMap<String, String>, name: &str) -> Option<u64> {
    headers.get(name)?.trim().parse().ok()
}

/// Parses a `Content-Range` value such as `bytes 100-199/1000` (or
/// `bytes */1000`) into `(start, total)`; either part is `None` when it is
/// `*` or malformed, and the whole result is `None` when the value is not a
/// `bytes` range with a `/`.
///
/// ```
/// use telluride::download::transfer::parse_content_range;
/// assert_eq!(parse_content_range("bytes 100-199/1000"), Some((Some(100), Some(1000))));
/// assert_eq!(parse_content_range("bytes */1000"), Some((None, Some(1000))));
/// assert_eq!(parse_content_range("items 1-2/3"), None);
/// ```
pub fn parse_content_range(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes")?.trim();
    let (range, total) = rest.split_once('/')?;
    let total = total.trim().parse::<u64>().ok();
    let start = range
        .split_once('-')
        .and_then(|(a, _)| a.trim().parse::<u64>().ok());
    Some((start, total))
}

/// The GET for one attempt: identity encoding (so byte counts match the
/// file), and a `Range` header when resuming or fetching in chunks.
fn request_for(job: &Job<'_>, resume: u64) -> Request {
    let mut req = Request::get(job.url);
    req.headers = job.headers.clone();
    req.headers.retain(|k, _| {
        !k.eq_ignore_ascii_case("range") && !k.eq_ignore_ascii_case("accept-encoding")
    });
    // Ranges and byte counts only make sense on the raw bytes.
    req.headers
        .insert("Accept-Encoding".to_string(), "identity".to_string());
    match (job.chunk_size, resume) {
        (Some(chunk), _) => {
            let end = resume.saturating_add(chunk.max(1)) - 1;
            req.headers
                .insert("Range".to_string(), format!("bytes={resume}-{end}"));
        }
        (None, r) if r > 0 => {
            req.headers
                .insert("Range".to_string(), format!("bytes={r}-"));
        }
        _ => {}
    }
    req
}

/// Opens the part file, appending when resuming, truncating otherwise.
fn open_part(part: &Path, append: bool) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.create(true).write(true);
    if append {
        o.append(true);
    } else {
        o.truncate(true);
    }
    o.open(part)
}

/// Copies `stream` into `file` through one fixed buffer; returns bytes read.
fn pump(
    stream: &mut dyn Read,
    file: &mut File,
    start: u64,
    total: Option<u64>,
    rep: &mut Reporter<'_>,
) -> std::result::Result<u64, Fail> {
    let mut buf = vec![0u8; BUFFER_SIZE];
    let mut got = 0u64;
    loop {
        match stream.read(&mut buf) {
            Ok(0) => return Ok(got),
            Ok(n) => {
                file.write_all(&buf[..n])?;
                got += n as u64;
                rep.update(start + got, total, None);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => {
                let _ = file.flush();
                return Err(Fail::Retry(format!("read error: {}", e.kind())));
            }
        }
    }
}

/// What a response tells us before the body is read.
struct Plan {
    /// Offset the body starts at (0 when the server ignored our `Range`).
    start: u64,
    /// Size of the whole file, when known.
    total: Option<u64>,
    /// Length of this body, when known.
    body_len: Option<u64>,
}

/// Interprets the status and headers: where the body starts and how long it
/// is, deciding between full restart (200), clean resume (206 at our offset)
/// and the retryable/fatal failures.
fn plan_of(stream: &Stream, resume: u64, part: &Path) -> std::result::Result<Plan, Fail> {
    let content_length = header_u64(&stream.headers, "content-length");
    match stream.status {
        200 => {
            if resume > 0 {
                // The server ignored Range: start over.
                std::fs::write(part, b"")?;
            }
            Ok(Plan {
                start: 0,
                total: content_length,
                body_len: content_length,
            })
        }
        206 => {
            let cr = stream
                .headers
                .get("content-range")
                .and_then(|v| parse_content_range(v));
            match cr {
                Some((Some(start), total)) if start == resume => Ok(Plan {
                    start,
                    total,
                    body_len: content_length,
                }),
                _ => {
                    std::fs::write(part, b"")?;
                    Err(Fail::Retry("server resumed at the wrong offset".into()))
                }
            }
        }
        s if (500..600).contains(&s) => Err(Fail::Retry(format!("HTTP Error {s}: {}", reason(s)))),
        s => Err(Fail::Fatal(http_failure(s))),
    }
}

/// One request. `Ok(Step::Complete)` when the file is whole.
fn attempt(
    fetcher: &dyn Fetcher,
    job: &Job<'_>,
    part: &Path,
    rep: &mut Reporter<'_>,
) -> std::result::Result<Step, Fail> {
    let resume = len_of(part);
    let mut stream = fetcher
        .open(&request_for(job, resume))
        .map_err(|e| Fail::Retry(e.to_string()))?;
    if stream.status == 416 {
        return range_not_satisfiable(&stream, resume, part);
    }
    let plan = plan_of(&stream, resume, part)?;
    // What the link serves is judged by its first bytes, before anything is written: a web page
    // or a playlist saved as a media file would look like a finished download. A resumed part
    // already passed this check.
    if resume == 0 {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::with_capacity(1024, stream.reader);
        let served = {
            let head = reader.fill_buf().map_err(|e| Fail::Retry(e.to_string()))?;
            crate::probe::classify(stream.headers.get("content-type").map(String::as_str), head)
        };
        stream.reader = Box::new(reader);
        match served {
            crate::probe::Served::Page => {
                return Err(Fail::Fatal(Error::Download(WEB_PAGE_MESSAGE.into())))
            }
            crate::probe::Served::Playlist | crate::probe::Served::Dash => {
                return Err(Fail::Fatal(Error::Download(PLAYLIST_MESSAGE.into())))
            }
            crate::probe::Served::Media => {}
        }
    }
    let mut file = open_part(part, plan.start > 0)?;
    let got = pump(&mut *stream.reader, &mut file, plan.start, plan.total, rep)?;
    file.flush()?;
    let on_disk = plan.start + got;
    if plan.body_len.is_some_and(|len| got < len) {
        return Err(incomplete(on_disk, plan.total));
    }
    let more_to_come = job.chunk_size.is_some() && stream.status == 206 && got > 0;
    match (plan.total, job.chunk_size) {
        (Some(t), _) if on_disk >= t => Ok(Step::Complete(on_disk)),
        (Some(_), _) if more_to_come => Ok(Step::More),
        (Some(_), _) => Err(incomplete(on_disk, plan.total)),
        (None, Some(c)) if more_to_come && got >= c => Ok(Step::More),
        (None, _) => Ok(Step::Complete(on_disk)),
    }
}

/// A retryable "body ended early" failure.
fn incomplete(on_disk: u64, total: Option<u64>) -> Fail {
    match total {
        Some(t) => Fail::Retry(format!("incomplete read ({on_disk} of {t} bytes)")),
        None => Fail::Retry(format!("incomplete read ({on_disk} bytes)")),
    }
}

/// 416 on resume: either the part is already the whole file, or it is stale.
fn range_not_satisfiable(
    stream: &Stream,
    resume: u64,
    part: &Path,
) -> std::result::Result<Step, Fail> {
    if resume == 0 {
        return Err(Fail::Fatal(http_failure(416)));
    }
    let total = stream
        .headers
        .get("content-range")
        .and_then(|v| parse_content_range(v))
        .and_then(|(_, t)| t);
    if total == Some(resume) {
        return Ok(Step::Complete(resume));
    }
    std::fs::write(part, b"")?;
    Err(Fail::Retry("stale partial file, restarting".into()))
}

/// The delay before retry number `failures` (1-based): the base backoff
/// doubled per consecutive failure, capped at 16 times the base.
///
/// ```
/// use std::time::Duration;
/// use telluride::download::transfer::{backoff_for, TransferConfig};
/// let cfg = TransferConfig { backoff: Duration::from_secs(1), ..TransferConfig::default() };
/// assert_eq!(backoff_for(&cfg, 1), Duration::from_secs(1));
/// assert_eq!(backoff_for(&cfg, 2), Duration::from_secs(2));
/// assert_eq!(backoff_for(&cfg, 50), Duration::from_secs(16)); // capped
/// ```
pub fn backoff_for(cfg: &TransferConfig, failures: u32) -> Duration {
    let factor = 1u32 << failures.saturating_sub(1).min(4);
    cfg.backoff.saturating_mul(factor)
}

/// yt-dlp's "has already been downloaded": the size of a finished `dest`, with
/// the notice printed, or `None` when there is nothing there yet.
pub fn already_downloaded(dest: &Path, rep: &mut Reporter<'_>) -> Option<u64> {
    let existing = len_of(dest);
    if existing == 0 {
        return None;
    }
    rep.line(&format!(
        "[download] {} has already been downloaded",
        dest.display()
    ));
    Some(existing)
}

/// Downloads `job` to `job.dest`, printing progress through `rep`. Returns the
/// file size.
///
/// An existing, non-empty `dest` counts as finished (yt-dlp's "has already
/// been downloaded"). An existing `<dest>.part` is resumed with a `Range`
/// request. With [`Job::chunk_size`] the file is fetched in ranged pieces.
///
/// # Errors
/// [`Error::Download`] for HTTP refusals (403, 404, 429, 416, ...) and when the
/// retry budget is spent; [`Error::Io`] for disk problems.
pub fn download_file(
    fetcher: &dyn Fetcher,
    job: &Job<'_>,
    cfg: &TransferConfig,
    rep: &mut Reporter<'_>,
) -> Result<u64> {
    if let Some(existing) = already_downloaded(job.dest, rep) {
        return Ok(existing);
    }
    rep.line(&format!("[download] Destination: {}", job.dest.display()));
    let part = part_path(job.dest);
    rep.begin(len_of(&part));
    let mut failures = 0u32;
    let total = loop {
        let before = len_of(&part);
        match attempt(fetcher, job, &part, rep) {
            Ok(Step::Complete(n)) => break n,
            Ok(Step::More) => failures = 0,
            Err(Fail::Fatal(e)) => return Err(e),
            Err(Fail::Retry(msg)) => {
                failures = if len_of(&part) > before {
                    1
                } else {
                    failures + 1
                };
                if failures > cfg.retries {
                    return Err(Error::Download(format!(
                        "unable to download video data: {msg}"
                    )));
                }
                rep.line(&format!(
                    "[download] Got error: {msg}. Retrying ({failures}/{})...",
                    cfg.retries
                ));
                std::thread::sleep(backoff_for(cfg, failures));
            }
        }
    };
    std::fs::rename(&part, job.dest)?;
    rep.finish(total);
    Ok(total)
}
