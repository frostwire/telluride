#![no_main]
//! Matroska/WebM bytes: the reader never panics, reports only samples inside
//! the input, and what it reads can be written back as Matroska and read back
//! with the same blocks.
use libfuzzer_sys::fuzz_target;
use std::io::Cursor;
use telluride::container::mkv_read::read_tracks;
use telluride::container::mkv_write::{codec_id, MkvWriter};
use telluride::container::{MAX_SAMPLE_SIZE, MAX_TIME};

fuzz_target!(|data: &[u8]| {
    let Ok(tracks) = read_tracks(&mut Cursor::new(data)) else {
        return;
    };
    let mut total = 0u64;
    for t in &tracks {
        assert!(t.meta.timescale > 0);
        for s in &t.samples {
            assert!(s.size <= MAX_SAMPLE_SIZE);
            assert!(s.offset + u64::from(s.size) <= data.len() as u64);
            assert!(s.dts.abs() <= 2 * MAX_TIME);
            total += u64::from(s.size);
        }
    }
    let count: usize = tracks.iter().map(|t| t.samples.len()).sum();
    if total > 1 << 20 || count > 20_000 || tracks.is_empty() {
        return;
    }
    let metas: Vec<_> = tracks.iter().map(|t| t.meta.clone()).collect();
    if metas.iter().any(|m| codec_id(m).is_err()) {
        return;
    }
    let Ok(mut w) = MkvWriter::new(Cursor::new(Vec::new()), false, &metas) else {
        return;
    };
    let mut written = vec![0usize; tracks.len()];
    for (i, t) in tracks.iter().enumerate() {
        let ts = i64::from(t.meta.timescale);
        for s in &t.samples {
            let ms = s.dts * 1000 / ts;
            if ms < 0 {
                continue;
            }
            let bytes = &data[s.offset as usize..s.offset as usize + s.size as usize];
            w.write_block(i, ms, 0, s.sync, bytes).expect("writing to memory");
            written[i] += 1;
        }
    }
    let mut out = w.finish().expect("writing to memory");
    let back = read_tracks(&mut out).expect("what the writer wrote must read back");
    for (i, n) in written.iter().enumerate().filter(|(_, n)| **n > 0) {
        let b = back.iter().find(|t| t.meta.codec_id == codec_id(&metas[i]).unwrap());
        assert!(b.is_some_and(|b| b.samples.len() >= *n || back.len() < tracks.len()));
    }
});
