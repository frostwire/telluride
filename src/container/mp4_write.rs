//! Writing a progressive MP4: samples stream into one `mdat`, and the `moov`
//! with the full sample tables follows it (what `ffmpeg -c copy` produces
//! without `-movflags +faststart`).
//!
//! The writer needs `Write + Seek` only to patch the 64-bit `mdat` size once
//! the data is complete; the memory it keeps is the sample tables plus about
//! one second of media per track (samples are grouped into one-second chunks
//! so players read audio and video together without seeking).
//!
//! Timeline: sample times stay as the source gave them, and
//! [`Mp4Writer::finish`] derives, per track, the edit list that makes every
//! track start at presentation time zero with the right offset between
//! tracks, which is how a TS stream that begins at ten seconds, B-frame delay
//! and AAC priming all come out in sync.
//!
//! # Example
//!
//! ```
//! use std::io::Cursor;
//! use telluride::container::mp4_write::{Mp4Writer, SampleMeta};
//! use telluride::container::{Codec, TrackKind, TrackMeta};
//! use telluride::container::mp4_read::read_tracks;
//!
//! // An AAC-LC 44.1 kHz stereo track of three silent-ish packets.
//! let mut meta = TrackMeta::new(TrackKind::Audio, Codec::Aac, 44100);
//! meta.config = vec![0x12, 0x10];
//! meta.channels = 2;
//! meta.sample_rate = 44100;
//! let mut w = Mp4Writer::new(Cursor::new(Vec::new())).unwrap();
//! let t = w.add_track(meta).unwrap();
//! for i in 0..3 {
//!     let m = SampleMeta { dts: i * 1024, cto: 0, dur: 1024, sync: true };
//!     w.write_sample(t, m, &[1, 2, 3, 4]).unwrap();
//! }
//! let mut bytes = w.finish().unwrap();
//! let tracks = read_tracks(&mut bytes).unwrap();
//! assert_eq!(tracks[0].samples.len(), 3);
//! assert_eq!(tracks[0].meta.codec, Codec::Aac);
//! ```

use super::{
    origin_seconds, rescale, unsupported, Codec, MuxError, MuxResult, TrackKind, TrackMeta,
};
use std::io::{Seek, SeekFrom, Write};

/// Timing and flags of one sample being written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleMeta {
    /// Decode time in ticks of the track's timescale.
    pub dts: i64,
    /// Composition offset in ticks.
    pub cto: i32,
    /// Duration in ticks; the next sample's `dts` should be `dts + dur`.
    pub dur: u32,
    /// True for key frames and for every audio packet.
    pub sync: bool,
}

/// What the `moov` needs to know about one written sample.
#[derive(Debug, Clone, Copy)]
struct Rec {
    size: u32,
    dur: u32,
    cto: i32,
    sync: bool,
}

/// A track being written.
struct WTrack {
    meta: TrackMeta,
    entry: Vec<u8>,
    recs: Vec<Rec>,
    /// `(file offset, sample count)` per chunk.
    chunks: Vec<(u64, u32)>,
    pend: Vec<u8>,
    pend_n: u32,
    pend_dur: u64,
    first_dts: Option<i64>,
    min_pts: i64,
    max_end: i64,
}

/// Streams samples into an MP4 file; see the module documentation.
pub struct Mp4Writer<W: Write + Seek> {
    w: W,
    pos: u64,
    mdat_at: u64,
    tracks: Vec<WTrack>,
}

/// Flush a track's pending samples when they span this many bytes.
const CHUNK_BYTES: usize = 2 * 1024 * 1024;

impl<W: Write + Seek> Mp4Writer<W> {
    /// Writes `ftyp` and the start of `mdat` to `w`.
    ///
    /// # Errors
    /// [`MuxError::Io`] when `w` fails.
    pub fn new(mut w: W) -> MuxResult<Self> {
        let ftyp = bx(
            b"ftyp",
            &[&b"isom"[..], &512u32.to_be_bytes(), b"isomiso2avc1mp41"].concat(),
        );
        w.write_all(&ftyp)?;
        // largesize mdat header, patched in finish()
        let mdat_at = ftyp.len() as u64;
        let mut head = Vec::from(1u32.to_be_bytes());
        head.extend_from_slice(b"mdat");
        head.extend_from_slice(&0u64.to_be_bytes());
        w.write_all(&head)?;
        Ok(Mp4Writer {
            w,
            pos: mdat_at + 16,
            mdat_at,
            tracks: Vec::new(),
        })
    }

    /// Adds a track and returns its index. A track that came from MP4 keeps
    /// its sample entry; one that came from MPEG-TS gets an `avc1` or `mp4a`
    /// entry built from its configuration.
    ///
    /// # Errors
    /// [`MuxError::Unsupported`] when the track has no sample entry and none
    /// can be built for its codec.
    pub fn add_track(&mut self, meta: TrackMeta) -> MuxResult<usize> {
        let entry = match &meta.mp4_entry {
            Some(e) => e.clone(),
            None => synth_entry(&meta)?,
        };
        self.tracks.push(WTrack {
            meta,
            entry,
            recs: Vec::new(),
            chunks: Vec::new(),
            pend: Vec::new(),
            pend_n: 0,
            pend_dur: 0,
            first_dts: None,
            min_pts: i64::MAX,
            max_end: i64::MIN,
        });
        Ok(self.tracks.len() - 1)
    }

    /// Appends one sample to `track` (an index returned by [`add_track`](Self::add_track)).
    ///
    /// # Errors
    /// [`MuxError::Io`] when the output fails, [`MuxError::Malformed`] for an
    /// unknown track index.
    pub fn write_sample(&mut self, track: usize, m: SampleMeta, data: &[u8]) -> MuxResult<()> {
        let size = u32::try_from(data.len())
            .map_err(|_| MuxError::Malformed("sample larger than 4 GiB".into()))?;
        let Some(t) = self.tracks.get_mut(track) else {
            return Err(MuxError::Malformed("unknown track".into()));
        };
        t.first_dts.get_or_insert(m.dts);
        t.min_pts = t.min_pts.min(m.dts + i64::from(m.cto));
        t.max_end = t.max_end.max(m.dts + i64::from(m.cto) + i64::from(m.dur));
        t.recs.push(Rec {
            size,
            dur: m.dur,
            cto: m.cto,
            sync: m.sync,
        });
        t.pend.extend_from_slice(data);
        t.pend_n += 1;
        t.pend_dur += u64::from(m.dur);
        if t.pend_dur >= u64::from(t.meta.timescale) || t.pend.len() >= CHUNK_BYTES {
            self.flush(track)?;
        }
        Ok(())
    }

    fn flush(&mut self, track: usize) -> MuxResult<()> {
        let t = &mut self.tracks[track];
        if t.pend_n == 0 {
            return Ok(());
        }
        t.chunks.push((self.pos, t.pend_n));
        self.w.write_all(&t.pend)?;
        self.pos += t.pend.len() as u64;
        t.pend.clear();
        t.pend_n = 0;
        t.pend_dur = 0;
        Ok(())
    }

    /// Writes the `moov`, patches the `mdat` size and returns the output.
    ///
    /// # Errors
    /// [`MuxError::Io`] when the output fails, [`MuxError::Malformed`] when no
    /// sample was written.
    pub fn finish(mut self) -> MuxResult<W> {
        for i in 0..self.tracks.len() {
            self.flush(i)?;
        }
        self.tracks.retain(|t| !t.recs.is_empty());
        if self.tracks.is_empty() {
            return Err(MuxError::Malformed("no samples to write".into()));
        }
        let mdat_size = self.pos - self.mdat_at;
        self.w.seek(SeekFrom::Start(self.mdat_at + 8))?;
        self.w.write_all(&mdat_size.to_be_bytes())?;
        self.w.seek(SeekFrom::Start(self.pos))?;
        let moov = self.build_moov();
        self.w.write_all(&moov)?;
        self.w.flush()?;
        Ok(self.w)
    }

    fn build_moov(&self) -> Vec<u8> {
        let firsts: Vec<(i64, u32)> = self
            .tracks
            .iter()
            .map(|t| (t.min_pts + base_po(&t.meta), t.meta.timescale))
            .collect();
        let origin = origin_seconds(&firsts);
        let mut traks = Vec::new();
        let mut movie_dur = 0u64;
        for (i, t) in self.tracks.iter().enumerate() {
            let (trak, dur_ms) = build_trak(t, i as u32 + 1, origin);
            movie_dur = movie_dur.max(dur_ms);
            traks.push(trak);
        }
        let mut mvhd = Vec::new();
        mvhd.extend_from_slice(&[0, 0, 0, 0]);
        mvhd.extend_from_slice(&0u32.to_be_bytes());
        mvhd.extend_from_slice(&0u32.to_be_bytes());
        mvhd.extend_from_slice(&1000u32.to_be_bytes());
        mvhd.extend_from_slice(&u32::try_from(movie_dur).unwrap_or(u32::MAX).to_be_bytes());
        mvhd.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        mvhd.extend_from_slice(&0x0100u16.to_be_bytes());
        mvhd.extend_from_slice(&[0; 10]);
        mvhd.extend_from_slice(&MATRIX);
        mvhd.extend_from_slice(&[0; 24]);
        mvhd.extend_from_slice(&(self.tracks.len() as u32 + 1).to_be_bytes());
        let mut body = bx(b"mvhd", &mvhd);
        for t in traks {
            body.extend_from_slice(&t);
        }
        bx(b"moov", &body)
    }
}

/// Source edit offset of a track in ticks: presentation = pts - media_time +
/// delay.
fn base_po(m: &TrackMeta) -> i64 {
    m.delay - m.media_time
}

/// The identity transformation matrix.
const MATRIX: [u8; 36] = [
    0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0x40, 0, 0, 0,
];

/// A box: size, type, payload.
fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(payload.len() + 8);
    v.extend_from_slice(&(payload.len() as u32 + 8).to_be_bytes());
    v.extend_from_slice(kind);
    v.extend_from_slice(payload);
    v
}

/// A full box (version and flags before the payload).
fn full(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(payload.len() + 4);
    p.push(version);
    p.extend_from_slice(&flags.to_be_bytes()[1..]);
    p.extend_from_slice(payload);
    bx(kind, &p)
}

fn be32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

/// Builds the `trak` of `t` and its duration in movie (millisecond) ticks.
fn build_trak(t: &WTrack, id: u32, origin: f64) -> (Vec<u8>, u64) {
    let ts = t.meta.timescale;
    let media_dur: u64 = t.recs.iter().map(|r| u64::from(r.dur)).sum();
    let first_dts = t.first_dts.unwrap_or(0);
    let po = base_po(&t.meta) - (origin * f64::from(ts)).round() as i64;
    let k = first_dts + po;
    let m = t.min_pts - first_dts;
    let mt = m.max(-k).max(0);
    let empty = k + mt;
    // presented span: from the first presented time to the end of the last sample
    let after = (t.max_end - first_dts - mt).max(0);
    let dur_ms = (rescale(empty, ts, 1000) + rescale(after, ts, 1000)).max(0) as u64;
    let mut trak = bx(b"tkhd", &tkhd(t, id, dur_ms));
    if mt != 0 || empty != 0 {
        trak.extend_from_slice(&bx(b"edts", &elst(empty, mt, after, ts)));
    }
    trak.extend_from_slice(&bx(b"mdia", &mdia(t, media_dur)));
    (bx(b"trak", &trak), dur_ms)
}

fn tkhd(t: &WTrack, id: u32, dur_ms: u64) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&be32(0x0000_0007));
    p.extend_from_slice(&be32(0));
    p.extend_from_slice(&be32(0));
    p.extend_from_slice(&be32(id));
    p.extend_from_slice(&be32(0));
    p.extend_from_slice(&be32(u32::try_from(dur_ms).unwrap_or(u32::MAX)));
    p.extend_from_slice(&[0; 8]);
    p.extend_from_slice(&[0, 0, 0, 0]);
    let volume: u16 = if t.meta.kind == TrackKind::Audio {
        0x0100
    } else {
        0
    };
    p.extend_from_slice(&volume.to_be_bytes());
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(&MATRIX);
    p.extend_from_slice(&be32(t.meta.width << 16));
    p.extend_from_slice(&be32(t.meta.height << 16));
    // flags 7 = enabled, in movie, in preview; version 0 already in p[0..4]
    let mut out = Vec::with_capacity(p.len());
    out.extend_from_slice(&p);
    out
}

fn elst(empty: i64, mt: i64, after: i64, ts: u32) -> Vec<u8> {
    let mut entries: Vec<[u8; 12]> = Vec::new();
    let entry = |dur_ms: i64, media_time: i32| {
        let mut e = [0u8; 12];
        e[..4].copy_from_slice(&be32(u32::try_from(dur_ms.max(0)).unwrap_or(u32::MAX)));
        e[4..8].copy_from_slice(&media_time.to_be_bytes());
        e[8..].copy_from_slice(&be32(0x0001_0000));
        e
    };
    if empty > 0 {
        entries.push(entry(rescale(empty, ts, 1000), -1));
    }
    entries.push(entry(
        rescale(after, ts, 1000),
        i32::try_from(mt).unwrap_or(i32::MAX),
    ));
    let mut p = be32(entries.len() as u32).to_vec();
    for e in entries {
        p.extend_from_slice(&e);
    }
    full(b"elst", 0, 0, &p)
}

fn mdia(t: &WTrack, media_dur: u64) -> Vec<u8> {
    let mut mdhd = Vec::new();
    let wide = media_dur > u64::from(u32::MAX);
    if wide {
        mdhd.extend_from_slice(&[0u8; 16]);
        mdhd.extend_from_slice(&be32(t.meta.timescale));
        mdhd.extend_from_slice(&media_dur.to_be_bytes());
    } else {
        mdhd.extend_from_slice(&[0u8; 8]);
        mdhd.extend_from_slice(&be32(t.meta.timescale));
        mdhd.extend_from_slice(&be32(media_dur as u32));
    }
    mdhd.extend_from_slice(&0x55C4u16.to_be_bytes());
    mdhd.extend_from_slice(&[0, 0]);
    let (handler, name, media_header): (&[u8; 4], &[u8], Vec<u8>) = match t.meta.kind {
        TrackKind::Video => (b"vide", b"VideoHandler\0", full(b"vmhd", 0, 1, &[0; 8])),
        TrackKind::Audio => (b"soun", b"SoundHandler\0", full(b"smhd", 0, 0, &[0; 4])),
    };
    let mut hdlr = vec![0u8; 4];
    hdlr.extend_from_slice(handler);
    hdlr.extend_from_slice(&[0; 12]);
    hdlr.extend_from_slice(name);
    let mut out = full(b"mdhd", u8::from(wide), 0, &mdhd);
    out.extend_from_slice(&full(b"hdlr", 0, 0, &hdlr));
    let dref = full(
        b"dref",
        0,
        0,
        &[&be32(1)[..], &full(b"url ", 0, 1, &[])].concat(),
    );
    let mut minf = media_header;
    minf.extend_from_slice(&bx(b"dinf", &dref));
    minf.extend_from_slice(&bx(b"stbl", &stbl(t)));
    out.extend_from_slice(&bx(b"minf", &minf));
    out
}

/// Sample tables of one track.
fn stbl(t: &WTrack) -> Vec<u8> {
    let stsd = full(b"stsd", 0, 0, &[&be32(1)[..], &t.entry].concat());
    let mut out = stsd;
    out.extend_from_slice(&stts(&t.recs));
    if t.recs.iter().any(|r| r.cto != 0) {
        out.extend_from_slice(&ctts(&t.recs));
    }
    if t.recs.iter().any(|r| !r.sync) {
        out.extend_from_slice(&stss(&t.recs));
    }
    out.extend_from_slice(&stsc(&t.chunks));
    let mut sz = be32(0).to_vec();
    sz.extend_from_slice(&be32(t.recs.len() as u32));
    for r in &t.recs {
        sz.extend_from_slice(&be32(r.size));
    }
    out.extend_from_slice(&full(b"stsz", 0, 0, &sz));
    out.extend_from_slice(&stco(&t.chunks));
    out
}

/// Run-length encodes `(count, value)` pairs of consecutive equal values.
fn runs<T: PartialEq + Copy>(values: impl Iterator<Item = T>) -> Vec<(u32, T)> {
    let mut out: Vec<(u32, T)> = Vec::new();
    for v in values {
        match out.last_mut() {
            Some((n, last)) if *last == v => *n += 1,
            _ => out.push((1, v)),
        }
    }
    out
}

fn stts(recs: &[Rec]) -> Vec<u8> {
    let r = runs(recs.iter().map(|r| r.dur));
    let mut p = be32(r.len() as u32).to_vec();
    for (n, d) in r {
        p.extend_from_slice(&be32(n));
        p.extend_from_slice(&be32(d));
    }
    full(b"stts", 0, 0, &p)
}

fn ctts(recs: &[Rec]) -> Vec<u8> {
    let r = runs(recs.iter().map(|r| r.cto));
    let negative = recs.iter().any(|r| r.cto < 0);
    let mut p = be32(r.len() as u32).to_vec();
    for (n, c) in r {
        p.extend_from_slice(&be32(n));
        p.extend_from_slice(&c.to_be_bytes());
    }
    full(b"ctts", u8::from(negative), 0, &p)
}

fn stss(recs: &[Rec]) -> Vec<u8> {
    let sync: Vec<u32> = recs
        .iter()
        .enumerate()
        .filter(|(_, r)| r.sync)
        .map(|(i, _)| i as u32 + 1)
        .collect();
    let mut p = be32(sync.len() as u32).to_vec();
    for s in sync {
        p.extend_from_slice(&be32(s));
    }
    full(b"stss", 0, 0, &p)
}

fn stsc(chunks: &[(u64, u32)]) -> Vec<u8> {
    let mut entries: Vec<(u32, u32)> = Vec::new();
    for (i, &(_, n)) in chunks.iter().enumerate() {
        if entries.last().is_none_or(|&(_, last)| last != n) {
            entries.push((i as u32 + 1, n));
        }
    }
    let mut p = be32(entries.len() as u32).to_vec();
    for (first, n) in entries {
        p.extend_from_slice(&be32(first));
        p.extend_from_slice(&be32(n));
        p.extend_from_slice(&be32(1));
    }
    full(b"stsc", 0, 0, &p)
}

fn stco(chunks: &[(u64, u32)]) -> Vec<u8> {
    let wide = chunks.iter().any(|&(o, _)| o > u64::from(u32::MAX));
    let mut p = be32(chunks.len() as u32).to_vec();
    for &(o, _) in chunks {
        if wide {
            p.extend_from_slice(&o.to_be_bytes());
        } else {
            p.extend_from_slice(&be32(o as u32));
        }
    }
    full(if wide { b"co64" } else { b"stco" }, 0, 0, &p)
}

/// Builds `avc1` or `mp4a` for a track that has no source sample entry.
fn synth_entry(m: &TrackMeta) -> MuxResult<Vec<u8>> {
    match m.codec {
        Codec::H264 if !m.config.is_empty() => {
            let mut p = vec![0u8; 6];
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&[0; 16]);
            p.extend_from_slice(&(m.width as u16).to_be_bytes());
            p.extend_from_slice(&(m.height as u16).to_be_bytes());
            p.extend_from_slice(&0x0048_0000u32.to_be_bytes());
            p.extend_from_slice(&0x0048_0000u32.to_be_bytes());
            p.extend_from_slice(&be32(0));
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&[0; 32]);
            p.extend_from_slice(&0x0018u16.to_be_bytes());
            p.extend_from_slice(&0xFFFFu16.to_be_bytes());
            p.extend_from_slice(&bx(b"avcC", &m.config));
            Ok(bx(b"avc1", &p))
        }
        Codec::Aac if !m.config.is_empty() && m.config.len() < 100 => {
            let mut p = vec![0u8; 6];
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&[0; 8]);
            p.extend_from_slice(&m.channels.to_be_bytes());
            p.extend_from_slice(&16u16.to_be_bytes());
            p.extend_from_slice(&[0; 4]);
            p.extend_from_slice(&(m.sample_rate << 16).to_be_bytes());
            p.extend_from_slice(&full(b"esds", 0, 0, &esds(&m.config)));
            Ok(bx(b"mp4a", &p))
        }
        _ => unsupported("no MP4 sample entry can be built for this codec"),
    }
}

/// The ES descriptor of an AAC track (object type 0x40, audio stream).
fn esds(asc: &[u8]) -> Vec<u8> {
    let dec_specific = [&[5u8, asc.len() as u8][..], asc].concat();
    let mut dec_config = vec![0x40, 0x15, 0, 0, 0];
    dec_config.extend_from_slice(&[0; 8]);
    dec_config.extend_from_slice(&dec_specific);
    let dec_config = [&[4u8, dec_config.len() as u8][..], &dec_config].concat();
    let mut es = vec![0, 0, 0];
    es.extend_from_slice(&dec_config);
    es.extend_from_slice(&[6, 1, 2]);
    [&[3u8, es.len() as u8][..], &es].concat()
}
