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

use std::io::Write;
use std::time::{Duration, Instant};

const SUFFIXES: [&str; 9] = ["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"];

/// yt-dlp's `format_bytes`: `%.2f` plus a binary suffix, `N/A` when the value
/// is negative or not finite.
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
    let exponent = if num == 0.0 {
        0
    } else {
        ((num.ln() / 1024f64.ln()) as i64).clamp(0, 8) as usize
    };
    format!(
        "{:.2}{}B",
        num / 1024f64.powi(exponent as i32),
        SUFFIXES[exponent]
    )
}

/// `format_seconds`: `HH:MM:SS`, `--:--:--` past 99 hours, ` Unknown` for none.
pub fn format_seconds(seconds: Option<u64>) -> String {
    match seconds {
        None => " Unknown".to_string(),
        Some(s) if s / 3600 > 99 => "--:--:--".to_string(),
        Some(s) => format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
    }
}

/// `format_eta(...).strip()`: `MM:SS`, or `HH:MM:SS` from one hour up.
pub fn format_eta(seconds: Option<u64>) -> String {
    let full = format_seconds(seconds);
    full.strip_prefix("00:").unwrap_or(&full).trim().to_string()
}

/// `format_percent`: five columns and a `%`, `  N/A%` when unknown.
pub fn format_percent(percent: Option<f64>) -> String {
    match percent {
        None => "  N/A%".to_string(),
        Some(p) => format!("{p:>5.1}%"),
    }
}

/// `format_speed`: ten columns and `/s`, ` Unknown B/s` when unknown.
pub fn format_speed(speed: Option<f64>) -> String {
    match speed {
        None => " Unknown B/s".to_string(),
        Some(v) => format!("{:>10}/s", format_bytes(v)),
    }
}

/// Everything a progress line shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// Bytes on disk so far (including a resumed part).
    pub downloaded: u64,
    /// Exact size, when the server said.
    pub total: Option<u64>,
    /// Estimated size (shown with `~`), used when `total` is unknown.
    pub total_estimate: Option<u64>,
    /// Bytes per second.
    pub speed: Option<f64>,
    /// Seconds left.
    pub eta: Option<u64>,
    /// Seconds since the transfer started.
    pub elapsed: Option<u64>,
    /// `(fragment index, fragment count)` for segmented downloads.
    pub fragment: Option<(u64, Option<u64>)>,
}

fn percent_of(s: &Snapshot) -> Option<f64> {
    let denom = s.total.or(s.total_estimate);
    match denom {
        Some(d) if d > 0 => Some(100.0 * s.downloaded as f64 / d as f64),
        Some(_) => Some(0.0),
        None => (s.downloaded == 0).then_some(0.0),
    }
}

/// The line yt-dlp prints while bytes flow (without trailing newline).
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

/// The line yt-dlp prints once the file is complete.
pub fn render_finished(total: u64, elapsed_secs: f64) -> String {
    let speed = (elapsed_secs > 0.0).then(|| total as f64 / elapsed_secs);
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

    /// Writes a plain line (`[download] Destination: ...`).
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

    fn snapshot(&self, downloaded: u64, total: Option<u64>, estimate: Option<u64>) -> Snapshot {
        let elapsed = self.started.elapsed().as_secs_f64();
        let fresh = downloaded.saturating_sub(self.base);
        let speed = (fresh > 0 && elapsed >= 0.001).then(|| fresh as f64 / elapsed);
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

    /// Reports `downloaded` bytes, unless a line was printed too recently.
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

    /// Prints the closing `100% of ... in ... at ...` line.
    pub fn finish(&mut self, total: u64) {
        let line = render_finished(total, self.started.elapsed().as_secs_f64());
        self.line(&line);
    }
}
