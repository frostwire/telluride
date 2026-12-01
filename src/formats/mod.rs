//! Manifest and format layer: codec strings, HLS (m3u8) and DASH (MPD)
//! manifests, and yt-dlp's default format ordering.
//!
//! Everything here is a pure function of text (no network): callers fetch
//! the manifest through [`crate::http::Fetcher`] and hand the body in. The
//! parsers port yt-dlp's `_parse_m3u8_formats`, `_parse_mpd_formats`,
//! `parse_codecs` and `FormatSorter` so that format ids, bitrates and the
//! "best" pick agree with the Python Telluride.
//!
//! [`crate::model::Format`] carries only what FrostWire reads. yt-dlp keeps a
//! few more per-format hints that matter for sorting and downloading (audio
//! sample rate, language, DRM, ...); those travel in [`FormatExtra`] next to
//! the `Format` inside a [`ManifestFormat`].
//!
//! # Data flow
//!
//! ```text
//!   manifest text ─┬─ m3u8::parse_master ─┐
//!                  └─ mpd::parse_mpd ─────┼─▶ Vec<ManifestFormat> / MpdFormat
//!   "CODECS=..." ──── codecs::parse_codecs ┘            │
//!                                                       ▼
//!                                  sort::sort_by_preference  (worst .. best)
//!                                                       │
//!                                                       ▼
//!                                   crate::download::select (pick by -f)
//! ```
//!
//! # Modules
//!
//! - [`codecs`]: RFC 6381 codec strings to `vcodec`/`acodec`.
//! - [`m3u8`]: HLS master and media playlists (RFC 8216).
//! - [`mpd`]: MPEG-DASH manifests (ISO/IEC 23009-1).
//! - [`sort`]: yt-dlp's format ordering.

pub mod codecs;
pub mod m3u8;
pub mod mpd;
pub mod sort;

use crate::model::Format;

/// Hard cap on segments one manifest may expand to. A hostile or broken
/// manifest (`r="2000000000"`, a 1 ms segment duration over a week-long
/// period) must produce an error, not exhaust memory.
pub const MAX_SEGMENTS: usize = 1_000_000;

/// A byte range inside a resource (`EXT-X-BYTERANGE`, DASH `range`).
///
/// Converts to an HTTP `Range: bytes=offset-(offset+length-1)` request in the
/// downloader. Unlike HTTP's inclusive end, `length` is a count.
///
/// ```
/// use telluride::formats::ByteRange;
/// let r = ByteRange { offset: 100, length: 50 };
/// assert_eq!(r.offset + r.length - 1, 149); // last byte requested
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// First byte.
    pub offset: u64,
    /// Number of bytes.
    pub length: u64,
}

/// Hints yt-dlp keeps beside a format that [`Format`] has no field for.
///
/// `Format` is FrostWire's output contract and stays small; these extras only
/// steer sorting ([`sort`]) and downloading. The default is "nothing known":
/// every option `None`, `has_drm` false.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FormatExtra {
    /// ISO language tag of the track, when the manifest names one.
    pub language: Option<String>,
    /// `HDR10`, `DV`, ... as derived from the codec string.
    pub dynamic_range: Option<String>,
    /// Audio sampling rate in Hz.
    pub asr: Option<u32>,
    /// yt-dlp `preference` (extractor preference); `None` is neutral.
    pub preference: Option<f64>,
    /// yt-dlp `quality`.
    pub quality: Option<f64>,
    /// yt-dlp `source_preference` (HLS marks alternate audio with -2).
    pub source_preference: Option<f64>,
    /// yt-dlp `language_preference`.
    pub language_preference: Option<f64>,
    /// Audio channel count.
    pub channels: Option<u32>,
    /// The manifest says the stream is DRM protected (not downloadable).
    pub has_drm: bool,
    /// URL of the manifest this format came from.
    pub manifest_url: Option<String>,
    /// `mp4_dash`, `webm_dash`, ...
    pub container: Option<String>,
}

/// A [`Format`] plus the hints that do not fit in it: the common currency of
/// the HLS parser and the sorter.
#[derive(Debug, Clone, PartialEq)]
pub struct ManifestFormat {
    /// What FrostWire reads.
    pub format: Format,
    /// Sorting and download hints.
    pub extra: FormatExtra,
}
