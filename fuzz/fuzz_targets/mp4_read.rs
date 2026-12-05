#![no_main]
//! MP4 bytes: the reader never panics and never allocates from a claimed
//! length alone; every sample it reports lies inside the input; and what it
//! reads can be written back as an MP4 that reads back to the same samples.
use libfuzzer_sys::fuzz_target;
use std::io::Cursor;
use telluride::container::mp4_read::read_tracks;
use telluride::container::mp4_write::{Mp4Writer, SampleMeta};
use telluride::container::MAX_SAMPLE_SIZE;

fuzz_target!(|data: &[u8]| {
    let Ok(tracks) = read_tracks(&mut Cursor::new(data)) else {
        return;
    };
    let mut total = 0u64;
    for t in &tracks {
        assert!(t.meta.timescale > 0);
        assert!(!t.samples.is_empty());
        for s in &t.samples {
            assert!(s.size <= MAX_SAMPLE_SIZE);
            assert!(s.offset + u64::from(s.size) <= data.len() as u64);
            total += u64::from(s.size);
        }
    }
    let count: usize = tracks.iter().map(|t| t.samples.len()).sum();
    if total > 1 << 20 || count > 20_000 || tracks.is_empty() {
        return;
    }
    let mut w = Mp4Writer::new(Cursor::new(Vec::new())).expect("writing to memory");
    for t in &tracks {
        let id = w.add_track(t.meta.clone()).expect("the entry came from an MP4");
        for s in &t.samples {
            let bytes = &data[s.offset as usize..s.offset as usize + s.size as usize];
            let m = SampleMeta { dts: s.dts, cto: s.cto, dur: s.dur, sync: s.sync };
            w.write_sample(id, m, bytes).expect("writing to memory");
        }
    }
    let mut out = w.finish().expect("tracks have samples");
    let back = read_tracks(&mut out).expect("what the writer wrote must read back");
    assert_eq!(back.len(), tracks.len());
    for (a, b) in tracks.iter().zip(&back) {
        assert_eq!(a.samples.len(), b.samples.len());
        for (x, y) in a.samples.iter().zip(&b.samples) {
            assert_eq!((x.size, x.sync, x.dur), (y.size, y.sync, y.dur));
        }
    }
});
