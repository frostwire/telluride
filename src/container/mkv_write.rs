//! Writing WebM and Matroska: EBML header, a `SeekHead`, `Info`, `Tracks`,
//! clusters of `SimpleBlock`s and a `Cues` index.
//!
//! Like [`Mp4Writer`](super::mp4_write::Mp4Writer) the writer streams: it
//! buffers one cluster (at most a few seconds of media, 8 MiB at the
//! outside), writes it with its exact size, and patches the segment size,
//! the duration and the seek positions at the end. Every number that is
//! patched has a fixed width, so patching never moves anything.
//!
//! Tracks that came from MP4 are mapped to Matroska codec ids and
//! `CodecPrivate` (the `avcC`, `hvcC`, `av1C` record, the AAC
//! `AudioSpecificConfig`, the `OpusHead` packet are the same bytes in both
//! containers); tracks that came from Matroska keep their codec id, private
//! data and colour metadata verbatim.
//!
//! # Example
//!
//! ```
//! use std::io::Cursor;
//! use telluride::container::mkv_write::MkvWriter;
//! use telluride::container::mkv_read::read_tracks;
//! use telluride::container::{Codec, TrackKind, TrackMeta};
//!
//! let mut meta = TrackMeta::new(TrackKind::Audio, Codec::Opus, 1000);
//! meta.config = b"OpusHead\x01\x02\x38\x01\x80\xbb\0\0\0\0\0".to_vec();
//! meta.channels = 2;
//! meta.sample_rate = 48000;
//! let mut w = MkvWriter::new(Cursor::new(Vec::new()), true, &[meta]).unwrap();
//! for i in 0..3 {
//!     w.write_block(0, i * 20, 20, true, &[9, 9, 9]).unwrap();
//! }
//! let mut bytes = w.finish().unwrap();
//! let tracks = read_tracks(&mut bytes).unwrap();
//! assert_eq!(tracks[0].samples.len(), 3);
//! assert_eq!(tracks[0].meta.codec, Codec::Opus);
//! ```

use super::mkv_read::id;
use super::{unsupported, Codec, MuxError, MuxResult, TrackKind, TrackMeta};
use std::io::{Seek, SeekFrom, Write};

/// The bytes of an element id (without its size).
///
/// ```
/// use telluride::container::mkv_write::id_bytes;
/// assert_eq!(id_bytes(0xA3), vec![0xA3]);
/// assert_eq!(id_bytes(0x1A45DFA3), vec![0x1A, 0x45, 0xDF, 0xA3]);
/// ```
pub fn id_bytes(id: u32) -> Vec<u8> {
    let b = id.to_be_bytes();
    let skip = b.iter().take_while(|x| **x == 0).count().min(3);
    b[skip..].to_vec()
}

/// The shortest EBML size encoding of `n`.
///
/// ```
/// use telluride::container::mkv_write::vint;
/// assert_eq!(vint(5), vec![0x85]);
/// assert_eq!(vint(300), vec![0x41, 0x2C]);
/// ```
pub fn vint(n: u64) -> Vec<u8> {
    for len in 1..=8u32 {
        // the all-ones value of each length is reserved for "unknown"
        if n < (1u64 << (7 * len)) - 1 {
            let v = n | (1u64 << (7 * len));
            return v.to_be_bytes()[8 - len as usize..].to_vec();
        }
    }
    let mut v = vec![0x01];
    v.extend_from_slice(&n.to_be_bytes()[1..]);
    v
}

/// An element: id, size, payload.
fn el(i: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = id_bytes(i);
    v.extend_from_slice(&vint(payload.len() as u64));
    v.extend_from_slice(payload);
    v
}

/// An unsigned integer element in its shortest form.
fn el_uint(i: u32, n: u64) -> Vec<u8> {
    let b = n.to_be_bytes();
    let skip = b.iter().take_while(|x| **x == 0).count().min(7);
    el(i, &b[skip..])
}

/// An unsigned integer element of exactly `width` bytes (patchable).
fn el_fixed(i: u32, n: u64, width: usize) -> Vec<u8> {
    el(i, &n.to_be_bytes()[8 - width..])
}

/// The Matroska `CodecID` for a track.
///
/// # Errors
/// [`MuxError::Unsupported`] for a codec with no mapping.
///
/// ```
/// use telluride::container::mkv_write::codec_id;
/// use telluride::container::{Codec, TrackKind, TrackMeta};
/// let m = TrackMeta::new(TrackKind::Video, Codec::H264, 90000);
/// assert_eq!(codec_id(&m).unwrap(), "V_MPEG4/ISO/AVC");
/// let other = TrackMeta::new(TrackKind::Audio, Codec::Other, 44100);
/// assert!(codec_id(&other).is_err());
/// ```
pub fn codec_id(m: &TrackMeta) -> MuxResult<String> {
    if !m.codec_id.is_empty() {
        return Ok(m.codec_id.clone());
    }
    let id = match m.codec {
        Codec::H264 => "V_MPEG4/ISO/AVC",
        Codec::H265 => "V_MPEGH/ISO/HEVC",
        Codec::Av1 => "V_AV1",
        Codec::Vp9 => "V_VP9",
        Codec::Vp8 => "V_VP8",
        Codec::Aac => "A_AAC",
        Codec::Opus => "A_OPUS",
        Codec::Mp3 => "A_MPEG/L3",
        Codec::Vorbis | Codec::Other => {
            return unsupported("a codec that cannot be mapped to a Matroska codec id")
        }
    };
    Ok(id.to_string())
}

/// True for the codecs the WebM profile allows.
fn webm_codec(m: &TrackMeta) -> bool {
    matches!(
        m.codec,
        Codec::Vp8 | Codec::Vp9 | Codec::Av1 | Codec::Opus | Codec::Vorbis
    )
}

fn track_entry(number: u64, m: &TrackMeta) -> MuxResult<Vec<u8>> {
    let mut e = el_uint(id::TRACK_NUMBER, number);
    e.extend_from_slice(&el_uint(0x73C5, 0x1000 + number));
    e.extend_from_slice(&el_uint(
        id::TRACK_TYPE,
        if m.kind == TrackKind::Video { 1 } else { 2 },
    ));
    e.extend_from_slice(&el_uint(0x9C, 0));
    e.extend_from_slice(&el(id::CODEC_ID, codec_id(m)?.as_bytes()));
    if !m.config.is_empty() {
        e.extend_from_slice(&el(id::CODEC_PRIVATE, &m.config));
    }
    if m.codec == Codec::Opus || m.codec_delay_ns > 0 {
        e.extend_from_slice(&el_uint(id::CODEC_DELAY, m.codec_delay_ns));
        e.extend_from_slice(&el_uint(
            id::SEEK_PRE_ROLL,
            m.seek_preroll_ns.max(80_000_000),
        ));
    }
    match m.kind {
        TrackKind::Video => {
            let mut v = el_uint(id::PIXEL_WIDTH, u64::from(m.width));
            v.extend_from_slice(&el_uint(id::PIXEL_HEIGHT, u64::from(m.height)));
            v.extend_from_slice(&m.mkv_extra);
            e.extend_from_slice(&el(id::VIDEO, &v));
        }
        TrackKind::Audio => {
            let mut a = el(
                id::SAMPLING_FREQUENCY,
                &f64::from(m.sample_rate).to_be_bytes(),
            );
            a.extend_from_slice(&el_uint(id::CHANNELS, u64::from(m.channels.max(1))));
            e.extend_from_slice(&el(id::AUDIO, &a));
        }
    }
    Ok(el(id::TRACK_ENTRY, &e))
}

/// One cue: block time, cluster position (relative to the segment), track.
#[derive(Debug, Clone, Copy)]
struct Cue {
    time: u64,
    cluster: u64,
    track: u64,
}

/// Streams blocks into a WebM or Matroska file; see the module documentation.
pub struct MkvWriter<W: Write + Seek> {
    w: W,
    pos: u64,
    seg_size_at: u64,
    seg_data: u64,
    seek_at: [u64; 3],
    info_at: u64,
    tracks_at: u64,
    dur_at: u64,
    kinds: Vec<TrackKind>,
    has_video: bool,
    cl: Vec<u8>,
    cl_tc: i64,
    cl_pending_cue: bool,
    cues: Vec<Cue>,
    max_end: u64,
}

/// Start a new cluster at the next key frame once this long (milliseconds).
const CLUSTER_MS: i64 = 5_000;
/// Never let a cluster span more than this (block offsets are 16 bits).
const CLUSTER_MAX_MS: i64 = 30_000;
/// Start a new cluster at the next key frame past this many buffered bytes.
const CLUSTER_BYTES: usize = 8 * 1024 * 1024;

impl<W: Write + Seek> MkvWriter<W> {
    /// Writes the header, `SeekHead`, `Info` and `Tracks`. Track `i` of
    /// `tracks` gets Matroska track number `i + 1`. With `webm` true the
    /// document type is `webm` provided every codec is one WebM allows,
    /// else `matroska`.
    ///
    /// # Errors
    /// [`MuxError::Unsupported`] for a codec without a Matroska mapping,
    /// [`MuxError::Io`] when `w` fails.
    pub fn new(mut w: W, webm: bool, tracks: &[TrackMeta]) -> MuxResult<Self> {
        let doc = if webm && tracks.iter().all(webm_codec) {
            "webm"
        } else {
            "matroska"
        };
        let mut head = el_uint(0x4286, 1);
        head.extend_from_slice(&el_uint(0x42F7, 1));
        head.extend_from_slice(&el_uint(0x42F2, 4));
        head.extend_from_slice(&el_uint(0x42F3, 8));
        head.extend_from_slice(&el(id::DOC_TYPE, doc.as_bytes()));
        head.extend_from_slice(&el_uint(0x4287, 4));
        head.extend_from_slice(&el_uint(0x4285, 2));
        let mut out = el(id::EBML, &head);
        out.extend_from_slice(&id_bytes(id::SEGMENT));
        let seg_size_at = out.len() as u64;
        out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        let seg_data = out.len() as u64;
        // SeekHead: three fixed-size entries whose positions are patched in finish().
        let targets = [id::INFO, id::TRACKS, id::CUES];
        let mut seek_at = [0u64; 3];
        let mut seek_head = Vec::new();
        for (n, target) in targets.iter().enumerate() {
            let sid = el(0x53AB, &id_bytes(*target));
            let spos = el_fixed(0x53AC, 0, 8);
            // Seek element = id(2) + size(1) + SeekID + SeekPosition(id 2 + size 1 + 8)
            let value_at = seek_head.len() + 3 + sid.len() + 3;
            let payload_at = id_bytes(id::SEEK_HEAD).len() + 1;
            seek_at[n] = seg_data + (payload_at + value_at) as u64;
            seek_head.extend_from_slice(&el(0x4DBB, &[sid, spos].concat()));
        }
        out.extend_from_slice(&el(id::SEEK_HEAD, &seek_head));
        let info_at = out.len() as u64;
        let mut info = el_uint(id::TIMESTAMP_SCALE, 1_000_000);
        info.extend_from_slice(&el(0x4D80, b"telluride"));
        info.extend_from_slice(&el(0x5741, b"telluride"));
        let before_duration = info.len();
        info.extend_from_slice(&el(0x4489, &0f64.to_be_bytes()));
        let info_header = id_bytes(id::INFO).len() + vint(info.len() as u64).len();
        // Duration element = id(2) + size(1) + 8 payload bytes
        let dur_at = info_at + (info_header + before_duration + 3) as u64;
        out.extend_from_slice(&el(id::INFO, &info));
        let tracks_at = out.len() as u64;
        let mut entries = Vec::new();
        for (i, m) in tracks.iter().enumerate() {
            entries.extend_from_slice(&track_entry(i as u64 + 1, m)?);
        }
        out.extend_from_slice(&el(id::TRACKS, &entries));
        w.write_all(&out)?;
        Ok(MkvWriter {
            w,
            pos: out.len() as u64,
            seg_size_at,
            seg_data,
            seek_at,
            info_at: info_at - seg_data,
            tracks_at: tracks_at - seg_data,
            dur_at,
            kinds: tracks.iter().map(|t| t.kind).collect(),
            has_video: tracks.iter().any(|t| t.kind == TrackKind::Video),
            cl: Vec::new(),
            cl_tc: 0,
            cl_pending_cue: false,
            cues: Vec::new(),
            max_end: 0,
        })
    }

    /// Appends a block of `track` (an index into the tracks given to
    /// [`new`](Self::new)) at presentation time `ts_ms` (not negative) lasting
    /// `dur_ms`; `sync` marks key frames.
    ///
    /// # Errors
    /// [`MuxError::Io`] when the output fails, [`MuxError::Malformed`] for an
    /// unknown track or a negative time.
    pub fn write_block(
        &mut self,
        track: usize,
        ts_ms: i64,
        dur_ms: u64,
        sync: bool,
        data: &[u8],
    ) -> MuxResult<()> {
        let Some(&kind) = self.kinds.get(track) else {
            return Err(MuxError::Malformed("unknown track".into()));
        };
        if ts_ms < 0 {
            return Err(MuxError::Malformed("negative block time".into()));
        }
        let is_key_point = sync && (kind == TrackKind::Video || !self.has_video);
        if !self.cl.is_empty() {
            let age = ts_ms - self.cl_tc;
            let split = !(-CLUSTER_MAX_MS..CLUSTER_MAX_MS).contains(&age)
                || (is_key_point && (age >= CLUSTER_MS || self.cl.len() >= CLUSTER_BYTES));
            if split {
                self.flush_cluster()?;
            }
        }
        if self.cl.is_empty() {
            self.cl_tc = ts_ms;
            self.cl_pending_cue = true;
        }
        if self.cl_pending_cue && is_key_point {
            self.cl_pending_cue = false;
            self.cues.push(Cue {
                time: ts_ms as u64,
                cluster: 0,
                track: track as u64 + 1,
            });
        }
        let rel = i16::try_from(ts_ms - self.cl_tc)
            .map_err(|_| MuxError::Malformed("block time out of cluster range".into()))?;
        let mut block = vint(track as u64 + 1);
        block.extend_from_slice(&rel.to_be_bytes());
        block.push(if sync { 0x80 } else { 0 });
        block.extend_from_slice(data);
        self.cl.extend_from_slice(&el(id::SIMPLE_BLOCK, &block));
        self.max_end = self.max_end.max(ts_ms as u64 + dur_ms);
        Ok(())
    }

    fn flush_cluster(&mut self) -> MuxResult<()> {
        if self.cl.is_empty() {
            return Ok(());
        }
        let mut body = el_uint(id::TIMECODE, self.cl_tc.max(0) as u64);
        body.extend_from_slice(&self.cl);
        let cluster = el(id::CLUSTER, &body);
        let rel_pos = self.pos - self.seg_data;
        for c in self.cues.iter_mut().filter(|c| c.cluster == 0) {
            c.cluster = rel_pos;
        }
        self.w.write_all(&cluster)?;
        self.pos += cluster.len() as u64;
        self.cl.clear();
        Ok(())
    }

    /// Writes the cues, patches the segment size, duration and seek
    /// positions, and returns the output.
    ///
    /// # Errors
    /// [`MuxError::Io`] when the output fails.
    pub fn finish(mut self) -> MuxResult<W> {
        self.flush_cluster()?;
        let cues_at = self.pos - self.seg_data;
        let mut cues = Vec::new();
        for c in &self.cues {
            let mut pos = el_uint(0xF7, c.track);
            pos.extend_from_slice(&el_uint(0xF1, c.cluster));
            let mut point = el_uint(0xB3, c.time);
            point.extend_from_slice(&el(0xB7, &pos));
            cues.extend_from_slice(&el(0xBB, &point));
        }
        let cues_el = el(id::CUES, &cues);
        self.w.write_all(&cues_el)?;
        self.pos += cues_el.len() as u64;
        let seg_len = self.pos - self.seg_data;
        let mut size = vec![0x01];
        size.extend_from_slice(&seg_len.to_be_bytes()[1..]);
        self.patch(self.seg_size_at, &size)?;
        self.patch(self.dur_at, &(self.max_end as f64).to_be_bytes())?;
        for (at, v) in self
            .seek_at
            .into_iter()
            .zip([self.info_at, self.tracks_at, cues_at])
        {
            self.patch(at, &v.to_be_bytes())?;
        }
        self.w.seek(SeekFrom::Start(self.pos))?;
        self.w.flush()?;
        Ok(self.w)
    }

    fn patch(&mut self, at: u64, bytes: &[u8]) -> MuxResult<()> {
        self.w.seek(SeekFrom::Start(at))?;
        self.w.write_all(bytes)?;
        Ok(())
    }
}
