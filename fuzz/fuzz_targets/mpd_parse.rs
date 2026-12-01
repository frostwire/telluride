#![no_main]
//! DASH manifests: no panic, no unbounded expansion, and a parsed manifest's
//! formats sort.
use libfuzzer_sys::fuzz_target;
use telluride::formats::mpd::{parse_mpd, MpdOptions};
use telluride::formats::sort::{sort_by_preference, SortSpec};
use telluride::formats::MAX_SEGMENTS;
use telluride::url::Url;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let base = Url::parse("https://example.com/a/manifest.mpd").expect("constant URL");
    for opts in [MpdOptions::default(), MpdOptions { mpd_id: None }] {
        if let Ok(mut mpd) = parse_mpd(text, &base, &opts) {
            let segments: usize = mpd.formats.iter().map(|f| f.fragments.len()).sum();
            assert!(segments <= MAX_SEGMENTS * 2, "segment cap exceeded: {segments}");
            sort_by_preference(&mut mpd.formats, &SortSpec::default());
        }
    }
});
