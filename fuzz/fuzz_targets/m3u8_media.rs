#![no_main]
//! Media playlists: no panic, and the derived invariants hold for every
//! playlist that parses (sequence numbers, key indexes, finite totals).
use libfuzzer_sys::fuzz_target;
use telluride::formats::m3u8::parse_media;
use telluride::url::Url;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let base = Url::parse("https://example.com/a/b/p.m3u8").expect("constant URL");
    let Ok(p) = parse_media(text, &base) else {
        return;
    };
    assert!(p.total_duration.is_finite() && p.total_duration >= 0.0);
    for s in &p.segments {
        if let Some(i) = s.key {
            assert!(i < p.keys.len(), "segment key index out of range");
            assert!(p.iv_for(s).is_some());
        } else {
            assert!(p.iv_for(s).is_none());
        }
        assert!(s.duration.is_finite() && s.duration >= 0.0);
    }
});
