#![no_main]
//! The generic extractor's page scraper: any page, any base URL.
use libfuzzer_sys::fuzz_target;
use telluride::extractor::generic::{disposition_extension, scrape_page};
use telluride::url::Url;

fuzz_target!(|data: &[u8]| {
    let s = String::from_utf8_lossy(data);
    disposition_extension(&s);
    disposition_extension(&format!("attachment; filename={s}"));
    let base = Url::parse("https://example.com/a/b.html").unwrap();
    if let Some(info) = scrape_page(&base, &s) {
        assert!(!info.formats.is_empty());
    }
});
