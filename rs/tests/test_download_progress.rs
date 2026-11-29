//! Progress lines: shape, numbers, and FrostWire's parser regex.

use regex::Regex;
use std::time::Duration;
use telluride::download::progress::{
    format_bytes, format_eta, format_percent, format_seconds, format_speed, render_downloading,
    render_finished, Reporter, Snapshot,
};

/// `TellurideParser.REGEX_PROGRESS`, assembled verbatim from
/// common/src/main/java/com/frostwire/search/telluride/TellurideParser.java:
/// DECIMAL_GROUP_FORMAT `(?<%s>\d{1,3}\.\d{1,3})`, UNBOUNDED_DECIMAL_GROUP_FORMAT
/// `(?<%s>\d+\.\d{1,3})`, ETA_GROUP `(?<eta>\d{1,3}\:\d{1,3})`.
/// If FrostWire's changes, copy it here again: a drift must fail this file.
pub const FROSTWIRE_REGEX_PROGRESS: &str = concat!(
    "(?is)",
    r"(?<percentage>\d{1,3}\.\d{1,3})",
    r"\% of .*?",
    r"(?<size>\d+\.\d{1,3})",
    r"(?<unitSize>[KMGTP]iB) at.*?",
    r"(?<rate>\d+\.\d{1,3})",
    r"(?<unitRate>[KMGTP]iB/s) ETA ",
    r"(?<eta>\d{1,3}\:\d{1,3})",
);

fn frostwire() -> Regex {
    Regex::new(FROSTWIRE_REGEX_PROGRESS).expect("FrostWire's regex compiles")
}

fn snap(downloaded: u64, total: Option<u64>, speed: Option<f64>, eta: Option<u64>) -> Snapshot {
    Snapshot {
        downloaded,
        total,
        speed,
        eta,
        ..Snapshot::default()
    }
}

#[test]
fn test_format_bytes_matches_yt_dlp() {
    // Values produced by yt_dlp.utils.format_bytes.
    let cases = [
        (0.0, "0.00B"),
        (1.0, "1.00B"),
        (1023.0, "1023.00B"),
        (1024.0, "1.00KiB"),
        (1536.0, "1.50KiB"),
        (1_048_575.0, "1024.00KiB"),
        (1_048_576.0, "1.00MiB"),
        (12_900_000.0, "12.30MiB"),
        (1_073_741_824.0, "1.00GiB"),
        (1_099_511_627_776.0, "1.00TiB"),
        (1_125_899_906_842_624.0, "1.00PiB"),
        (1_152_921_504_606_846_976.0, "1.00EiB"),
    ];
    for (n, want) in cases {
        assert_eq!(format_bytes(n), want, "{n}");
    }
    assert_eq!(format_bytes(-1.0), "N/A");
    assert_eq!(format_bytes(f64::NAN), "N/A");
    assert_eq!(format_bytes(f64::INFINITY), "N/A");
}

#[test]
fn test_time_and_percent_helpers() {
    assert_eq!(format_seconds(None), " Unknown");
    assert_eq!(format_seconds(Some(10)), "00:00:10");
    assert_eq!(format_seconds(Some(3661)), "01:01:01");
    assert_eq!(format_seconds(Some(100 * 3600)), "--:--:--");
    assert_eq!(format_eta(Some(10)), "00:10");
    assert_eq!(format_eta(Some(0)), "00:00");
    assert_eq!(format_eta(Some(3661)), "01:01:01");
    assert_eq!(format_eta(None), "Unknown");
    assert_eq!(format_percent(Some(45.34)), " 45.3%");
    assert_eq!(format_percent(Some(100.0)), "100.0%");
    assert_eq!(format_percent(Some(0.0)), "  0.0%");
    assert_eq!(format_percent(None), "  N/A%");
    assert_eq!(format_speed(Some(1_258_291.2)), "   1.20MiB/s");
    assert_eq!(format_speed(None), " Unknown B/s");
}

#[test]
fn test_downloading_line_is_yt_dlp_shaped() {
    let line = render_downloading(&snap(
        5_844_000,
        Some(12_900_000),
        Some(1_258_291.2),
        Some(10),
    ));
    assert_eq!(
        line,
        "[download]  45.3% of   12.30MiB at    1.20MiB/s ETA 00:10"
    );
}

#[test]
fn test_unknown_total_prints_the_unknown_variant() {
    let mut s = snap(2_097_152, None, Some(524_288.0), None);
    s.elapsed = Some(4);
    assert_eq!(
        render_downloading(&s),
        "[download]    2.00MiB at  512.00KiB/s (00:00:04)"
    );
    s.elapsed = None;
    assert_eq!(
        render_downloading(&s),
        "[download]    2.00MiB at  512.00KiB/s"
    );
    s.speed = None;
    assert!(render_downloading(&s).ends_with(" at  Unknown B/s"));
}

#[test]
fn test_estimated_total_and_fragments() {
    let mut s = snap(1024, None, Some(1024.0), Some(5));
    s.total_estimate = Some(10 * 1024);
    s.fragment = Some((3, Some(10)));
    assert_eq!(
        render_downloading(&s),
        "[download]  10.0% of ~  10.00KiB at    1.00KiB/s ETA 00:05 (frag 3/10)"
    );
    s.fragment = Some((3, None));
    assert!(render_downloading(&s).ends_with(" (frag 3)"));
}

#[test]
fn test_zero_total_and_start_do_not_divide_by_zero() {
    assert!(render_downloading(&snap(0, Some(0), None, None)).contains("0.0%"));
    assert!(render_downloading(&snap(0, None, None, None)).contains("0.00B"));
}

#[test]
fn test_finished_line_matches_yt_dlp() {
    assert_eq!(
        render_finished(12_900_000, 10.0),
        "[download] 100% of   12.30MiB in 00:00:10 at 1.23MiB/s"
    );
    assert_eq!(
        render_finished(10, 0.0),
        "[download] 100% of     10.00B in 00:00:00"
    );
}

/// A drift between what we print and what FrostWire parses must fail here.
#[test]
fn test_printed_lines_parse_with_frostwires_regex() {
    let re = frostwire();
    let line = render_downloading(&snap(
        5_844_000,
        Some(12_900_000),
        Some(1_258_291.2),
        Some(10),
    ));
    let c = re.captures(&line).expect("progress line must match");
    assert_eq!(&c["percentage"], "45.3");
    assert_eq!(&c["size"], "12.30");
    assert_eq!(&c["unitSize"], "MiB");
    assert_eq!(&c["rate"], "1.20");
    assert_eq!(&c["unitRate"], "MiB/s");
    assert_eq!(&c["eta"], "00:10");
}

#[test]
fn test_regex_over_a_grid_of_sizes_speeds_and_etas() {
    let re = frostwire();
    let totals = [1024u64, 5000, 1 << 20, 123_456_789, 50 << 30, 3 << 40];
    let speeds = [1024.0, 4096.5, 1.5e6, 9.9e8, 2e12];
    let etas = [0u64, 9, 59, 60, 3599, 3600, 86_399, 99 * 3600 + 3599];
    for &t in &totals {
        for &sp in &speeds {
            for &eta in &etas {
                for done in [0, t / 3, t] {
                    let line = render_downloading(&snap(done, Some(t), Some(sp), Some(eta)));
                    assert!(re.is_match(&line), "{line}");
                }
            }
        }
    }
}

#[test]
fn test_reporter_throttles_and_always_ends_with_the_finished_line() {
    let mut out = Vec::new();
    {
        let mut rep = Reporter::new(&mut out, Duration::from_secs(3600));
        rep.begin(0);
        for i in 1..=50u64 {
            rep.update(i * 1024, Some(100 * 1024), None);
        }
        rep.finish(100 * 1024);
    }
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].starts_with("[download]"));
    assert!(lines[1].starts_with("[download] 100% of"));
}

#[test]
fn test_reporter_prints_every_update_with_a_zero_interval_and_fragments() {
    let mut out = Vec::new();
    {
        let mut rep = Reporter::new(&mut out, Duration::ZERO);
        rep.begin(1024);
        rep.set_fragment(2, Some(8));
        rep.update(2048, None, Some(8192));
        rep.update(4096, Some(8192), None);
        rep.line("[download] Destination: x.mp4");
    }
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.contains("(frag 2/8)"));
    assert!(text.contains("of ~"));
}
