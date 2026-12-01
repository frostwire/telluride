#![no_main]
//! The progress formatters take numbers from the network (sizes, timings):
//! they must never panic, and whenever the numbers are in the range yt-dlp
//! prints with a binary unit, FrostWire's REGEX_PROGRESS must parse the line.
use libfuzzer_sys::fuzz_target;
use regex::Regex;
use std::sync::OnceLock;
use telluride::download::progress::*;

/// TellurideParser.REGEX_PROGRESS, verbatim (see tests/test_download_progress.rs).
const FROSTWIRE: &str = concat!(
    "(?is)",
    r"(?<percentage>\d{1,3}\.\d{1,3})",
    r"\% of .*?",
    r"(?<size>\d+\.\d{1,3})",
    r"(?<unitSize>[KMGTP]iB) at.*?",
    r"(?<rate>\d+\.\d{1,3})",
    r"(?<unitRate>[KMGTP]iB/s) ETA ",
    r"(?<eta>\d{1,3}\:\d{1,3})",
);

fn re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(FROSTWIRE).unwrap())
}

fn take_u64(d: &mut &[u8]) -> u64 {
    let n = d.len().min(8);
    let mut b = [0u8; 8];
    b[..n].copy_from_slice(&d[..n]);
    *d = &d[n..];
    u64::from_le_bytes(b)
}

const PIB6: f64 = 1_152_921_504_606_846_976.0; // 1024^6

fuzz_target!(|data: &[u8]| {
    let mut d = data;
    let downloaded = take_u64(&mut d);
    let total = take_u64(&mut d);
    let speed = f64::from_bits(take_u64(&mut d));
    let eta = take_u64(&mut d);
    let flags = take_u64(&mut d);
    let snap = Snapshot {
        downloaded,
        total: (flags & 1 == 0).then_some(total),
        total_estimate: (flags & 2 == 0).then_some(total),
        speed: (flags & 4 == 0).then_some(speed),
        eta: (flags & 8 == 0).then_some(eta),
        elapsed: (flags & 16 == 0).then_some(eta),
        fragment: (flags & 32 == 0).then_some((downloaded, (flags & 64 == 0).then_some(total))),
    };
    let line = render_downloading(&snap);
    assert!(line.starts_with("[download] "));
    let _ = render_finished(total, speed);
    let _ = (format_bytes(speed), format_eta(snap.eta), format_seconds(snap.eta));
    let _ = (format_percent(Some(speed)), format_speed(Some(speed)));

    // Compare as f64, the type the formatter converts to: a u64 just below 1 EiB rounds UP to
    // exactly 1 EiB there and is printed as `1.00EiB`, which FrostWire's regex does not know.
    let known = snap.total.is_some_and(|t| (1024.0..PIB6).contains(&(t as f64)))
        && snap.speed.is_some_and(|s| s.is_finite() && (1024.0..PIB6).contains(&s))
        && snap.eta.is_some_and(|e| e < 100 * 3600);
    if known {
        assert!(re().is_match(&line), "{line}");
    }
});
