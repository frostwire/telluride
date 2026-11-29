#![no_main]
//! Text parsers used by every extractor.
use libfuzzer_sys::fuzz_target;
use telluride::util::*;

fuzz_target!(|data: &[u8]| {
    let s = String::from_utf8_lossy(data);
    let _ = html_unescape(&s);
    let _ = str_to_int(&s);
    let _ = parse_duration(&s);
    let _ = unified_date(&s);
    let _ = clean_text(&s);
    let t = truncate_for_log(&s, 17);
    assert!(t.chars().count() <= 20);
});
