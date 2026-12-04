//! The classic itag table: what a video website format id means when the stream description is
//! missing its `mimeType` or sizes.
//!
//! An *itag* is the video website's numeric format id (18 is muxed 360p MP4, 22 is muxed 720p MP4, 137
//! is 1080p H.264 video only, ...). Ported from the `_formats` table that yt-dlp shipped for
//! years (it now trusts `mimeType`); it is kept here as a fallback in
//! [`formats`](super::formats) and as documentation. Codec strings are generic family names,
//! not exact `avc1.xxxxxx` profiles, and the table lists only the classic itags: modern
//! AV1/VP9/Opus streams always carry a `mimeType`.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::youtube::itag::lookup;
//!
//! let hd = lookup(22).unwrap();
//! assert_eq!((hd.ext, hd.height), ("mp4", Some(720)));
//! assert!(hd.is_muxed());
//!
//! assert!(!lookup(137).unwrap().is_muxed()); // video only
//! assert!(lookup(999_999).is_none());
//! ```

/// What an itag stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItagInfo {
    /// The itag number.
    pub itag: u32,
    /// Container extension (`mp4`, `webm`, `m4a`, `3gp`, `flv`).
    pub ext: &'static str,
    /// Video codec family or `"none"`.
    pub vcodec: &'static str,
    /// Audio codec family or `"none"`.
    pub acodec: &'static str,
    /// Frame height in pixels, for video streams.
    pub height: Option<u32>,
    /// Frame rate when it is not the default 30 (or lower).
    pub fps: Option<u32>,
    /// Typical audio bitrate in kbit/s.
    pub abr: Option<u32>,
}

impl ItagInfo {
    /// True when the stream has both audio and video.
    pub fn is_muxed(&self) -> bool {
        self.vcodec != "none" && self.acodec != "none"
    }
}

/// Looks an itag up in [`ITAGS`]; `None` for ids the classic table does not know.
pub fn lookup(itag: u32) -> Option<&'static ItagInfo> {
    ITAGS.iter().find(|i| i.itag == itag)
}

/// Shorthand for one [`ItagInfo`] row of [`ITAGS`].
macro_rules! it {
    ($itag:expr, $ext:expr, $v:expr, $a:expr, $h:expr, $fps:expr, $abr:expr) => {
        ItagInfo { itag: $itag, ext: $ext, vcodec: $v, acodec: $a, height: $h, fps: $fps, abr: $abr }
    };
}

/// Every itag we know, in no particular order (lookups are linear: the table is small and only
/// consulted when a stream lacks its own description).
pub static ITAGS: &[ItagInfo] = &[
    it!(5, "flv", "h263", "mp3", Some(240), None, Some(64)),
    it!(6, "flv", "h263", "mp3", Some(270), None, Some(64)),
    it!(13, "3gp", "mp4v", "aac", None, None, None),
    it!(17, "3gp", "mp4v", "aac", Some(144), None, Some(24)),
    it!(18, "mp4", "avc1.42001E", "mp4a.40.2", Some(360), None, Some(96)),
    it!(22, "mp4", "avc1.64001F", "mp4a.40.2", Some(720), None, Some(192)),
    it!(34, "flv", "avc1.64001F", "mp4a.40.2", Some(360), None, Some(128)),
    it!(35, "flv", "avc1.64001F", "mp4a.40.2", Some(480), None, Some(128)),
    it!(36, "3gp", "mp4v", "aac", Some(240), None, Some(32)),
    it!(37, "mp4", "avc1.640028", "mp4a.40.2", Some(1080), None, Some(192)),
    it!(38, "mp4", "avc1.640028", "mp4a.40.2", Some(3072), None, Some(192)),
    it!(43, "webm", "vp8", "vorbis", Some(360), None, Some(128)),
    it!(44, "webm", "vp8", "vorbis", Some(480), None, Some(128)),
    it!(45, "webm", "vp8", "vorbis", Some(720), None, Some(192)),
    it!(46, "webm", "vp8", "vorbis", Some(1080), None, Some(192)),
    it!(59, "mp4", "avc1.4D401F", "mp4a.40.2", Some(480), None, Some(128)),
    it!(78, "mp4", "avc1.4D401F", "mp4a.40.2", Some(480), None, Some(128)),
    it!(160, "mp4", "avc1", "none", Some(144), None, None),
    it!(133, "mp4", "avc1", "none", Some(240), None, None),
    it!(134, "mp4", "avc1", "none", Some(360), None, None),
    it!(135, "mp4", "avc1", "none", Some(480), None, None),
    it!(136, "mp4", "avc1", "none", Some(720), None, None),
    it!(137, "mp4", "avc1", "none", Some(1080), None, None),
    it!(264, "mp4", "avc1", "none", Some(1440), None, None),
    it!(266, "mp4", "avc1", "none", Some(2160), None, None),
    it!(138, "mp4", "avc1", "none", Some(2160), None, None),
    it!(212, "mp4", "avc1", "none", Some(480), None, None),
    it!(298, "mp4", "avc1", "none", Some(720), Some(60), None),
    it!(299, "mp4", "avc1", "none", Some(1080), Some(60), None),
    it!(167, "webm", "vp8", "none", Some(360), None, None),
    it!(168, "webm", "vp8", "none", Some(480), None, None),
    it!(169, "webm", "vp8", "none", Some(720), None, None),
    it!(170, "webm", "vp8", "none", Some(1080), None, None),
    it!(218, "webm", "vp8", "none", Some(480), None, None),
    it!(219, "webm", "vp8", "none", Some(480), None, None),
    it!(278, "webm", "vp9", "none", Some(144), None, None),
    it!(242, "webm", "vp9", "none", Some(240), None, None),
    it!(243, "webm", "vp9", "none", Some(360), None, None),
    it!(244, "webm", "vp9", "none", Some(480), None, None),
    it!(245, "webm", "vp9", "none", Some(480), None, None),
    it!(246, "webm", "vp9", "none", Some(480), None, None),
    it!(247, "webm", "vp9", "none", Some(720), None, None),
    it!(248, "webm", "vp9", "none", Some(1080), None, None),
    it!(271, "webm", "vp9", "none", Some(1440), None, None),
    it!(272, "webm", "vp9", "none", Some(2160), None, None),
    it!(302, "webm", "vp9", "none", Some(720), Some(60), None),
    it!(303, "webm", "vp9", "none", Some(1080), Some(60), None),
    it!(308, "webm", "vp9", "none", Some(1440), Some(60), None),
    it!(313, "webm", "vp9", "none", Some(2160), None, None),
    it!(315, "webm", "vp9", "none", Some(2160), Some(60), None),
    it!(330, "webm", "vp09.02", "none", Some(144), Some(60), None),
    it!(331, "webm", "vp09.02", "none", Some(240), Some(60), None),
    it!(332, "webm", "vp09.02", "none", Some(360), Some(60), None),
    it!(333, "webm", "vp09.02", "none", Some(480), Some(60), None),
    it!(334, "webm", "vp09.02", "none", Some(720), Some(60), None),
    it!(335, "webm", "vp09.02", "none", Some(1080), Some(60), None),
    it!(336, "webm", "vp09.02", "none", Some(1440), Some(60), None),
    it!(337, "webm", "vp09.02", "none", Some(2160), Some(60), None),
    it!(394, "mp4", "av01", "none", Some(144), None, None),
    it!(395, "mp4", "av01", "none", Some(240), None, None),
    it!(396, "mp4", "av01", "none", Some(360), None, None),
    it!(397, "mp4", "av01", "none", Some(480), None, None),
    it!(398, "mp4", "av01", "none", Some(720), None, None),
    it!(399, "mp4", "av01", "none", Some(1080), None, None),
    it!(400, "mp4", "av01", "none", Some(1440), None, None),
    it!(401, "mp4", "av01", "none", Some(2160), None, None),
    it!(402, "mp4", "av01", "none", Some(4320), None, None),
    it!(571, "mp4", "av01", "none", Some(4320), None, None),
    it!(139, "m4a", "none", "mp4a.40.5", None, None, Some(48)),
    it!(140, "m4a", "none", "mp4a.40.2", None, None, Some(128)),
    it!(141, "m4a", "none", "mp4a.40.2", None, None, Some(256)),
    it!(256, "m4a", "none", "mp4a.40.2", None, None, Some(192)),
    it!(258, "m4a", "none", "mp4a.40.2", None, None, Some(384)),
    it!(171, "webm", "none", "vorbis", None, None, Some(128)),
    it!(172, "webm", "none", "vorbis", None, None, Some(256)),
    it!(249, "webm", "none", "opus", None, None, Some(50)),
    it!(250, "webm", "none", "opus", None, None, Some(70)),
    it!(251, "webm", "none", "opus", None, None, Some(160)),
];
