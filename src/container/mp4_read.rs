//! Reading ISO base media files (`.mp4`, `.m4a`, `.m4v`, `.mov`, CMAF) into
//! [`Track`]s, progressive or fragmented.
//!
//! Two layouts occur among downloads and both are read by the same code:
//!
//! - **Progressive**: a `moov` whose `stbl` boxes (`stsz`, `stsc`, `stco`,
//!   `stts`, `ctts`, `stss`) describe every sample. This is what H.264 + AAC
//!   `.mp4` files from most video websites look like.
//! - **Fragmented**: a `moov` with only a `trex` per track followed by
//!   `moof`/`mdat` pairs whose `trun` boxes list the samples. This is what
//!   DASH and HLS-fMP4 segments are, concatenated by the fragment downloader,
//!   and also what the adaptive `.mp4`/`.m4a` links of large video websites
//!   serve.
//!
//! Sample data is never loaded here: a [`Sample`] records where its bytes are
//! and the writers fetch them from the source when they copy them.
//! `moov` and each `moof` are loaded whole (capped at [`MAX_BOX`]); `mdat` is
//! skipped with a seek.
//!
//! # Not supported
//!
//! `stz2` compact sample sizes, `moof`-relative data without a `moov`
//! (a segment without its init segment), and elaborate edit lists (only the
//! leading empty edit and the first media edit are honoured).
//!
//! ```
//! use std::io::Cursor;
//! use telluride::container::mp4_read::read_tracks;
//! // Not an MP4: a typed error, not a panic.
//! assert!(read_tracks(&mut Cursor::new(vec![0u8; 3])).is_err());
//! ```

use super::{
    bad, unsupported, Codec, MuxError, MuxResult, Rd, Sample, Track, TrackKind, TrackMeta, MAX_BOX,
    MAX_SAMPLES, MAX_SAMPLE_SIZE, MAX_TIME,
};
use std::io::{Read, Seek, SeekFrom};

/// A box inside a byte slice: its four-character type and its payload.
pub type BoxRef<'a> = ([u8; 4], &'a [u8]);

/// Iterator over the boxes laid out one after another in a slice.
///
/// After the first malformed box the iterator ends, so a loop over it
/// terminates on any input.
///
/// ```
/// use telluride::container::mp4_read::Boxes;
/// let data = [0, 0, 0, 10, b'f', b'r', b'e', b'e', 1, 2];
/// let all: Vec<_> = Boxes::new(&data).collect();
/// assert_eq!(all.len(), 1);
/// let (kind, payload) = all[0].clone().unwrap();
/// assert_eq!(&kind, b"free");
/// assert_eq!(payload, &[1, 2]);
/// ```
pub struct Boxes<'a> {
    b: &'a [u8],
}

impl<'a> Boxes<'a> {
    /// Iterates the boxes of `b`.
    pub fn new(b: &'a [u8]) -> Self {
        Boxes { b }
    }
}

impl<'a> Iterator for Boxes<'a> {
    type Item = MuxResult<BoxRef<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.b.is_empty() {
            return None;
        }
        let parsed = split_box(self.b);
        match parsed {
            Ok((kind, payload, used)) => {
                self.b = &self.b[used..];
                Some(Ok((kind, payload)))
            }
            Err(e) => {
                self.b = &[];
                Some(Err(e))
            }
        }
    }
}

/// Splits the first box off `b`: type, payload and total bytes used.
fn split_box(b: &[u8]) -> MuxResult<([u8; 4], &[u8], usize)> {
    if b.len() < 8 {
        return bad("box header cut short");
    }
    let size32 = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let kind = [b[4], b[5], b[6], b[7]];
    let (header, size) = match size32 {
        1 => {
            if b.len() < 16 {
                return bad("large box header cut short");
            }
            let mut a = [0u8; 8];
            a.copy_from_slice(&b[8..16]);
            (16usize, u64::from_be_bytes(a))
        }
        0 => (8usize, b.len() as u64),
        n => (8usize, u64::from(n)),
    };
    if size < header as u64 || size > b.len() as u64 {
        return bad(format!("box {} overruns its parent", fourcc(&kind)));
    }
    let size = size as usize;
    Ok((kind, &b[header..size], size))
}

/// Printable form of a box type.
fn fourcc(k: &[u8; 4]) -> String {
    k.iter()
        .map(|&c| if c.is_ascii_graphic() { c as char } else { '?' })
        .collect()
}

/// The payload of the first child box of type `kind` in `b`.
///
/// ```
/// use telluride::container::mp4_read::find;
/// let data = [0, 0, 0, 9, b'a', b'b', b'c', b'd', 7];
/// assert_eq!(find(&data, b"abcd").unwrap(), Some(&[7u8][..]));
/// assert_eq!(find(&data, b"zzzz").unwrap(), None);
/// ```
///
/// # Errors
/// [`MuxError::Malformed`] when a box before the match is malformed.
pub fn find<'a>(b: &'a [u8], kind: &[u8; 4]) -> MuxResult<Option<&'a [u8]>> {
    for item in Boxes::new(b) {
        let (k, payload) = item?;
        if &k == kind {
            return Ok(Some(payload));
        }
    }
    Ok(None)
}

fn require<'a>(b: &'a [u8], kind: &[u8; 4]) -> MuxResult<&'a [u8]> {
    match find(b, kind)? {
        Some(p) => Ok(p),
        None => bad(format!("missing {} box", fourcc(kind))),
    }
}

/// One edit-list entry.
#[derive(Debug, Clone, Copy)]
struct Edit {
    duration: u64,
    media_time: i64,
}

/// A track while reading: its public parts plus the state fragments need.
struct Trak {
    id: u32,
    meta: TrackMeta,
    samples: Vec<Sample>,
    next_dts: i64,
}

/// `trex` defaults of one track.
#[derive(Debug, Clone, Copy, Default)]
struct Trex {
    id: u32,
    duration: u32,
    size: u32,
    flags: u32,
}

/// Parsed `moov`.
struct Moov {
    traks: Vec<Trak>,
    trex: Vec<Trex>,
}

/// Reads every audio and video track of an MP4 stream.
///
/// # Errors
/// [`MuxError::Malformed`] for corrupt or truncated structure,
/// [`MuxError::Unsupported`] for `stz2` tables.
pub fn read_tracks<R: Read + Seek>(r: &mut R) -> MuxResult<Vec<Track>> {
    let len = r.seek(SeekFrom::End(0))?;
    let mut pos = 0u64;
    let mut moov: Option<Moov> = None;
    while pos + 8 <= len {
        let (kind, header, size) = top_level_box(r, pos, len)?;
        match &kind {
            b"moov" if moov.is_none() => {
                let body = load(r, pos + header, size - header)?;
                moov = Some(parse_moov(&body, len)?);
            }
            b"moof" => {
                let Some(m) = moov.as_mut() else {
                    return bad("moof before moov: the init segment is missing");
                };
                let body = load(r, pos + header, size - header)?;
                parse_moof(&body, pos, m)?;
            }
            _ => {}
        }
        pos += size;
    }
    let Some(moov) = moov else {
        return bad("no moov box");
    };
    finish(moov, len)
}

/// Reads a top-level box header at `pos`: type, header length, total size
/// (clamped to the file for `mdat`, which a partial download may cut).
fn top_level_box<R: Read + Seek>(r: &mut R, pos: u64, len: u64) -> MuxResult<([u8; 4], u64, u64)> {
    r.seek(SeekFrom::Start(pos))?;
    let mut h = [0u8; 16];
    let want = usize::try_from((len - pos).min(16)).unwrap_or(16);
    r.read_exact(&mut h[..want])?;
    let size32 = u32::from_be_bytes([h[0], h[1], h[2], h[3]]);
    let kind = [h[4], h[5], h[6], h[7]];
    let (header, mut size) = match size32 {
        1 => {
            if want < 16 {
                return bad("large box header cut short");
            }
            let mut a = [0u8; 8];
            a.copy_from_slice(&h[8..16]);
            (16u64, u64::from_be_bytes(a))
        }
        0 => (8u64, len - pos),
        n => (8u64, u64::from(n)),
    };
    if size < header {
        return bad(format!("box {} is smaller than its header", fourcc(&kind)));
    }
    // `size` comes from the file and may be near u64::MAX: compare without adding.
    if size > len - pos {
        if &kind == b"mdat" {
            size = len - pos;
        } else {
            return bad(format!("box {} is cut off", fourcc(&kind)));
        }
    }
    Ok((kind, header, size))
}

/// Loads `n` bytes at `at`, refusing sizes above [`MAX_BOX`].
fn load<R: Read + Seek>(r: &mut R, at: u64, n: u64) -> MuxResult<Vec<u8>> {
    if n > MAX_BOX {
        return bad("box too large to parse");
    }
    r.seek(SeekFrom::Start(at))?;
    let mut buf = vec![0u8; n as usize];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Checks every sample against the file size and returns the tracks that
/// carry samples.
fn finish(moov: Moov, len: u64) -> MuxResult<Vec<Track>> {
    let mut out = Vec::new();
    for t in moov.traks {
        if t.samples.is_empty() {
            continue;
        }
        for s in &t.samples {
            if s.size > MAX_SAMPLE_SIZE
                || s.offset
                    .checked_add(u64::from(s.size))
                    .is_none_or(|e| e > len)
            {
                return bad("a sample lies outside the file");
            }
        }
        out.push(Track {
            meta: t.meta,
            samples: t.samples,
        });
    }
    Ok(out)
}

fn parse_moov(moov: &[u8], len: u64) -> MuxResult<Moov> {
    let movie_ts = match find(moov, b"mvhd")? {
        Some(p) => mvhd_timescale(p)?,
        None => 1000,
    };
    let mut traks = Vec::new();
    let mut trex = Vec::new();
    for item in Boxes::new(moov) {
        let (kind, payload) = item?;
        match &kind {
            b"trak" => {
                if let Some(t) = parse_trak(payload, movie_ts, len)? {
                    traks.push(t);
                }
            }
            b"mvex" => {
                for e in Boxes::new(payload) {
                    let (k, p) = e?;
                    if &k == b"trex" {
                        trex.push(parse_trex(p)?);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Moov { traks, trex })
}

fn mvhd_timescale(p: &[u8]) -> MuxResult<u32> {
    let mut r = Rd::new(p);
    let version = r.u8()?;
    r.skip(3)?;
    r.skip(if version == 1 { 16 } else { 8 })?;
    r.u32()
}

fn parse_trex(p: &[u8]) -> MuxResult<Trex> {
    let mut r = Rd::new(p);
    r.skip(4)?;
    let id = r.u32()?;
    r.skip(4)?;
    Ok(Trex {
        id,
        duration: r.u32()?,
        size: r.u32()?,
        flags: r.u32()?,
    })
}

/// Parses one `trak`; `None` for tracks that are neither video nor audio.
fn parse_trak(trak: &[u8], movie_ts: u32, len: u64) -> MuxResult<Option<Trak>> {
    let tkhd = require(trak, b"tkhd")?;
    let id = {
        let mut r = Rd::new(tkhd);
        let version = r.u8()?;
        r.skip(3)?;
        r.skip(if version == 1 { 16 } else { 8 })?;
        r.u32()?
    };
    let mdia = require(trak, b"mdia")?;
    let timescale = {
        let mdhd = require(mdia, b"mdhd")?;
        let mut r = Rd::new(mdhd);
        let version = r.u8()?;
        r.skip(3)?;
        r.skip(if version == 1 { 16 } else { 8 })?;
        r.u32()?
    };
    let hdlr = require(mdia, b"hdlr")?;
    let handler = {
        let mut r = Rd::new(hdlr);
        r.skip(8)?;
        r.take(4)?.to_vec()
    };
    let kind = match handler.as_slice() {
        b"vide" => TrackKind::Video,
        b"soun" => TrackKind::Audio,
        _ => return Ok(None),
    };
    if timescale == 0 {
        return bad("track with a zero timescale");
    }
    let stbl = require(require(mdia, b"minf")?, b"stbl")?;
    let entry = first_sample_entry(require(stbl, b"stsd")?)?;
    let mut meta = parse_entry(kind, &entry, timescale)?;
    apply_edits(trak, movie_ts, &mut meta)?;
    let samples = build_samples(stbl, len)?;
    let next_dts = samples.last().map_or(0, |s| s.dts + i64::from(s.dur));
    Ok(Some(Trak {
        id,
        meta,
        samples,
        next_dts,
    }))
}

/// The first sample entry of an `stsd` payload, with its box header.
fn first_sample_entry(stsd: &[u8]) -> MuxResult<Vec<u8>> {
    let mut r = Rd::new(stsd);
    r.skip(4)?;
    if r.u32()? == 0 {
        return bad("stsd without entries");
    }
    let rest = r.rest();
    let (_, _, used) = split_box(rest)?;
    Ok(rest[..used].to_vec())
}

/// Leading empty edits become `delay`, the first media edit `media_time`.
fn apply_edits(trak: &[u8], movie_ts: u32, meta: &mut TrackMeta) -> MuxResult<()> {
    let Some(edts) = find(trak, b"edts")? else {
        return Ok(());
    };
    let Some(elst) = find(edts, b"elst")? else {
        return Ok(());
    };
    let mut delay_movie = 0u64;
    for e in parse_elst(elst)? {
        if e.media_time < 0 {
            delay_movie = delay_movie.saturating_add(e.duration);
        } else {
            meta.media_time = e.media_time.min(MAX_TIME);
            break;
        }
    }
    meta.delay = super::rescale(
        i64::try_from(delay_movie).unwrap_or(i64::MAX).min(MAX_TIME),
        movie_ts,
        meta.timescale,
    );
    Ok(())
}

fn parse_elst(p: &[u8]) -> MuxResult<Vec<Edit>> {
    let mut r = Rd::new(p);
    let version = r.u8()?;
    r.skip(3)?;
    let n = r.u32()? as usize;
    let per = if version == 1 { 20 } else { 12 };
    if n > r.left() / per {
        return bad("elst entry count exceeds its box");
    }
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let (duration, media_time) = if version == 1 {
            (r.u64()?, r.u64()? as i64)
        } else {
            (u64::from(r.u32()?), i64::from(r.i32()?))
        };
        r.skip(4)?;
        out.push(Edit {
            duration,
            media_time,
        });
    }
    Ok(out)
}

/// Codec, parameters and configuration from a sample entry box.
fn parse_entry(kind: TrackKind, entry: &[u8], timescale: u32) -> MuxResult<TrackMeta> {
    let (fourcc_, payload, _) = split_box(entry)?;
    let mut meta = TrackMeta::new(kind, Codec::Other, timescale);
    meta.mp4_entry = Some(entry.to_vec());
    let mut r = Rd::new(payload);
    let children: &[u8] = match kind {
        TrackKind::Video => {
            r.skip(24)?;
            meta.width = u32::from(r.u16()?);
            meta.height = u32::from(r.u16()?);
            r.skip(50)?;
            r.rest()
        }
        TrackKind::Audio => {
            r.skip(8)?;
            let version = r.u16()?;
            r.skip(6)?;
            meta.channels = r.u16()?;
            r.skip(6)?;
            meta.sample_rate = r.u32()? >> 16;
            r.skip(match version {
                1 => 16,
                2 => 36,
                _ => 0,
            })?;
            r.rest()
        }
    };
    match (&fourcc_, kind) {
        (b"avc1" | b"avc3", TrackKind::Video) => {
            set_config(&mut meta, children, b"avcC", Codec::H264)
        }
        (b"hvc1" | b"hev1", TrackKind::Video) => {
            set_config(&mut meta, children, b"hvcC", Codec::H265)
        }
        (b"av01", TrackKind::Video) => set_config(&mut meta, children, b"av1C", Codec::Av1),
        (b"vp09", TrackKind::Video) => {
            meta.codec = Codec::Vp9;
            Ok(())
        }
        (b"vp08", TrackKind::Video) => {
            meta.codec = Codec::Vp8;
            Ok(())
        }
        (b"mp4a", TrackKind::Audio) => set_aac(&mut meta, children),
        (b"Opus", TrackKind::Audio) => set_opus(&mut meta, children),
        _ => Ok(()),
    }?;
    Ok(meta)
}

fn set_config(
    meta: &mut TrackMeta,
    children: &[u8],
    kind: &[u8; 4],
    codec: Codec,
) -> MuxResult<()> {
    if let Some(cfg) = find(children, kind)? {
        meta.codec = codec;
        meta.config = cfg.to_vec();
    }
    Ok(())
}

fn set_aac(meta: &mut TrackMeta, children: &[u8]) -> MuxResult<()> {
    let Some(esds) = find(children, b"esds")? else {
        return Ok(());
    };
    let Some((object_type, asc)) = parse_esds(esds) else {
        return Ok(());
    };
    match object_type {
        0x40 | 0x66..=0x68 if !asc.is_empty() => {
            meta.codec = Codec::Aac;
            meta.config = asc;
        }
        0x69 | 0x6B => meta.codec = Codec::Mp3,
        _ => {}
    }
    Ok(())
}

fn set_opus(meta: &mut TrackMeta, children: &[u8]) -> MuxResult<()> {
    if let Some(dops) = find(children, b"dOps")? {
        if let Some(head) = opus_head_from_dops(dops) {
            let pre_skip = u64::from(u16::from_le_bytes([head[10], head[11]]));
            meta.codec_delay_ns = pre_skip * 1_000_000_000 / 48_000;
            meta.seek_preroll_ns = 80_000_000;
            meta.codec = Codec::Opus;
            meta.config = head;
        }
    }
    Ok(())
}

/// `(objectTypeIndication, DecoderSpecificInfo)` from an `esds` payload.
///
/// ```
/// use telluride::container::mp4_read::parse_esds;
/// // ES_Descr{ DecoderConfigDescr{ DecSpecificInfo{ 0x12 0x10 } } }
/// let esds = [
///     0, 0, 0, 0, // version and flags
///     3, 25, 0, 0, 0, // ES_Descr, ES_ID, flags
///     4, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // DecoderConfigDescr
///     5, 2, 0x12, 0x10, // DecSpecificInfo
///     6, 1, 2,
/// ];
/// assert_eq!(parse_esds(&esds), Some((0x40, vec![0x12, 0x10])));
/// assert_eq!(parse_esds(&[0, 0, 0, 0]), None);
/// ```
pub fn parse_esds(p: &[u8]) -> Option<(u8, Vec<u8>)> {
    let mut r = Rd::new(p);
    r.skip(4).ok()?;
    let (tag, body) = descriptor(&mut r)?;
    if tag != 3 {
        return None;
    }
    let mut r = Rd::new(body);
    r.skip(2).ok()?;
    let flags = r.u8().ok()?;
    if flags & 0x80 != 0 {
        r.skip(2).ok()?;
    }
    if flags & 0x40 != 0 {
        let n = r.u8().ok()?;
        r.skip(usize::from(n)).ok()?;
    }
    if flags & 0x20 != 0 {
        r.skip(2).ok()?;
    }
    let (tag, body) = descriptor(&mut r)?;
    if tag != 4 {
        return None;
    }
    let mut r = Rd::new(body);
    let object_type = r.u8().ok()?;
    r.skip(12).ok()?;
    let (tag, body) = descriptor(&mut r)?;
    (tag == 5).then(|| (object_type, body.to_vec()))
}

/// One MPEG-4 descriptor: tag and body (expandable length of up to 4 bytes).
fn descriptor<'a>(r: &mut Rd<'a>) -> Option<(u8, &'a [u8])> {
    let tag = r.u8().ok()?;
    let mut len = 0usize;
    for _ in 0..4 {
        let b = r.u8().ok()?;
        len = (len << 7) | usize::from(b & 0x7F);
        if b & 0x80 == 0 {
            break;
        }
    }
    Some((tag, r.take(len).ok()?))
}

/// Converts an MP4 `dOps` payload to an `OpusHead` packet (RFC 7845 section
/// 5.1): the same fields, little-endian instead of big-endian.
///
/// ```
/// use telluride::container::mp4_read::opus_head_from_dops;
/// // version 0, 2 channels, pre-skip 312, 48 kHz, gain 0, family 0
/// let dops = [0, 2, 0x01, 0x38, 0, 0, 0xBB, 0x80, 0, 0, 0];
/// let head = opus_head_from_dops(&dops).unwrap();
/// assert_eq!(&head[..8], b"OpusHead");
/// assert_eq!(head[8], 1); // version
/// assert_eq!(u16::from_le_bytes([head[10], head[11]]), 312);
/// ```
pub fn opus_head_from_dops(dops: &[u8]) -> Option<Vec<u8>> {
    let mut r = Rd::new(dops);
    r.u8().ok()?;
    let channels = r.u8().ok()?;
    let pre_skip = r.u16().ok()?;
    let rate = r.u32().ok()?;
    let gain = r.u16().ok()?;
    let family = r.u8().ok()?;
    let mut head = Vec::with_capacity(19 + r.left());
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(channels);
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&rate.to_le_bytes());
    head.extend_from_slice(&gain.to_le_bytes());
    head.push(family);
    if family != 0 {
        head.extend_from_slice(r.take(2 + usize::from(channels)).ok()?);
    }
    Some(head)
}

/// Fixed-size table entry reader: a count followed by `per` bytes each,
/// checked against the box length.
fn table<'a>(r: &mut Rd<'a>, per: usize) -> MuxResult<(usize, &'a [u8])> {
    let n = r.u32()? as usize;
    if n > MAX_SAMPLES.max(1 << 20) || n > r.left() / per {
        return bad("table entry count exceeds its box");
    }
    Ok((n, r.take(n * per)?))
}

/// Builds the sample list of a progressive track from its `stbl`.
fn build_samples(stbl: &[u8], len: u64) -> MuxResult<Vec<Sample>> {
    let sizes = parse_stsz(stbl)?;
    if sizes.is_empty() {
        return Ok(Vec::new());
    }
    let mut samples = place_samples(stbl, &sizes, len)?;
    apply_stts(stbl, &mut samples)?;
    apply_ctts(stbl, &mut samples)?;
    apply_stss(stbl, &mut samples)?;
    Ok(samples)
}

fn parse_stsz(stbl: &[u8]) -> MuxResult<Vec<u32>> {
    if find(stbl, b"stz2")?.is_some() {
        return unsupported("compact sample sizes (stz2)");
    }
    let Some(stsz) = find(stbl, b"stsz")? else {
        return Ok(Vec::new());
    };
    let mut r = Rd::new(stsz);
    r.skip(4)?;
    let constant = r.u32()?;
    let count = r.u32()? as usize;
    if count > MAX_SAMPLES {
        return bad("too many samples");
    }
    if constant != 0 {
        return Ok(vec![constant; count]);
    }
    if count > r.left() / 4 {
        return bad("stsz entry count exceeds its box");
    }
    (0..count).map(|_| r.u32()).collect()
}

fn place_samples(stbl: &[u8], sizes: &[u32], len: u64) -> MuxResult<Vec<Sample>> {
    let stsc = require(stbl, b"stsc")?;
    let (nruns, runs) = table(&mut skip4(stsc)?, 12)?;
    let offsets = chunk_offsets(stbl)?;
    let run_at = |i: usize| -> MuxResult<(u32, u32)> {
        let mut r = Rd::new(&runs[i * 12..i * 12 + 12]);
        Ok((r.u32()?, r.u32()?))
    };
    let mut samples = Vec::with_capacity(sizes.len());
    let (mut run, mut spc) = (0usize, 0u32);
    let mut idx = 0usize;
    for (ci, &chunk_off) in offsets.iter().enumerate() {
        let chunk_no = (ci + 1) as u64;
        while run < nruns && u64::from(run_at(run)?.0) <= chunk_no {
            spc = run_at(run)?.1;
            run += 1;
        }
        let mut off = chunk_off;
        for _ in 0..spc {
            let Some(&size) = sizes.get(idx) else {
                break;
            };
            if off > len {
                return bad("chunk offset past the end of the file");
            }
            samples.push(Sample {
                offset: off,
                size,
                dts: 0,
                cto: 0,
                dur: 0,
                sync: true,
            });
            off = off.saturating_add(u64::from(size));
            idx += 1;
        }
    }
    if samples.len() != sizes.len() {
        return bad("sample table does not cover every sample");
    }
    Ok(samples)
}

fn skip4(p: &[u8]) -> MuxResult<Rd<'_>> {
    let mut r = Rd::new(p);
    r.skip(4)?;
    Ok(r)
}

fn chunk_offsets(stbl: &[u8]) -> MuxResult<Vec<u64>> {
    if let Some(co64) = find(stbl, b"co64")? {
        let (n, t) = table(&mut skip4(co64)?, 8)?;
        let mut r = Rd::new(t);
        return (0..n).map(|_| r.u64()).collect();
    }
    let stco = require(stbl, b"stco")?;
    let (n, t) = table(&mut skip4(stco)?, 4)?;
    let mut r = Rd::new(t);
    (0..n).map(|_| r.u32().map(u64::from)).collect()
}

fn apply_stts(stbl: &[u8], samples: &mut [Sample]) -> MuxResult<()> {
    let stts = require(stbl, b"stts")?;
    let (n, t) = table(&mut skip4(stts)?, 8)?;
    let mut r = Rd::new(t);
    let (mut i, mut dts) = (0usize, 0i64);
    for _ in 0..n {
        let (count, delta) = (r.u32()?, r.u32()?);
        for _ in 0..count {
            let Some(s) = samples.get_mut(i) else {
                return Ok(());
            };
            s.dts = dts;
            s.dur = delta;
            dts += i64::from(delta);
            i += 1;
        }
    }
    if i < samples.len() {
        return bad("stts covers fewer samples than stsz");
    }
    Ok(())
}

fn apply_ctts(stbl: &[u8], samples: &mut [Sample]) -> MuxResult<()> {
    let Some(ctts) = find(stbl, b"ctts")? else {
        return Ok(());
    };
    let mut head = Rd::new(ctts);
    let version = head.u8()?;
    head.skip(3)?;
    let (n, t) = table(&mut head, 8)?;
    let mut r = Rd::new(t);
    let mut i = 0usize;
    for _ in 0..n {
        let (count, off) = (r.u32()?, r.u32()?);
        let cto = if version == 1 {
            off as i32
        } else {
            i32::try_from(off).map_err(|_| MuxError::Malformed("ctts offset too large".into()))?
        };
        for _ in 0..count {
            let Some(s) = samples.get_mut(i) else {
                return Ok(());
            };
            s.cto = cto;
            i += 1;
        }
    }
    Ok(())
}

fn apply_stss(stbl: &[u8], samples: &mut [Sample]) -> MuxResult<()> {
    let Some(stss) = find(stbl, b"stss")? else {
        return Ok(());
    };
    let (n, t) = table(&mut skip4(stss)?, 4)?;
    for s in samples.iter_mut() {
        s.sync = false;
    }
    let mut r = Rd::new(t);
    for _ in 0..n {
        let no = r.u32()? as usize;
        if let Some(s) = no.checked_sub(1).and_then(|i| samples.get_mut(i)) {
            s.sync = true;
        }
    }
    Ok(())
}

/// Parsed `tfhd`.
struct Tfhd {
    id: u32,
    base: Option<u64>,
    duration: Option<u32>,
    size: Option<u32>,
    flags: Option<u32>,
}

fn parse_tfhd(p: &[u8]) -> MuxResult<Tfhd> {
    let mut r = Rd::new(p);
    let flags = r.u32()? & 0x00FF_FFFF;
    let id = r.u32()?;
    let base = if flags & 0x1 != 0 {
        Some(r.u64()?)
    } else {
        None
    };
    if flags & 0x2 != 0 {
        r.skip(4)?;
    }
    let mut opt = |bit: u32| -> MuxResult<Option<u32>> {
        if flags & bit != 0 {
            Ok(Some(r.u32()?))
        } else {
            Ok(None)
        }
    };
    Ok(Tfhd {
        id,
        base,
        duration: opt(0x8)?,
        size: opt(0x10)?,
        flags: opt(0x20)?,
    })
}

fn parse_moof(moof: &[u8], moof_start: u64, m: &mut Moov) -> MuxResult<()> {
    for item in Boxes::new(moof) {
        let (kind, traf) = item?;
        if &kind != b"traf" {
            continue;
        }
        let tfhd = parse_tfhd(require(traf, b"tfhd")?)?;
        let Some(ti) = m.traks.iter().position(|t| t.id == tfhd.id) else {
            continue;
        };
        let trex = m
            .trex
            .iter()
            .find(|t| t.id == tfhd.id)
            .copied()
            .unwrap_or_default();
        let trak = &mut m.traks[ti];
        if let Some(tfdt) = find(traf, b"tfdt")? {
            apply_tfdt(tfdt, trak)?;
        }
        let base = tfhd.base.unwrap_or(moof_start);
        let defaults = (
            tfhd.duration.unwrap_or(trex.duration),
            tfhd.size.unwrap_or(trex.size),
            tfhd.flags.unwrap_or(trex.flags),
        );
        let mut next_offset = base;
        for run in Boxes::new(traf) {
            let (k, p) = run?;
            if &k == b"trun" {
                next_offset = parse_trun(p, base, next_offset, defaults, trak)?;
            }
        }
    }
    Ok(())
}

/// Honours `tfdt`: the first fragment starts the track's timeline at its base
/// decode time, and a later jump forward stretches the last sample so the
/// other track stays in sync (a skipped fragment).
fn apply_tfdt(p: &[u8], trak: &mut Trak) -> MuxResult<()> {
    let mut r = Rd::new(p);
    let version = r.u8()?;
    r.skip(3)?;
    let base = if version == 1 {
        r.u64()?
    } else {
        u64::from(r.u32()?)
    };
    let base = i64::try_from(base)
        .ok()
        .filter(|b| *b <= MAX_TIME)
        .ok_or_else(|| MuxError::Malformed("tfdt too large".into()))?;
    if trak.samples.is_empty() {
        trak.next_dts = base;
    } else if base > trak.next_dts {
        let gap = u32::try_from(base - trak.next_dts).unwrap_or(u32::MAX);
        if let Some(last) = trak.samples.last_mut() {
            last.dur = last.dur.saturating_add(gap);
        }
        trak.next_dts = base;
    }
    Ok(())
}

/// Appends the samples of one `trun`; returns the offset after its data.
fn parse_trun(
    p: &[u8],
    base: u64,
    next_offset: u64,
    (def_dur, def_size, def_flags): (u32, u32, u32),
    trak: &mut Trak,
) -> MuxResult<u64> {
    let mut r = Rd::new(p);
    let head = r.u32()?;
    let (version, flags) = (head >> 24, head & 0x00FF_FFFF);
    let count = r.u32()? as usize;
    let mut offset = if flags & 0x1 != 0 {
        let d = i64::from(r.i32()?);
        u64::try_from(i128::from(base) + i128::from(d))
            .map_err(|_| MuxError::Malformed("trun data offset before the file".into()))?
    } else {
        next_offset
    };
    let first_flags = if flags & 0x4 != 0 {
        Some(r.u32()?)
    } else {
        None
    };
    let per: usize = [0x100u32, 0x200, 0x400, 0x800]
        .iter()
        .filter(|b| flags & **b != 0)
        .count()
        * 4;
    if trak.samples.len() + count > MAX_SAMPLES || (per > 0 && count > r.left() / per) {
        return bad("trun sample count exceeds its box");
    }
    for i in 0..count {
        let dur = if flags & 0x100 != 0 {
            r.u32()?
        } else {
            def_dur
        };
        let size = if flags & 0x200 != 0 {
            r.u32()?
        } else {
            def_size
        };
        let sflags = match (flags & 0x400 != 0, i, first_flags) {
            (true, _, _) => r.u32()?,
            (false, 0, Some(f)) => f,
            _ => def_flags,
        };
        let cto = if flags & 0x800 != 0 {
            let raw = r.u32()?;
            if version == 1 {
                raw as i32
            } else {
                i32::try_from(raw).map_err(|_| MuxError::Malformed("cto too large".into()))?
            }
        } else {
            0
        };
        if size == 0 && flags & 0x200 == 0 && def_size == 0 {
            return bad("trun sample without a size");
        }
        trak.samples.push(Sample {
            offset,
            size,
            dts: trak.next_dts,
            cto,
            dur,
            sync: sflags & 0x0001_0000 == 0,
        });
        trak.next_dts += i64::from(dur);
        offset = offset.saturating_add(u64::from(size));
    }
    Ok(offset)
}
