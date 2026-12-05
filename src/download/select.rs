//! Format selection: yt-dlp's default `bestvideo*+bestaudio/best`, and
//! `bestaudio/best` for `-a`.
//!
//! Candidates are the formats a downloader exists for (progressive HTTP, HLS,
//! DASH segments), ranked by [`crate::formats::sort::sort_formats`]
//! (yt-dlp's `FormatSorter`), worst to best; "best" is the last match.
//!
//! ```text
//!   Info.formats ─filter (protocol supported, URL present)─▶ sort worst..best
//!        │
//!        ├─ both exist and the pair can be joined (pure Rust, or ffmpeg as a
//!        │  fallback): Plan::Merge{best video-only, best audio-only}
//!        └─ otherwise: Plan::Single(best muxed, else simply the best)
//! ```
//!
//! # Example
//!
//! ```
//! use telluride::download::select::{choose, Plan};
//! use telluride::model::{Format, Info};
//!
//! let mut video = Format::new("v", "https://e.example/v.mp4", "mp4");
//! video.acodec = "none".into();
//! video.vcodec = "avc1.64001f".into();
//! video.height = Some(1080);
//! let mut audio = Format::new("a", "https://e.example/a.m4a", "m4a");
//! audio.vcodec = "none".into();
//! audio.acodec = "mp4a.40.2".into();
//! let info = Info { formats: vec![video, audio], ..Info::default() };
//!
//! // The two halves are merged into an mp4...
//! assert!(matches!(choose(&info, true), Some(Plan::Merge { ref ext, .. }) if ext == "mp4"));
//! // ...unless nothing can join them, then the best single file is taken.
//! assert!(matches!(choose(&info, false), Some(Plan::Single(_))));
//! ```

use crate::formats::sort::sort_formats;
use crate::model::{Format, Info};

/// How the bytes of a format are fetched; decides which downloader runs.
/// Computed by [`protocol_of`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// One progressive `http(s)` file.
    Http,
    /// HLS playlist (`.m3u8`), downloaded segment by segment.
    Hls,
    /// DASH segment list, downloaded fragment by fragment.
    Dash,
    /// MHTML storyboards (a video website's thumbnail strips): never downloaded.
    Mhtml,
    /// Anything else (rtmp, f4m, websocket fragments, ...): listed by the
    /// extractor but not downloadable here.
    Other,
}

impl Protocol {
    /// True when a downloader exists for this protocol.
    pub fn is_supported(self) -> bool {
        matches!(self, Protocol::Http | Protocol::Hls | Protocol::Dash)
    }
}

/// Classifies a format by its `protocol`, `ext` and URL.
///
/// Checked in this order: MHTML (`ext` or protocol), HLS (`m3u8*` protocol,
/// `m3u8` extension or a `.m3u8` path, ignoring query and fragment), DASH
/// (protocol containing `dash`, or a `.mpd` path), plain HTTP (empty, `http`
/// or `https`), else [`Protocol::Other`].
///
/// ```
/// use telluride::download::select::{protocol_of, Protocol};
/// use telluride::model::Format;
/// let hls = Format::new("1", "https://e.example/a/index.m3u8?token=x", "mp4");
/// assert_eq!(protocol_of(&hls), Protocol::Hls);
/// let mp4 = Format::new("2", "https://e.example/v.mp4", "mp4");
/// assert_eq!(protocol_of(&mp4), Protocol::Http);
/// ```
pub fn protocol_of(f: &Format) -> Protocol {
    let proto = f.protocol.as_deref().unwrap_or("").to_ascii_lowercase();
    let path = f
        .url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if f.ext == "mhtml" || proto.contains("mhtml") {
        Protocol::Mhtml
    } else if proto.starts_with("m3u8") || f.ext == "m3u8" || path.ends_with(".m3u8") {
        Protocol::Hls
    } else if proto.contains("dash") || path.ends_with(".mpd") {
        Protocol::Dash
    } else if proto.is_empty() || proto == "http" || proto == "https" {
        Protocol::Http
    } else {
        Protocol::Other
    }
}

/// What to download, as decided by [`choose`].
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// One file (muxed, or the only stream there is).
    Single(Box<Format>),
    /// A video-only and an audio-only stream, joined by [`crate::container`].
    Merge {
        /// The video stream.
        video: Box<Format>,
        /// The audio stream.
        audio: Box<Format>,
        /// Container of the merged file.
        ext: String,
    },
}

/// Downloadable formats, sorted worst to best with yt-dlp's default
/// `FormatSorter`, so "best" is the last match whatever order the extractor
/// listed them in.
fn candidates(info: &Info) -> Vec<Format> {
    let mut fs: Vec<Format> = info
        .formats
        .iter()
        .filter(|f| protocol_of(f).is_supported() && !f.url.is_empty())
        .cloned()
        .collect();
    sort_formats(&mut fs);
    fs
}

/// The best (last) format satisfying `pred` in a worst-to-best list.
fn last_where(fs: &[Format], pred: impl Fn(&Format) -> bool) -> Option<&Format> {
    fs.iter().rev().find(|f| pred(f))
}

/// yt-dlp's `best`: the best format with audio and video, else (for sites with
/// incomplete formats) simply the best one.
fn best_single(fs: &[Format]) -> Option<&Format> {
    last_where(fs, |f| f.has_video() && f.has_audio()).or_else(|| fs.last())
}

/// `bestvideo*+bestaudio/best`. `can_merge` is false when no tool can join
/// the two streams, in which case yt-dlp too falls back to `best`.
///
/// Returns `None` when no format has a supported protocol and a URL, which the
/// caller reports as "Requested format is not available".
///
/// # Examples
///
/// ```
/// use telluride::download::select::choose;
/// use telluride::model::Info;
/// assert!(choose(&Info::default(), true).is_none());
/// ```
pub fn choose(info: &Info, can_merge: bool) -> Option<Plan> {
    choose_with(info, &|_, _, _| can_merge)
}

/// [`choose`] with a per-pair decision: `can_merge(video, audio, ext)` says
/// whether this particular video-only and audio-only stream can be joined
/// into a file of container `ext` (the downloader answers yes for every pair
/// [`native_merge_supported`] accepts, and for every pair when ffmpeg is
/// there to take over).
///
/// ```
/// use telluride::download::select::{choose_with, Plan};
/// use telluride::model::{Format, Info};
/// let mut v = Format::new("v", "https://e.example/v.webm", "webm");
/// v.vcodec = "vp9".into();
/// v.acodec = "none".into();
/// let mut a = Format::new("a", "https://e.example/a.webm", "webm");
/// a.vcodec = "none".into();
/// a.acodec = "opus".into();
/// let info = Info { formats: vec![v, a], ..Info::default() };
/// assert!(matches!(choose_with(&info, &|_, _, ext| ext == "webm"), Some(Plan::Merge { .. })));
/// assert!(matches!(choose_with(&info, &|_, _, _| false), Some(Plan::Single(_))));
/// ```
pub fn choose_with(
    info: &Info,
    can_merge: &dyn Fn(&Format, &Format, &str) -> bool,
) -> Option<Plan> {
    let fs = candidates(info);
    let video = last_where(&fs, |f| f.has_video() && !f.has_audio());
    let audio = last_where(&fs, |f| f.has_audio() && !f.has_video());
    if let (Some(v), Some(a)) = (video, audio) {
        let ext = merge_ext(v, a);
        if can_merge(v, a, &ext) {
            return Some(Plan::Merge {
                ext,
                video: Box::new(v.clone()),
                audio: Box::new(a.clone()),
            });
        }
    }
    best_single(&fs).map(|f| Plan::Single(Box::new(f.clone())))
}

/// Codec families the pure-Rust merge can put in a WebM or Matroska file
/// (the video ones, then the audio ones), by [`family`] of the codec string.
const MKV_VIDEO: [&str; 7] = ["avc1", "h264", "hevc", "hvc1", "hev1", "av1", "vp9"];
const MKV_AUDIO: [&str; 4] = ["mp4a", "aacl", "opus", "mp3"];

/// True when [`crate::container::merge()`] can join `video` and `audio` into a
/// `ext` file without ffmpeg, judged from the formats' extensions and codec
/// strings (the files themselves are sniffed again when merging).
///
/// MP4 output takes MP4-family inputs; WebM and Matroska output takes
/// MP4-family or WebM/Matroska inputs whose codecs map to Matroska. See
/// [`crate::container::join`] for the reasons behind each refusal.
///
/// ```
/// use telluride::download::select::native_merge_supported;
/// use telluride::model::Format;
/// let mut v = Format::new("v", "https://e.example/v.mp4", "mp4");
/// v.vcodec = "avc1.64001f".into();
/// let mut a = Format::new("a", "https://e.example/a.m4a", "m4a");
/// a.acodec = "mp4a.40.2".into();
/// assert!(native_merge_supported(&v, &a, "mp4"));
/// a.ext = "webm".into();
/// assert!(!native_merge_supported(&v, &a, "mp4")); // WebM into MP4 needs ffmpeg
/// ```
pub fn native_merge_supported(video: &Format, audio: &Format, ext: &str) -> bool {
    let (v, a) = (video.ext.as_str(), audio.ext.as_str());
    match ext {
        "mp4" | "m4a" | "m4v" | "mov" => {
            MP4_EXTS.contains(&v) && MP4_EXTS.contains(&a) && v != "mp3" && a != "mp3"
        }
        "webm" | "mkv" => {
            let known = |e: &str| MP4_EXTS.contains(&e) || WEBM_EXTS.contains(&e) || e == "mkv";
            known(v)
                && known(a)
                && MKV_VIDEO.contains(&family(&video.vcodec).as_str())
                && MKV_AUDIO.contains(&family(&audio.acodec).as_str())
        }
        _ => false,
    }
}

/// `bestaudio/best`: the best audio-only stream, else the best muxed format
/// (its audio is extracted later).
///
/// ```
/// use telluride::download::select::choose_audio;
/// use telluride::model::{Format, Info};
/// let mut a = Format::new("a", "https://e.example/a.m4a", "m4a");
/// a.vcodec = "none".into();
/// a.acodec = "mp4a.40.2".into();
/// let muxed = Format::new("m", "https://e.example/m.mp4", "mp4");
/// let info = Info { formats: vec![muxed, a], ..Info::default() };
/// assert_eq!(choose_audio(&info).unwrap().format_id, "a");
/// ```
pub fn choose_audio(info: &Info) -> Option<Format> {
    let fs = candidates(info);
    last_where(&fs, |f| f.has_audio() && !f.has_video())
        .or_else(|| best_single(&fs))
        .cloned()
}

/// Codec families an mp4 container can hold (yt-dlp's `COMPATIBLE_CODECS`).
const MP4_CODECS: [&str; 8] = [
    "av1", "hevc", "avc1", "mp4a", "ac-4", "h264", "aacl", "ec-3",
];
/// Codec families a webm container can hold.
const WEBM_CODECS: [&str; 7] = ["av1", "vp9", "vp8", "opus", "vrbs", "vp9x", "vp8x"];
/// Stream extensions whose files can be remuxed into mp4 without re-encoding.
const MP4_EXTS: [&str; 10] = [
    "mp3", "mp4", "m4a", "m4p", "m4b", "m4r", "m4v", "ismv", "isma", "mov",
];
/// Stream extensions whose files can be remuxed into webm.
const WEBM_EXTS: [&str; 2] = ["webm", "weba"];

/// `sanitize_codec` of `get_compatible_ext`: first dotted part, zeros removed.
fn family(codec: &str) -> String {
    codec
        .split('.')
        .next()
        .unwrap_or("")
        .replace('0', "")
        .to_lowercase()
}

/// yt-dlp's `get_compatible_ext` for one video and one audio stream:
/// mp4 when both codecs fit it, webm when both fit that, else the common
/// container of their extensions, else mkv (which holds anything).
///
/// ```
/// use telluride::download::select::merge_ext;
/// use telluride::model::Format;
/// let mut v = Format::new("v", "https://e.example/v", "webm");
/// v.vcodec = "vp9".into();
/// let mut a = Format::new("a", "https://e.example/a", "webm");
/// a.acodec = "opus".into();
/// assert_eq!(merge_ext(&v, &a), "webm");
/// v.vcodec = "avc1.64001f".into();
/// v.ext = "mp4".into();
/// assert_eq!(merge_ext(&v, &a), "mkv"); // H.264 + Opus in mp4/webm: only mkv holds both
/// ```
pub fn merge_ext(video: &Format, audio: &Format) -> String {
    let (vc, ac) = (family(&video.vcodec), family(&audio.acodec));
    for (ext, set) in [("mp4", &MP4_CODECS[..]), ("webm", &WEBM_CODECS[..])] {
        if set.contains(&vc.as_str()) && set.contains(&ac.as_str()) {
            return ext.to_string();
        }
    }
    let (v, a) = (video.ext.as_str(), audio.ext.as_str());
    let all_in = |set: &[&str]| set.contains(&v) && set.contains(&a);
    if v == "mkv" || v == a || all_in(&MP4_EXTS) || all_in(&WEBM_EXTS) {
        return v.to_string();
    }
    "mkv".to_string()
}
