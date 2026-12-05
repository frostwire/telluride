//! Reading Matroska and WebM (`.webm`, `.mkv`, `.weba`, `.mka`) into
//! [`Track`]s.
//!
//! The reader walks the EBML tree with seeks: `Info` and `Tracks` are loaded
//! (capped at [`MAX_BOX`]), clusters are scanned block by block, and a block's
//! payload is only recorded as an offset and a size. Clusters and the segment
//! may have an unknown size (live and some streamed files); a cluster of
//! unknown size ends where the next top-level element begins.
//!
//! Block times are in the file's `TimestampScale`; the track's timescale is
//! `1e9 / TimestampScale` (1000 for the usual millisecond scale), and
//! `dts == pts` because Matroska stores no decode times.
//!
//! # Not supported
//!
//! Laced blocks (used for Vorbis in some `.mka` files, never by video
//! websites) and tracks with `ContentEncodings` (compression or encryption)
//! are refused with [`MuxError::Unsupported`].
//!
//! ```
//! use std::io::Cursor;
//! use telluride::container::mkv_read::read_tracks;
//! assert!(read_tracks(&mut Cursor::new(vec![0x1A, 0x45, 0xDF, 0xA3])).is_err());
//! ```

use super::{
    bad, unsupported, Codec, MuxError, MuxResult, Sample, Track, TrackKind, TrackMeta, MAX_BOX,
    MAX_SAMPLES, MAX_SAMPLE_SIZE, MAX_TIME,
};
use std::io::{Read, Seek, SeekFrom};

/// EBML element ids used by the reader and the writer.
pub mod id {
    /// EBML header.
    pub const EBML: u32 = 0x1A45_DFA3;
    /// `DocType`.
    pub const DOC_TYPE: u32 = 0x4282;
    /// Segment.
    pub const SEGMENT: u32 = 0x1853_8067;
    /// SeekHead.
    pub const SEEK_HEAD: u32 = 0x114D_9B74;
    /// Info.
    pub const INFO: u32 = 0x1549_A966;
    /// TimestampScale.
    pub const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
    /// Tracks.
    pub const TRACKS: u32 = 0x1654_AE6B;
    /// TrackEntry.
    pub const TRACK_ENTRY: u32 = 0xAE;
    /// TrackNumber.
    pub const TRACK_NUMBER: u32 = 0xD7;
    /// TrackType.
    pub const TRACK_TYPE: u32 = 0x83;
    /// CodecID.
    pub const CODEC_ID: u32 = 0x86;
    /// CodecPrivate.
    pub const CODEC_PRIVATE: u32 = 0x63A2;
    /// CodecDelay.
    pub const CODEC_DELAY: u32 = 0x56AA;
    /// SeekPreRoll.
    pub const SEEK_PRE_ROLL: u32 = 0x56BB;
    /// DefaultDuration.
    pub const DEFAULT_DURATION: u32 = 0x23_E383;
    /// ContentEncodings.
    pub const CONTENT_ENCODINGS: u32 = 0x6D80;
    /// Video.
    pub const VIDEO: u32 = 0xE0;
    /// PixelWidth.
    pub const PIXEL_WIDTH: u32 = 0xB0;
    /// PixelHeight.
    pub const PIXEL_HEIGHT: u32 = 0xBA;
    /// Audio.
    pub const AUDIO: u32 = 0xE1;
    /// SamplingFrequency.
    pub const SAMPLING_FREQUENCY: u32 = 0xB5;
    /// Channels.
    pub const CHANNELS: u32 = 0x9F;
    /// Cluster.
    pub const CLUSTER: u32 = 0x1F43_B675;
    /// Cluster Timecode.
    pub const TIMECODE: u32 = 0xE7;
    /// SimpleBlock.
    pub const SIMPLE_BLOCK: u32 = 0xA3;
    /// BlockGroup.
    pub const BLOCK_GROUP: u32 = 0xA0;
    /// Block.
    pub const BLOCK: u32 = 0xA1;
    /// BlockDuration.
    pub const BLOCK_DURATION: u32 = 0x9B;
    /// ReferenceBlock.
    pub const REFERENCE_BLOCK: u32 = 0xFB;
    /// Cues.
    pub const CUES: u32 = 0x1C53_BB6B;
    /// Tags.
    pub const TAGS: u32 = 0x1254_C367;
    /// Chapters.
    pub const CHAPTERS: u32 = 0x1043_A770;
    /// Attachments.
    pub const ATTACHMENTS: u32 = 0x1941_A469;
}

/// An element header: id, payload size (`None` when unknown) and header length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Element id with its length marker bits, as written in the file.
    pub id: u32,
    /// Payload size, `None` for the "unknown size" marker.
    pub size: Option<u64>,
    /// Bytes the header itself takes.
    pub len: u64,
}

/// Reads an element header; `Ok(None)` at a clean end of stream.
///
/// ```
/// use telluride::container::mkv_read::{read_header, Header};
/// // id 0xA3 (SimpleBlock), size 5
/// let h = read_header(&mut &[0xA3u8, 0x85][..]).unwrap().unwrap();
/// assert_eq!(h, Header { id: 0xA3, size: Some(5), len: 2 });
/// assert!(read_header(&mut &[][..]).unwrap().is_none());
/// ```
///
/// # Errors
/// [`MuxError::Malformed`] for an invalid id or size marker or a cut header.
pub fn read_header<R: Read>(r: &mut R) -> MuxResult<Option<Header>> {
    let mut first = [0u8; 1];
    if super::read_up_to(r, &mut first)? == 0 {
        return Ok(None);
    }
    let id_len = first[0].leading_zeros() as usize + 1;
    if id_len > 4 {
        return bad("invalid EBML element id");
    }
    let mut id = u32::from(first[0]);
    for _ in 1..id_len {
        id = (id << 8) | u32::from(read_byte(r)?);
    }
    let b = read_byte(r)?;
    let size_len = b.leading_zeros() as usize + 1;
    if size_len > 8 {
        return bad("invalid EBML size");
    }
    let mask = 0xFFu64 >> size_len;
    let mut val = u64::from(b) & mask;
    let mut ones = val == mask;
    for _ in 1..size_len {
        let n = read_byte(r)?;
        ones &= n == 0xFF;
        val = (val << 8) | u64::from(n);
    }
    Ok(Some(Header {
        id,
        size: if ones { None } else { Some(val) },
        len: (id_len + size_len) as u64,
    }))
}

fn read_byte<R: Read>(r: &mut R) -> MuxResult<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

/// Elements laid end to end in a byte slice (the children of a master
/// element that was loaded into memory). Ends after the first bad element.
///
/// ```
/// use telluride::container::mkv_read::Elements;
/// let data = [0xD7, 0x81, 0x01, 0x83, 0x81, 0x02];
/// let all: Vec<_> = Elements::new(&data).map(|e| e.unwrap()).collect();
/// assert_eq!(all, vec![(0xD7, &[1u8][..]), (0x83, &[2u8][..])]);
/// ```
pub struct Elements<'a> {
    b: &'a [u8],
}

impl<'a> Elements<'a> {
    /// Iterates the elements of `b`.
    pub fn new(b: &'a [u8]) -> Self {
        Elements { b }
    }
}

impl<'a> Iterator for Elements<'a> {
    type Item = MuxResult<(u32, &'a [u8])>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.b.is_empty() {
            return None;
        }
        let mut cur = self.b;
        let parsed = (|| {
            let h = read_header(&mut cur)?.ok_or(MuxError::Malformed("empty".into()))?;
            let Some(size) = h.size else {
                return bad("unknown-size element inside a loaded element");
            };
            if size > cur.len() as u64 {
                return bad("element overruns its parent");
            }
            Ok((h.id, size as usize))
        })();
        match parsed {
            Ok((id, size)) => {
                let (payload, rest) = cur.split_at(size);
                self.b = rest;
                Some(Ok((id, payload)))
            }
            Err(e) => {
                self.b = &[];
                Some(Err(e))
            }
        }
    }
}

/// Big-endian unsigned integer of 0 to 8 bytes.
fn uint(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0u64, |a, &x| (a << 8) | u64::from(x))
}

/// Big-endian float of 4 or 8 bytes.
fn float(b: &[u8]) -> Option<f64> {
    match b.len() {
        4 => Some(f64::from(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))),
        8 => {
            let mut a = [0u8; 8];
            a.copy_from_slice(b);
            Some(f64::from_be_bytes(a))
        }
        _ => None,
    }
}

/// One `TrackEntry` while reading.
struct Entry {
    number: u64,
    meta: TrackMeta,
    default_duration_ns: u64,
    samples: Vec<Sample>,
}

/// Reads every video and audio track of a Matroska or WebM stream.
///
/// # Errors
/// [`MuxError::Malformed`] for corrupt structure, [`MuxError::Unsupported`]
/// for laced blocks, content encodings or an odd `TimestampScale`.
pub fn read_tracks<R: Read + Seek>(r: &mut R) -> MuxResult<Vec<Track>> {
    let len = r.seek(SeekFrom::End(0))?;
    r.seek(SeekFrom::Start(0))?;
    let Some(head) = read_header(r)? else {
        return bad("empty file");
    };
    if head.id != id::EBML {
        return bad("no EBML header");
    }
    let doc = load(r, head.size.unwrap_or(u64::MAX), len)?;
    check_doctype(&doc)?;
    let mut state = State {
        scale_ns: 1_000_000,
        entries: Vec::new(),
    };
    loop {
        let at = r.stream_position()?;
        let Some(h) = read_header(r)? else {
            break;
        };
        let end = h.size.map(|s| at + h.len + s).unwrap_or(len).min(len);
        if h.id == id::SEGMENT {
            read_segment(r, end, len, &mut state)?;
        }
        r.seek(SeekFrom::Start(end))?;
    }
    state.finish(len)
}

fn check_doctype(doc: &[u8]) -> MuxResult<()> {
    for e in Elements::new(doc) {
        let (i, p) = e?;
        if i == id::DOC_TYPE && p != b"webm" && p != b"matroska" {
            return unsupported("EBML file that is neither WebM nor Matroska");
        }
    }
    Ok(())
}

/// Loads `n` payload bytes (capped by [`MAX_BOX`] and the file size).
fn load<R: Read>(r: &mut R, n: u64, file_len: u64) -> MuxResult<Vec<u8>> {
    if n > MAX_BOX || n > file_len {
        return bad("element too large to parse");
    }
    let mut v = vec![0u8; n as usize];
    r.read_exact(&mut v)?;
    Ok(v)
}

struct State {
    scale_ns: u64,
    entries: Vec<Entry>,
}

/// Elements that end a cluster of unknown size.
fn is_top_level(i: u32) -> bool {
    matches!(
        i,
        id::CLUSTER
            | id::CUES
            | id::TAGS
            | id::SEEK_HEAD
            | id::INFO
            | id::TRACKS
            | id::CHAPTERS
            | id::ATTACHMENTS
            | id::SEGMENT
            | id::EBML
    )
}

fn read_segment<R: Read + Seek>(r: &mut R, end: u64, len: u64, st: &mut State) -> MuxResult<()> {
    loop {
        let at = r.stream_position()?;
        if at >= end {
            return Ok(());
        }
        let Some(h) = read_header(r)? else {
            return Ok(());
        };
        if h.size.is_none() && h.id != id::CLUSTER {
            return bad("unknown-size element that is not a cluster");
        }
        let body = at + h.len;
        if body > end {
            return bad("element starts past the end of its segment");
        }
        let elem_end = h
            .size
            .map(|s| body.saturating_add(s))
            .unwrap_or(end)
            .min(end);
        match h.id {
            id::INFO => {
                let b = load(r, elem_end - body, len)?;
                st.read_info(&b)?;
            }
            id::TRACKS => {
                let b = load(r, elem_end - body, len)?;
                st.read_tracks(&b)?;
            }
            id::CLUSTER => {
                let known = h.size.is_some();
                let stop = read_cluster(r, elem_end, known, len, st)?;
                r.seek(SeekFrom::Start(if known { elem_end } else { stop }))?;
                continue;
            }
            _ => {}
        }
        r.seek(SeekFrom::Start(elem_end))?;
    }
}

impl State {
    fn read_info(&mut self, b: &[u8]) -> MuxResult<()> {
        for e in Elements::new(b) {
            let (i, p) = e?;
            if i == id::TIMESTAMP_SCALE {
                let scale = uint(p);
                if scale == 0 || 1_000_000_000 % scale != 0 {
                    return unsupported("TimestampScale that does not divide a second");
                }
                self.scale_ns = scale;
            }
        }
        Ok(())
    }

    fn read_tracks(&mut self, b: &[u8]) -> MuxResult<()> {
        for e in Elements::new(b) {
            let (i, p) = e?;
            if i == id::TRACK_ENTRY {
                if let Some(entry) = self.read_entry(p)? {
                    self.entries.push(entry);
                }
            }
        }
        Ok(())
    }

    fn read_entry(&self, b: &[u8]) -> MuxResult<Option<Entry>> {
        let timescale = (1_000_000_000 / self.scale_ns) as u32;
        let (mut number, mut kind, mut codec_id) = (0u64, 0u64, String::new());
        let mut private = Vec::new();
        let (mut delay, mut preroll, mut dur) = (0u64, 0u64, 0u64);
        let mut meta = TrackMeta::new(TrackKind::Video, Codec::Other, timescale);
        for e in Elements::new(b) {
            let (i, p) = e?;
            match i {
                id::TRACK_NUMBER => number = uint(p),
                id::TRACK_TYPE => kind = uint(p),
                id::CODEC_ID => codec_id = String::from_utf8_lossy(p).into_owned(),
                id::CODEC_PRIVATE => private = p.to_vec(),
                id::CODEC_DELAY => delay = uint(p),
                id::SEEK_PRE_ROLL => preroll = uint(p),
                id::DEFAULT_DURATION => dur = uint(p),
                id::CONTENT_ENCODINGS => {
                    return unsupported("Matroska track with compression or encryption")
                }
                id::VIDEO => read_video(p, &mut meta)?,
                id::AUDIO => read_audio(p, &mut meta)?,
                _ => {}
            }
        }
        meta.kind = match kind {
            1 => TrackKind::Video,
            2 => TrackKind::Audio,
            _ => return Ok(None),
        };
        meta.codec = codec_of(&codec_id);
        meta.codec_id = codec_id;
        meta.config = private;
        meta.codec_delay_ns = delay;
        meta.seek_preroll_ns = preroll;
        Ok(Some(Entry {
            number,
            meta,
            default_duration_ns: dur,
            samples: Vec::new(),
        }))
    }

    /// Finishes the tracks: durations, and drops tracks without samples.
    fn finish(self, len: u64) -> MuxResult<Vec<Track>> {
        let mut out = Vec::new();
        for mut e in self.entries {
            if e.samples.is_empty() {
                continue;
            }
            if e.samples.iter().any(|s| {
                s.size > MAX_SAMPLE_SIZE
                    || s.offset
                        .checked_add(u64::from(s.size))
                        .is_none_or(|x| x > len)
            }) {
                return bad("a block lies outside the file");
            }
            let default_ticks = e.default_duration_ns / self.scale_ns;
            fill_durations(&mut e.samples, default_ticks);
            out.push(Track {
                meta: e.meta,
                samples: e.samples,
            });
        }
        Ok(out)
    }
}

fn read_video(b: &[u8], meta: &mut TrackMeta) -> MuxResult<()> {
    let mut extra = Vec::new();
    for e in Elements::new(b) {
        let (i, p) = e?;
        match i {
            id::PIXEL_WIDTH => meta.width = uint(p) as u32,
            id::PIXEL_HEIGHT => meta.height = uint(p) as u32,
            _ => extra.extend_from_slice(&encode_element(i, p)),
        }
    }
    meta.mkv_extra = extra;
    Ok(())
}

/// Re-encodes an element (id, minimal size vint, payload).
fn encode_element(i: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = super::mkv_write::id_bytes(i);
    v.extend_from_slice(&super::mkv_write::vint(payload.len() as u64));
    v.extend_from_slice(payload);
    v
}

fn read_audio(b: &[u8], meta: &mut TrackMeta) -> MuxResult<()> {
    for e in Elements::new(b) {
        let (i, p) = e?;
        match i {
            id::SAMPLING_FREQUENCY => meta.sample_rate = float(p).unwrap_or(0.0).max(0.0) as u32,
            id::CHANNELS => meta.channels = uint(p) as u16,
            _ => {}
        }
    }
    Ok(())
}

/// Maps a Matroska `CodecID` to a [`Codec`].
///
/// ```
/// use telluride::container::mkv_read::codec_of;
/// use telluride::container::Codec;
/// assert_eq!(codec_of("V_VP9"), Codec::Vp9);
/// assert_eq!(codec_of("A_OPUS"), Codec::Opus);
/// assert_eq!(codec_of("S_TEXT/UTF8"), Codec::Other);
/// ```
pub fn codec_of(codec_id: &str) -> Codec {
    match codec_id {
        "V_MPEG4/ISO/AVC" => Codec::H264,
        "V_MPEGH/ISO/HEVC" => Codec::H265,
        "V_AV1" => Codec::Av1,
        "V_VP9" => Codec::Vp9,
        "V_VP8" => Codec::Vp8,
        "A_OPUS" => Codec::Opus,
        "A_VORBIS" => Codec::Vorbis,
        "A_MPEG/L3" => Codec::Mp3,
        s if s.starts_with("A_AAC") => Codec::Aac,
        _ => Codec::Other,
    }
}

/// Scans one cluster; returns the offset where scanning stopped (the start of
/// the element that ended a cluster of unknown size).
fn read_cluster<R: Read + Seek>(
    r: &mut R,
    end: u64,
    known: bool,
    len: u64,
    st: &mut State,
) -> MuxResult<u64> {
    let mut timecode: Option<i64> = None;
    loop {
        let at = r.stream_position()?;
        if at >= end {
            return Ok(at);
        }
        let Some(h) = read_header(r)? else {
            return Ok(at);
        };
        if !known && is_top_level(h.id) {
            return Ok(at);
        }
        let Some(size) = h.size else {
            return bad("unknown-size element inside a cluster");
        };
        let body = at + h.len;
        let elem_end = body.checked_add(size).filter(|e| *e <= len);
        let Some(elem_end) = elem_end else {
            return bad("cluster child overruns the file");
        };
        match h.id {
            id::TIMECODE => {
                let b = load(r, size, len)?;
                let tc = i64::try_from(uint(&b)).ok().filter(|t| *t <= MAX_TIME);
                timecode = Some(
                    tc.ok_or_else(|| MuxError::Malformed("cluster timecode too large".into()))?,
                );
            }
            id::SIMPLE_BLOCK => {
                let tc = require_timecode(timecode)?;
                read_block(r, body, size, tc, None, st)?;
            }
            id::BLOCK_GROUP => {
                let tc = require_timecode(timecode)?;
                read_group(r, body, elem_end, tc, len, st)?;
            }
            _ => {}
        }
        r.seek(SeekFrom::Start(elem_end))?;
    }
}

fn require_timecode(t: Option<i64>) -> MuxResult<i64> {
    t.map_or_else(|| bad("block before the cluster timecode"), Ok)
}

fn read_group<R: Read + Seek>(
    r: &mut R,
    body: u64,
    end: u64,
    tc: i64,
    len: u64,
    st: &mut State,
) -> MuxResult<()> {
    let mut block: Option<(u64, u64)> = None;
    let (mut has_ref, mut duration) = (false, None);
    r.seek(SeekFrom::Start(body))?;
    loop {
        let at = r.stream_position()?;
        if at >= end {
            break;
        }
        let Some(h) = read_header(r)? else {
            break;
        };
        let Some(size) = h.size else {
            return bad("unknown-size element inside a block group");
        };
        let b = at + h.len;
        if b + size > end {
            return bad("block group child overruns its parent");
        }
        match h.id {
            id::BLOCK => block = Some((b, size)),
            id::REFERENCE_BLOCK => has_ref = true,
            id::BLOCK_DURATION => duration = Some(uint(&load(r, size, len)?)),
            _ => {}
        }
        r.seek(SeekFrom::Start(b + size))?;
    }
    if let Some((b, size)) = block {
        read_block(r, b, size, tc, Some((!has_ref, duration)), st)?;
    }
    Ok(())
}

/// Parses the header of a block at `body` (`size` bytes) and records a sample.
/// `group` carries `(sync, duration)` from a `BlockGroup`; `None` means a
/// `SimpleBlock`, whose flags say whether it is a key frame.
fn read_block<R: Read + Seek>(
    r: &mut R,
    body: u64,
    size: u64,
    tc: i64,
    group: Option<(bool, Option<u64>)>,
    st: &mut State,
) -> MuxResult<()> {
    r.seek(SeekFrom::Start(body))?;
    let want = size.min(12) as usize;
    let mut head = [0u8; 12];
    r.read_exact(&mut head[..want])?;
    let n = head[0].leading_zeros() as usize + 1;
    if n > 8 || want < n + 3 {
        return bad("block header cut short");
    }
    let mut number = u64::from(head[0]) & (0xFFu64 >> n);
    for b in &head[1..n] {
        number = (number << 8) | u64::from(*b);
    }
    let rel = i64::from(i16::from_be_bytes([head[n], head[n + 1]]));
    let flags = head[n + 2];
    if flags & 0x06 != 0 {
        return unsupported("laced Matroska blocks");
    }
    let consumed = (n + 3) as u64;
    let payload = size - consumed;
    let Some(entry) = st.entries.iter_mut().find(|e| e.number == number) else {
        return Ok(());
    };
    if entry.samples.len() >= MAX_SAMPLES {
        return bad("too many blocks");
    }
    let pts = tc + rel;
    let (sync, duration) = match group {
        Some((s, d)) => (s, d),
        None => (flags & 0x80 != 0, None),
    };
    entry.samples.push(Sample {
        offset: body + consumed,
        size: u32::try_from(payload).map_err(|_| MuxError::Malformed("block too large".into()))?,
        dts: pts,
        cto: 0,
        dur: duration.map_or(0, |d| u32::try_from(d).unwrap_or(u32::MAX)),
        sync,
    });
    Ok(())
}

/// Fills missing durations: the default duration if the track has one, else
/// the gap to the next presentation time (the last sample repeats the gap
/// before it).
fn fill_durations(samples: &mut [Sample], default_ticks: u64) {
    if default_ticks > 0 {
        let d = u32::try_from(default_ticks).unwrap_or(u32::MAX);
        for s in samples.iter_mut().filter(|s| s.dur == 0) {
            s.dur = d;
        }
        return;
    }
    let mut order: Vec<usize> = (0..samples.len()).collect();
    order.sort_by_key(|&i| samples[i].dts);
    let mut last_gap = 0u32;
    for w in order.windows(2) {
        let gap = u32::try_from((samples[w[1]].dts - samples[w[0]].dts).max(0)).unwrap_or(u32::MAX);
        if samples[w[0]].dur == 0 {
            samples[w[0]].dur = gap;
        }
        last_gap = gap;
    }
    if let Some(&last) = order.last() {
        if samples[last].dur == 0 {
            samples[last].dur = last_gap;
        }
    }
}
