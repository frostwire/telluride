#![no_main]
//! Any argv parses; the first non-flag argument is the URL.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let s = String::from_utf8_lossy(data);
    let argv: Vec<&str> = s.split('\0').collect();
    let args = telluride::cli::parse(argv);
    let _ = telluride::normalize::normalize_youtube_channel_url(args.page_url.as_deref().unwrap_or(""));
});
