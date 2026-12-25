//! Progress lines shaped exactly like yt-dlp's (`no_color`), because
//! FrostWire's `TellurideParser.REGEX_PROGRESS` parses them:
//!
//! ```text
//! [download]  45.3% of   12.30MiB at    1.20MiB/s ETA 00:10
//! [download] 100% of   12.30MiB in 00:00:10 at 1.20MiB/s
//! ```
//!
//! Ported from `yt_dlp/downloader/common.py` (`report_progress`,
//! `format_percent`, `format_eta`, `format_speed`) and `format_bytes`.
//!
//! # The contract
//!
//! FrostWire runs `telluride` as a child process and learns about a download
//! only by reading its stdout, so the *text* is the API. Two kinds of line
//! matter:
//!
//! - `[download] Destination: <path>` once, before bytes flow (written by the
//!   downloaders with [`Reporter::line`]);
//! - progress lines with the shape `[download] PPP.P% of SIZE at SPEED ETA
//!   MM:SS`, where the columns have fixed widths (percent 5, size 10, speed
//!   10) so the output lines up exactly like yt-dlp's.
//!
//! Variants: a size that is only an estimate is shown as `~12.30MiB`;
//! segmented downloads append ` (frag 5/20)`; when nothing is known about the
//! size the line is `[download]  12.30MiB at    1.20MiB/s (00:00:10)`; the
//! final line is `[download] 100% of   12.30MiB in 00:00:10 at 1.20MiB/s`.
//! Do not reword any of these without changing FrostWire's `TellurideParser`
//! in the same series (the contract tests pin them).
//!
//! # Example
//!
//! ```
//! use telluride::download::progress::{render_downloading, Snapshot};
//!
//! let line = render_downloading(&Snapshot {
//!     downloaded: 5_842_600,
//!     total: Some(12_897_485),
//!     speed: Some(1_258_291.2),
//!     eta: Some(10),
//!     ..Snapshot::default()
//! });
//! assert_eq!(line, "[download]  45.3% of   12.30MiB at    1.20MiB/s ETA 00:10");
//! ```

use std::io::Write;
use std::time::{Duration, Instant};

/// Binary unit prefixes, indexed by the power of 1024.
const SUFFIXES: [&str; 9] = ["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"];

/// yt-dlp's `format_bytes`: `%.2f` plus a binary suffix, `N/A` when the value
/// is negative or not finite.
///
/// Units are powers of 1024 (`KiB`, `MiB`, ...), as yt-dlp prints them. The
/// result is not padded; callers right-align it in a ten column field.
///
/// ```
/// use telluride::download::progress::format_bytes;
/// assert_eq!(format_bytes(1_048_576.0), "1.00MiB");
/// assert_eq!(format_bytes(0.0), "0.00B");
/// ```
pub fn format_bytes(num: f64) -> String {
    if !num.is_finite() || num < 0.0 {
        return "N/A".to_string();
    }
    // The largest unit that does not exceed the value, found by comparison: the logarithm that
    // yt-dlp uses is a hair short of the integer for values just under a power of 1024, which
    // printed `1.00EiB` for a size just below 1 EiB (a unit FrostWire's parser does not know).
    let mut exponent = 0usize;
    while exponent < 8 && num >= 1024f64.powi(exponent as i32 + 1) {
        exponent += 1;
    }
    format!(
        "{:.2}{}B",
        num / 1024f64.powi(exponent as i32),
        SUFFIXES[exponent]
    )
}

/// `format_seconds`: `HH:MM:SS`, `--:--:--` past 99 hours, ` Unknown` for none
/// (the leading space is yt-dlp's, it keeps the column width).
///
/// ```
/// use telluride::download::progress::format_seconds;
/// assert_eq!(format_seconds(Some(3725)), "01:02:05");
/// assert_eq!(format_seconds(None), " Unknown");
/// ```
pub fn format_seconds(seconds: Option<u64>) -> String {
    match seconds {
        None => " Unknown".to_string(),
        Some(s) if s / 3600 > 99 => "--:--:--".to_string(),
        Some(s) => format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
    }
}

/// `format_eta(...).strip()`: `MM:SS`, or `HH:MM:SS` from one hour up
/// (`Unknown` when there is no estimate).
///
/// ```
/// use telluride::download::progress::format_eta;
/// assert_eq!(format_eta(Some(10)), "00:10");
/// assert_eq!(format_eta(Some(3725)), "01:02:05");
/// assert_eq!(format_eta(None), "Unknown");
/// ```
pub fn format_eta(seconds: Option<u64>) -> String {
    let full = format_seconds(seconds);
    full.strip_prefix("00:").unwrap_or(&full).trim().to_string()
}

/// `format_percent`: five columns and a `%`, `  N/A%` when unknown.
///
/// ```
/// use telluride::download::progress::format_percent;
/// assert_eq!(format_percent(Some(45.3)), " 45.3%");
/// assert_eq!(format_percent(Some(100.0)), "100.0%");
/// assert_eq!(format_percent(None), "  N/A%");
/// ```
pub fn format_percent(percent: Option<f64>) -> String {
    match percent {
        None => "  N/A%".to_string(),
        Some(p) => format!("{p:>5.1}%"),
    }
}

/// `format_speed`: ten columns and `/s`, ` Unknown B/s` when unknown.
///
/// ```
/// use telluride::download::progress::format_speed;
/// assert_eq!(format_speed(Some(1_258_291.2)), "   1.20MiB/s");
/// assert_eq!(format_speed(None), " Unknown B/s");
/// ```
pub fn format_speed(speed: Option<f64>) -> String {
    match speed {
        None => " Unknown B/s".to_string(),
        Some(v) => format!("{:>10}/s", format_bytes(v)),
    }
}

/// Everything a progress line shows: the input of [`render_downloading`].
/// `Default` is "nothing downloaded, nothing known".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// Bytes on disk so far (including a resumed part).
    pub downloaded: u64,
    /// Exact size, when the server said.
    pub total: Option<u64>,
    /// Estimated size (shown with `~`), used when `total` is unknown.
    pub total_estimate: Option<u64>,
    /// Bytes per second (of this session: resumed bytes do not count).
    pub speed: Option<f64>,
    /// Seconds left.
    pub eta: Option<u64>,
    /// Seconds since the transfer started.
    pub elapsed: Option<u64>,
    /// `(fragment index, fragment count)` for segmented downloads.
    pub fragment: Option<(u64, Option<u64>)>,
}

/// Percentage done: against `total`, else the estimate; 0 for an empty
/// download of unknown size; `None` (rendered `N/A`) when bytes arrived but
/// no size is known.
fn percent_of(s: &Snapshot) -> Option<f64> {
    let denom = s.total.or(s.total_estimate);
    match denom {
        Some(d) if d > 0 => Some(100.0 * s.downloaded as f64 / d as f64),
        Some(_) => Some(0.0),
        None => (s.downloaded == 0).then_some(0.0),
    }
}

/// The line yt-dlp prints while bytes flow (without trailing newline).
///
/// With an exact total the size is plain, with only an estimate it is
/// prefixed `~`, with neither the percentage and ETA are dropped. A fragment
/// position, when set, is appended as ` (frag i/n)`.
///
/// ```
/// use telluride::download::progress::{render_downloading, Snapshot};
/// let s = Snapshot {
///     downloaded: 1_048_576,
///     total_estimate: Some(10_485_760),
///     fragment: Some((2, Some(20))),
///     ..Snapshot::default()
/// };
/// let line = render_downloading(&s);
/// assert!(line.starts_with("[download]  10.0% of ~"));
/// assert!(line.ends_with("(frag 2/20)"));
/// ```
pub fn render_downloading(s: &Snapshot) -> String {
    let speed = format_speed(s.speed);
    let pct = format_percent(percent_of(s));
    let eta = format_eta(s.eta);
    let mut line = match (s.total, s.total_estimate) {
        (Some(t), _) => format!(
            "[download] {pct} of {:>10} at {speed} ETA {eta}",
            format_bytes(t as f64)
        ),
        (None, Some(e)) => format!(
            "[download] {pct} of ~{:>10} at {speed} ETA {eta}",
            format_bytes(e as f64)
        ),
        (None, None) => match s.elapsed {
            Some(el) => format!(
                "[download] {:>10} at {speed} ({})",
                format_bytes(s.downloaded as f64),
                format_seconds(Some(el))
            ),
            None => format!(
                "[download] {:>10} at {speed}",
                format_bytes(s.downloaded as f64)
            ),
        },
    };
    match s.fragment {
        Some((i, Some(n))) => line.push_str(&format!(" (frag {i}/{n})")),
        Some((i, None)) => line.push_str(&format!(" (frag {i})")),
        None => {}
    }
    line
}

/// The line yt-dlp prints once the file is complete: `100%`, the size, the
/// elapsed time as `HH:MM:SS`, and the average speed (omitted for a
/// zero-length interval).
///
/// ```
/// use telluride::download::progress::render_finished;
/// assert_eq!(
///     render_finished(12 * 1024 * 1024, 10.0),
///     "[download] 100% of   12.00MiB in 00:00:10 at 1.20MiB/s"
/// );
/// ```
pub fn render_finished(total: u64, elapsed_secs: f64) -> String {
    let speed = (elapsed_secs > 0.0).then_some(total as f64 / elapsed_secs);
    let mut line = format!("[download] 100% of {:>10}", format_bytes(total as f64));
    line.push_str(&format!(
        " in {}",
        format_seconds(Some(elapsed_secs.max(0.0) as u64))
    ));
    if let Some(v) = speed {
        line.push_str(&format!(" at {}", format_speed(Some(v)).trim()));
    }
    line
}

/// Prints throttled progress lines for one file at a time.
///
/// Wraps any [`Write`] (stdout in the CLI, a buffer in tests). Write errors
/// are ignored on purpose: a closed pipe must not abort a download that is
/// otherwise fine.
///
/// ```
/// use std::time::Duration;
/// use telluride::download::progress::Reporter;
/// let mut out = Vec::new();
/// {
///     let mut rep = Reporter::new(&mut out, Duration::from_secs(1));
///     rep.line("[download] Destination: clip.mp4");
///     rep.begin(0);
///     rep.update(1024, Some(2048), None);
///     rep.update(2048, Some(2048), None); // throttled: inside the interval
///     rep.finish(2048);
/// }
/// let text = String::from_utf8(out).unwrap();
/// assert_eq!(text.lines().count(), 3);
/// assert!(text.lines().last().unwrap().starts_with("[download] 100% of"));
/// ```
pub struct Reporter<'a> {
    out: &'a mut dyn Write,
    interval: Duration,
    started: Instant,
    last_print: Option<Instant>,
    base: u64,
    fragment: Option<(u64, Option<u64>)>,
}

impl<'a> Reporter<'a> {
    /// A reporter writing newline-terminated lines to `out`, at most one per
    /// `interval` (the first and the final line are always written).
    pub fn new(out: &'a mut dyn Write, interval: Duration) -> Self {
        Reporter {
            out,
            interval,
            started: Instant::now(),
            last_print: None,
            base: 0,
            fragment: None,
        }
    }

    /// Writes a plain line (`[download] Destination: ...`) and flushes, so the
    /// parent process sees it immediately.
    pub fn line(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
        let _ = self.out.flush();
    }

    /// Starts timing a (possibly resumed) file: speed ignores bytes that were
    /// already on disk.
    pub fn begin(&mut self, resume_len: u64) {
        self.started = Instant::now();
        self.last_print = None;
        self.base = resume_len;
    }

    /// Marks the fragment being downloaded (HLS and DASH use this).
    pub fn set_fragment(&mut self, index: u64, count: Option<u64>) {
        self.fragment = Some((index, count));
    }

    /// Derives speed and ETA from the time since [`Reporter::begin`] and the
    /// bytes fetched in this session.
    fn snapshot(&self, downloaded: u64, total: Option<u64>, estimate: Option<u64>) -> Snapshot {
        let elapsed = self.started.elapsed().as_secs_f64();
        let fresh = downloaded.saturating_sub(self.base);
        let speed = (fresh > 0 && elapsed >= 0.001).then_some(fresh as f64 / elapsed);
        let eta = match (speed, total.or(estimate)) {
            (Some(v), Some(t)) if v > 0.0 => Some((t.saturating_sub(downloaded) as f64 / v) as u64),
            _ => None,
        };
        Snapshot {
            downloaded,
            total,
            total_estimate: estimate,
            speed,
            eta,
            elapsed: Some(elapsed as u64),
            fragment: self.fragment,
        }
    }

    /// Reports `downloaded` bytes (`total` exact, `estimate` approximate),
    /// unless a line was printed within the throttle interval.
    pub fn update(&mut self, downloaded: u64, total: Option<u64>, estimate: Option<u64>) {
        let now = Instant::now();
        if self
            .last_print
            .is_some_and(|t| now.duration_since(t) < self.interval)
        {
            return;
        }
        self.last_print = Some(now);
        let line = render_downloading(&self.snapshot(downloaded, total, estimate));
        self.line(&line);
    }

    /// Prints the closing `100% of ... in ... at ...` line (never throttled).
    pub fn finish(&mut self, total: u64) {
        let line = render_finished(total, self.started.elapsed().as_secs_f64());
        self.line(&line);
    }
}
