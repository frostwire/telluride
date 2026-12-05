//! Pure-Rust media containers: reading MP4 and Matroska/WebM, writing both,
//! demuxing MPEG-TS, and the two operations Telluride needs from them
//! without any external tool: [`merge()`] (one video file plus one audio file into one
//! file) and [`remux_ts`] (an HLS download, MPEG-TS, into MP4).
//!
//! Both operations only move compressed samples from one container to
//! another; nothing is decoded or re-encoded, which is why a few hundred
//! lines of box and element handling replace a media framework. Telluride needs no
//! ffmpeg at all: audio-only downloads save the stream as it is (an mp3 is copied through) or copy
//! the audio track out with [`extract_audio`].
//!
//! # Model
//!
//! Every reader turns a file into [`Track`]s: a [`TrackMeta`] (codec,
//! codec configuration, picture or audio parameters, timescale) plus a table
//! of [`Sample`]s that point at the bytes in the source (offset and size, a
//! decode time, a composition offset, a duration and a sync flag). Samples are
//! read from the source only when a writer asks for them, so the memory use
//! is the size of the tables, not of the media.
//!
//! ```text
//!   .mp4 / .m4a (fragmented or not) --mp4_read-----+
//!   .webm / .mkv ---------------------mkv_read-----+--> Vec<Track> --merge--> Mp4Writer | MkvWriter
//!   .ts (HLS segments) ---------------ts (stream)--+---------------remux_ts-> Mp4Writer
//! ```
//!
//! # What is supported
//!
//! | Operation | Inputs | Output |
//! |---|---|---|
//! | [`merge()`] | MP4/M4A/MOV (progressive or fragmented, any codec) | MP4 |
//! | [`merge()`] | MP4 with H.264, H.265, AV1, VP9 plus AAC, Opus, MP3, or WebM/Matroska | WebM or Matroska |
//! | [`remux_ts`] | MPEG-TS with H.264 and/or ADTS AAC | MP4 |
//! | [`extract_audio`] | MP4-family or WebM/Matroska file with an audio track | audio-only MP4 (`.m4a`), WebM (Opus/Vorbis) or Matroska (`.mka`) |
//!
//! Everything else is refused with [`MuxError::Unsupported`], and the
//! downloader keeps the best single file or the downloaded stream (with a warning): Matroska/WebM sources into an
//! MP4 container (a decode order is needed that Matroska does not store, and no
//! video website hands those pairs out), laced Matroska blocks, encrypted
//! Matroska, MPEG-TS with HEVC, MPEG-2, AC-3, MP3 or LATM AAC, and sample
//! entries a Matroska output has no mapping for.
//!
//! # Safety against hostile input
//!
//! The inputs are downloads: every length is checked against the data that
//! is really there before anything is allocated, tables are capped
//! ([`MAX_SAMPLES`], [`MAX_BOX`], [`MAX_SAMPLE_SIZE`]), nothing recurses
//! without a depth limit and no function panics on any byte string (the
//! `mp4_read`, `mkv_read` and `ts_demux` fuzz targets run the readers on
//! arbitrary bytes).

pub mod avc;
pub mod join;
pub mod mkv_read;
pub mod mkv_write;
pub mod mp4_read;
pub mod mp4_write;
pub mod ts;

pub use join::{extract_audio, extract_audio_file, merge, merge_files, remux_ts_file, Target};
pub use ts::remux as remux_ts;

use crate::error::Error;
use std::io::{Read, Seek, SeekFrom};

/// Most samples one track may have (about 40 hours of 30 fps video); a table
/// that claims more is hostile or corrupt.
pub const MAX_SAMPLES: usize = 4_000_000;
/// Largest box or element that is loaded into memory whole (`moov`, `moof`,
/// Matroska `Tracks`).
pub const MAX_BOX: u64 = 64 * 1024 * 1024;
/// Largest media time accepted, in ticks (2^50: 35 years at 1 GHz); anything
/// larger is corrupt, and the bound keeps every time computation far from
/// overflowing.
pub const MAX_TIME: i64 = 1 << 50;
/// Largest single sample accepted (a very large intra frame is a few MB).
pub const MAX_SAMPLE_SIZE: u32 = 64 * 1024 * 1024;

/// Why a container operation failed.
///
/// Distinguishing [`Unsupported`](MuxError::Unsupported) (the data may be
/// fine, this crate cannot handle it) from [`Malformed`](MuxError::Malformed)
/// lets the downloader word its message.
///
/// ```
/// use telluride::container::MuxError;
/// let e = MuxError::Unsupported("HEVC in MPEG-TS".into());
/// assert_eq!(e.to_string(), "unsupported: HEVC in MPEG-TS");
/// let as_error: telluride::Error = e.into();
/// assert!(as_error.to_string().starts_with("Postprocessing:"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MuxError {
    /// The bytes are not valid for the container they claim to be.
    Malformed(String),
    /// Valid input that this crate cannot convert without re-encoding.
    Unsupported(String),
    /// Reading or writing a file failed.
    Io(String),
}

impl std::fmt::Display for MuxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MuxError::Malformed(m) => write!(f, "malformed media: {m}"),
            MuxError::Unsupported(m) => write!(f, "unsupported: {m}"),
            MuxError::Io(m) => write!(f, "I/O error: {m}"),
        }
    }
}

impl std::error::Error for MuxError {}

impl From<std::io::Error> for MuxError {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            MuxError::Malformed("unexpected end of file".to_string())
        } else {
            MuxError::Io(e.kind().to_string())
        }
    }
}

impl From<MuxError> for Error {
    fn from(e: MuxError) -> Self {
        Error::Postprocessing(e.to_string())
    }
}

/// `Result` of a container operation.
pub type MuxResult<T> = std::result::Result<T, MuxError>;

/// Shorthand for a [`MuxError::Malformed`] result.
pub(crate) fn bad<T>(msg: impl Into<String>) -> MuxResult<T> {
    Err(MuxError::Malformed(msg.into()))
}

/// Shorthand for a [`MuxError::Unsupported`] result.
pub(crate) fn unsupported<T>(msg: impl Into<String>) -> MuxResult<T> {
    Err(MuxError::Unsupported(msg.into()))
}

/// Whether a track carries pictures or sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    /// A video track.
    Video,
    /// An audio track.
    Audio,
}

/// The codecs this crate can name; anything else is [`Codec::Other`] and can
/// only be copied between containers of the same family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// H.264 / AVC; the configuration is an `avcC` record.
    H264,
    /// H.265 / HEVC; the configuration is an `hvcC` record.
    H265,
    /// AV1; the configuration is an `av1C` record.
    Av1,
    /// VP9; the configuration may be empty.
    Vp9,
    /// VP8.
    Vp8,
    /// AAC; the configuration is the `AudioSpecificConfig`.
    Aac,
    /// Opus; the configuration is an `OpusHead` packet.
    Opus,
    /// Vorbis; the configuration is Matroska's laced header packets.
    Vorbis,
    /// MPEG audio layer III.
    Mp3,
    /// Not mapped; see [`TrackMeta::codec_id`] and [`TrackMeta::mp4_entry`].
    Other,
}

/// Everything about a track except its samples.
///
/// The `config` field is the codec configuration in its canonical form (the
/// one Matroska calls `CodecPrivate`, which is also the payload of the MP4
/// `avcC`, `hvcC`, `av1C` boxes, the `AudioSpecificConfig` of AAC and the
/// `OpusHead` packet of Opus), so converting between MP4 and Matroska is a
/// matter of changing the wrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackMeta {
    /// Video or audio.
    pub kind: TrackKind,
    /// The codec.
    pub codec: Codec,
    /// Matroska `CodecID` of a track that came from Matroska ([`Codec::Other`]
    /// keeps it so Matroska-to-Matroska copies stay exact); empty for MP4.
    pub codec_id: String,
    /// Canonical codec configuration, see the type documentation.
    pub config: Vec<u8>,
    /// Picture width in pixels (video), 0 when unknown.
    pub width: u32,
    /// Picture height in pixels (video), 0 when unknown.
    pub height: u32,
    /// Channel count (audio).
    pub channels: u16,
    /// Sampling rate in Hz (audio).
    pub sample_rate: u32,
    /// Ticks per second of the sample times.
    pub timescale: u32,
    /// The complete MP4 sample entry (`avc1`, `mp4a`, ...) of a track read from
    /// MP4, so an MP4 output can copy it verbatim, whatever the codec.
    pub mp4_entry: Option<Vec<u8>>,
    /// Raw Matroska child elements of `Video` that must survive a copy (colour
    /// and projection metadata).
    pub mkv_extra: Vec<u8>,
    /// Matroska `CodecDelay` in nanoseconds (Opus pre-skip).
    pub codec_delay_ns: u64,
    /// Matroska `SeekPreRoll` in nanoseconds.
    pub seek_preroll_ns: u64,
    /// `media_time` of the source's edit list, in ticks: samples before it are
    /// not presented (AAC priming, B-frame delay).
    pub media_time: i64,
    /// Presentation delay of the source (an empty edit), in ticks.
    pub delay: i64,
}

impl TrackMeta {
    /// A track of `kind` and `codec` with every other field empty; readers fill
    /// in what they know.
    ///
    /// ```
    /// use telluride::container::{Codec, TrackKind, TrackMeta};
    /// let m = TrackMeta::new(TrackKind::Audio, Codec::Aac, 44100);
    /// assert_eq!(m.timescale, 44100);
    /// assert!(m.config.is_empty());
    /// ```
    pub fn new(kind: TrackKind, codec: Codec, timescale: u32) -> Self {
        TrackMeta {
            kind,
            codec,
            codec_id: String::new(),
            config: Vec::new(),
            width: 0,
            height: 0,
            channels: 0,
            sample_rate: 0,
            timescale,
            mp4_entry: None,
            mkv_extra: Vec::new(),
            codec_delay_ns: 0,
            seek_preroll_ns: 0,
            media_time: 0,
            delay: 0,
        }
    }
}

/// One coded frame (video) or packet (audio) and where its bytes are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// Absolute offset of the first byte in the source file.
    pub offset: u64,
    /// Size in bytes.
    pub size: u32,
    /// Decode time in ticks of the track's timescale.
    pub dts: i64,
    /// Composition offset: presentation time minus decode time (B-frames).
    pub cto: i32,
    /// Duration in ticks.
    pub dur: u32,
    /// True when decoding can start here (a key frame; every audio packet).
    pub sync: bool,
}

/// A track and its sample table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    /// Codec and parameters.
    pub meta: TrackMeta,
    /// The samples in decode order.
    pub samples: Vec<Sample>,
}

/// Which family of container a file belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// ISO base media file format: `.mp4`, `.m4a`, `.m4v`, `.mov`, CMAF.
    Mp4,
    /// Matroska and WebM.
    Matroska,
}

/// Looks at the first bytes to tell MP4 from Matroska; `None` for anything
/// else.
///
/// ```
/// use telluride::container::{sniff, Family};
/// assert_eq!(sniff(&[0x1A, 0x45, 0xDF, 0xA3, 0x9F]), Some(Family::Matroska));
/// assert_eq!(sniff(b"\0\0\0\x18ftypisom"), Some(Family::Mp4));
/// assert_eq!(sniff(b"<html>"), None);
/// ```
pub fn sniff(head: &[u8]) -> Option<Family> {
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(Family::Matroska);
    }
    let kind = head.get(4..8)?;
    let known: [&[u8]; 9] = [
        b"ftyp", b"styp", b"moov", b"mdat", b"free", b"skip", b"wide", b"moof", b"sidx",
    ];
    known.contains(&kind).then_some(Family::Mp4)
}

/// Reads the tracks of an MP4 or Matroska stream, picking the reader by
/// [`sniff`].
///
/// # Errors
/// [`MuxError::Malformed`] when the bytes are neither or are corrupt,
/// [`MuxError::Unsupported`] for features outside the supported subset.
///
/// ```
/// use std::io::Cursor;
/// use telluride::container::demux;
/// assert!(demux(&mut Cursor::new(b"not media at all".to_vec())).is_err());
/// ```
pub fn demux<R: Read + Seek>(r: &mut R) -> MuxResult<(Family, Vec<Track>)> {
    let mut head = [0u8; 12];
    r.seek(SeekFrom::Start(0))?;
    let n = read_up_to(r, &mut head)?;
    r.seek(SeekFrom::Start(0))?;
    match sniff(&head[..n]) {
        Some(Family::Mp4) => Ok((Family::Mp4, mp4_read::read_tracks(r)?)),
        Some(Family::Matroska) => Ok((Family::Matroska, mkv_read::read_tracks(r)?)),
        None => bad("neither an MP4 nor a Matroska/WebM file"),
    }
}

/// Reads until `buf` is full or the stream ends; returns the byte count.
pub(crate) fn read_up_to<R: Read>(r: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// The presentation time, in seconds, at which the output's timeline starts:
/// the earliest first presented sample over the tracks, never below zero.
///
/// `firsts` holds, per track, the earliest presentation time in ticks and the
/// timescale. A track whose first sample is a priming packet before zero
/// does not push the origin below zero; MPEG-TS streams that start at
/// ten seconds are shifted to start at zero.
///
/// ```
/// use telluride::container::origin_seconds;
/// assert_eq!(origin_seconds(&[(-1024, 44100), (0, 90000)]), 0.0);
/// assert_eq!(origin_seconds(&[(900_000, 90000), (905_000, 44100)]), 10.0);
/// assert_eq!(origin_seconds(&[]), 0.0);
/// ```
pub fn origin_seconds(firsts: &[(i64, u32)]) -> f64 {
    firsts
        .iter()
        .filter(|(_, ts)| *ts > 0)
        .map(|&(t, ts)| (t as f64 / f64::from(ts)).max(0.0))
        .fold(None, |acc: Option<f64>, s| {
            Some(acc.map_or(s, |a| a.min(s)))
        })
        .unwrap_or(0.0)
}

/// Rounds `ticks` of timescale `from` to timescale `to`.
///
/// ```
/// use telluride::container::rescale;
/// assert_eq!(rescale(90_000, 90_000, 1000), 1000);
/// assert_eq!(rescale(1, 3, 1000), 333);
/// assert_eq!(rescale(5, 0, 1000), 0);
/// ```
pub fn rescale(ticks: i64, from: u32, to: u32) -> i64 {
    if from == 0 {
        return 0;
    }
    let num = i128::from(ticks) * i128::from(to);
    let den = i128::from(from);
    let half = den / 2;
    let r = if num >= 0 {
        (num + half) / den
    } else {
        (num - half) / den
    };
    i64::try_from(r).unwrap_or(if r < 0 { i64::MIN } else { i64::MAX })
}

/// Bounds-checked big-endian reader over a byte slice, the workhorse of every
/// box parser. Running off the end is a [`MuxError::Malformed`], never a
/// panic.
///
/// ```
/// use telluride::container::Rd;
/// let mut r = Rd::new(&[0, 1, 2, 3, 4]);
/// assert_eq!(r.u16().unwrap(), 1);
/// assert_eq!(r.u8().unwrap(), 2);
/// assert_eq!(r.rest(), &[3, 4]);
/// assert!(r.u32().is_err());
/// ```
pub struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    /// A reader at the start of `b`.
    pub fn new(b: &'a [u8]) -> Self {
        Rd { b, p: 0 }
    }
    /// Bytes not yet read.
    pub fn rest(&self) -> &'a [u8] {
        &self.b[self.p..]
    }
    /// Number of bytes not yet read.
    pub fn left(&self) -> usize {
        self.b.len() - self.p
    }
    /// The next `n` bytes.
    ///
    /// # Errors
    /// [`MuxError::Malformed`] when fewer than `n` remain.
    pub fn take(&mut self, n: usize) -> MuxResult<&'a [u8]> {
        if n > self.left() {
            return bad("truncated structure");
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    /// Skips `n` bytes.
    ///
    /// # Errors
    /// [`MuxError::Malformed`] when fewer than `n` remain.
    pub fn skip(&mut self, n: usize) -> MuxResult<()> {
        self.take(n).map(|_| ())
    }
    /// One byte.
    ///
    /// # Errors
    /// [`MuxError::Malformed`] at the end.
    pub fn u8(&mut self) -> MuxResult<u8> {
        Ok(self.take(1)?[0])
    }
    /// A big-endian `u16`.
    ///
    /// # Errors
    /// [`MuxError::Malformed`] when fewer than 2 bytes remain.
    pub fn u16(&mut self) -> MuxResult<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    /// A big-endian `u32`.
    ///
    /// # Errors
    /// [`MuxError::Malformed`] when fewer than 4 bytes remain.
    pub fn u32(&mut self) -> MuxResult<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// A big-endian `i32`.
    ///
    /// # Errors
    /// [`MuxError::Malformed`] when fewer than 4 bytes remain.
    pub fn i32(&mut self) -> MuxResult<i32> {
        Ok(self.u32()? as i32)
    }
    /// A big-endian `u64`.
    ///
    /// # Errors
    /// [`MuxError::Malformed`] when fewer than 8 bytes remain.
    pub fn u64(&mut self) -> MuxResult<u64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_be_bytes(a))
    }
}
