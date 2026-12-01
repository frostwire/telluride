#![no_main]
//! Master playlists: any text must give a typed result, never a panic, and
//! whatever formats come out must sort.
use libfuzzer_sys::fuzz_target;
use telluride::formats::m3u8::{is_media_playlist, parse_attributes, parse_master, M3u8Options};
use telluride::formats::sort::{sort_by_preference, SortSpec};
use telluride::url::Url;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let base = Url::parse("https://example.com/a/b/master.m3u8?q=1").expect("constant URL");
    let _ = parse_attributes(text);
    let _ = is_media_playlist(text);
    for opts in [
        M3u8Options::default(),
        M3u8Options { m3u8_id: None, live: true },
    ] {
        if let Ok(mut master) = parse_master(text, &base, &opts) {
            sort_by_preference(&mut master.formats, &SortSpec::default());
        }
    }
});
