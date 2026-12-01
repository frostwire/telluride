#![no_main]
//! The HTML scanners must survive any bytes.
use libfuzzer_sys::fuzz_target;
use telluride::html;

fuzz_target!(|data: &[u8]| {
    let s = String::from_utf8_lossy(data);
    let _ = html::attributes(&s);
    let _ = html::meta_content(&s, &["og:title", "og:video", "uploadDate"]);
    let _ = html::title(&s);
    let _ = html::media_sources(&s);
    let _ = html::json_ld(&s);
});
