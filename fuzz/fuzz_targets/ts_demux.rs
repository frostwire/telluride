#![no_main]
//! MPEG-TS bytes: the demuxer never panics or over-allocates, and when it
//! accepts a stream the MP4 it wrote reads back with samples inside the file.
use libfuzzer_sys::fuzz_target;
use std::io::Cursor;
use telluride::container::mp4_read::read_tracks;
use telluride::container::ts::remux;

fuzz_target!(|data: &[u8]| {
    let Ok(out) = remux(data, Cursor::new(Vec::new())) else {
        return;
    };
    let bytes = out.into_inner();
    let tracks = read_tracks(&mut Cursor::new(&bytes)).expect("the remux output must read back");
    assert!(!tracks.is_empty());
    for t in &tracks {
        assert!(!t.samples.is_empty());
        for s in &t.samples {
            assert!(s.offset + u64::from(s.size) <= bytes.len() as u64);
        }
    }
});
