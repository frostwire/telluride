//! Format selection: yt-dlp's default `bestvideo*+bestaudio/best`, and
//! `bestaudio/best` for `-a`.
//!
//! Candidates are the formats a downloader exists for (progressive HTTP, HLS,
//! DASH segments), ranked by [`crate::formats::sort::sort_formats`]
//! (yt-dlp's `FormatSorter`), worst to best; "best" is the last match.

use crate::formats::sort::sort_formats;
use crate::model::{Format, Info};

/// How the bytes of a format are fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// One progressive `http(s)` file.
    Http,
    /// HLS playlist (`.m3u8`), downloaded segment by segment.
    Hls,
    /// DASH segment list, downloaded fragment by fragment.
    Dash,
    /// MHTML storyboards: never downloaded.
    Mhtml,
    /// Anything else (rtmp, f4m, ...).
    Other,
}

impl Protocol {
    /// True when a downloader exists for this protocol.
    pub fn is_supported(self) -> bool {
        matches!(self, Protocol::Http | Protocol::Hls | Protocol::Dash)
    }
}

/// Classifies a format by its `protocol`, `ext` and URL.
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

/// What to download.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// One file (muxed, or the only stream there is).
    Single(Box<Format>),
    /// A video-only and an audio-only stream, joined by ffmpeg.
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

fn last_where(fs: &[Format], pred: impl Fn(&Format) -> bool) -> Option<&Format> {
    fs.iter().rev().find(|f| pred(f))
}

/// yt-dlp's `best`: the best format with audio and video, else (for sites with
/// incomplete formats) simply the best one.
fn best_single(fs: &[Format]) -> Option<&Format> {
    last_where(fs, |f| f.has_video() && f.has_audio()).or_else(|| fs.last())
}

/// `bestvideo*+bestaudio/best`. `can_merge` is false when ffmpeg is missing,
/// in which case yt-dlp too falls back to `best`.
pub fn choose(info: &Info, can_merge: bool) -> Option<Plan> {
    let fs = candidates(info);
    if can_merge {
        let video = last_where(&fs, |f| f.has_video() && !f.has_audio());
        let audio = last_where(&fs, |f| f.has_audio() && !f.has_video());
        if let (Some(v), Some(a)) = (video, audio) {
            return Some(Plan::Merge {
                ext: merge_ext(v, a),
                video: Box::new(v.clone()),
                audio: Box::new(a.clone()),
            });
        }
    }
    best_single(&fs).map(|f| Plan::Single(Box::new(f.clone())))
}

/// `bestaudio/best`.
pub fn choose_audio(info: &Info) -> Option<Format> {
    let fs = candidates(info);
    last_where(&fs, |f| f.has_audio() && !f.has_video())
        .or_else(|| best_single(&fs))
        .cloned()
}

const MP4_CODECS: [&str; 8] = [
    "av1", "hevc", "avc1", "mp4a", "ac-4", "h264", "aacl", "ec-3",
];
const WEBM_CODECS: [&str; 7] = ["av1", "vp9", "vp8", "opus", "vrbs", "vp9x", "vp8x"];
const MP4_EXTS: [&str; 10] = [
    "mp3", "mp4", "m4a", "m4p", "m4b", "m4r", "m4v", "ismv", "isma", "mov",
];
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
/// container of their extensions, else mkv.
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
