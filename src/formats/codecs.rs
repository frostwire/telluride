//! RFC 6381 codec strings, as understood by yt-dlp's `parse_codecs`.
//!
//! HLS (`CODECS="avc1.64001f,mp4a.40.2"`) and DASH (`codecs="avc1.64001f"`)
//! describe their streams with a comma-separated list of codec identifiers.
//! [`parse_codecs`] classifies each as video, audio or subtitle by its
//! four-character prefix, producing the `vcodec`/`acodec` fields of
//! [`crate::model::Format`] and the HDR hint the sorter uses.
//!
//! ```
//! use telluride::formats::codecs::parse_codecs;
//! // Audio-only: the video side is the literal "none", as in yt-dlp.
//! let c = parse_codecs("mp4a.40.2").unwrap();
//! assert_eq!(c.vcodec, "none");
//! // Dolby Vision is recognised by its prefix.
//! let dv = parse_codecs("dvh1.05.06,ec-3").unwrap();
//! assert_eq!(dv.dynamic_range.as_deref(), Some("DV"));
//! ```

use crate::model::NO_CODEC;

/// What a `CODECS="..."` / `codecs="..."` attribute says about a stream, as
/// returned by [`parse_codecs`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Codecs {
    /// First video codec as written (prefix lower-cased), or `"none"` when
    /// the list names none.
    pub vcodec: String,
    /// First audio codec as written (prefix lower-cased), or `"none"` when
    /// the list names none.
    pub acodec: String,
    /// First subtitle codec (`stpp`, `wvtt`), when present.
    pub scodec: Option<String>,
    /// `DV` (Dolby Vision: `dvh1`, `dvhe`) or `HDR10` (AV1 profile string with
    /// bit depth 10, VP9 profile 2) when the video codec string says so.
    pub dynamic_range: Option<String>,
}

/// Four-character prefixes recognised as video codecs (yt-dlp's list).
const VIDEO: &[&str] = &[
    "avc1", "avc2", "avc3", "avc4", "vp9", "vp8", "hev1", "hev2", "h263", "h264", "mp4v", "hvc1",
    "av1", "theora", "dvh1", "dvhe",
];
/// Four-character prefixes recognised as audio codecs (yt-dlp's list).
const AUDIO: &[&str] = &[
    "flac", "mp4a", "opus", "vorbis", "mp3", "aac", "ac-4", "ac-3", "ec-3", "eac3", "dtsc", "dtse",
    "dtsh", "dtsl",
];

/// yt-dlp's `re.sub(r'0+(?=\d)', '', s)`: a run of zeros followed by a
/// digit disappears; any other run keeps its last zero.
fn strip_leading_zeros(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '0' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        while i < chars.len() && chars[i] == '0' {
            i += 1;
        }
        if !chars.get(i).is_some_and(|c| c.is_ascii_digit()) {
            out.push('0');
        }
    }
    out
}

/// Lower-cases the part before the first `.` (the four-character code).
fn lower_head(codec: &str) -> String {
    match codec.split_once('.') {
        Some((head, rest)) => format!("{}.{rest}", head.to_lowercase()),
        None => codec.to_lowercase(),
    }
}

/// Classifies one comma-separated codec string.
///
/// Returns `None` where yt-dlp returns `{}` (nothing recognised), so the
/// caller leaves the format's codecs unknown rather than claiming `"none"`.
/// Unknown codecs are ignored silently (yt-dlp prints a warning). The
/// special case of exactly two unrecognised entries is kept: yt-dlp then
/// assumes `video,audio` order.
///
/// ```
/// use telluride::formats::codecs::parse_codecs;
/// let c = parse_codecs("avc1.64001f, mp4a.40.2").unwrap();
/// assert_eq!((c.vcodec.as_str(), c.acodec.as_str()), ("avc1.64001f", "mp4a.40.2"));
/// assert!(parse_codecs("").is_none());
/// ```
pub fn parse_codecs(codecs_str: &str) -> Option<Codecs> {
    let split: Vec<&str> = codecs_str
        .trim()
        .trim_matches(',')
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let mut v: Option<String> = None;
    let mut a: Option<String> = None;
    let mut s: Option<String> = None;
    let mut hdr = None;
    for raw in &split {
        let full = lower_head(raw);
        let normalized = strip_leading_zeros(&full);
        let parts: Vec<&str> = normalized.split('.').collect();
        if VIDEO.contains(&parts[0]) {
            if v.is_none() {
                v = Some(full);
                hdr = video_dynamic_range(&parts);
            }
        } else if AUDIO.contains(&parts[0]) {
            a = a.or(Some(full));
        } else if matches!(parts[0], "stpp" | "wvtt") {
            s = s.or(Some(full));
        }
    }
    if v.is_some() || a.is_some() || s.is_some() {
        return Some(Codecs {
            vcodec: v.unwrap_or_else(|| NO_CODEC.into()),
            acodec: a.unwrap_or_else(|| NO_CODEC.into()),
            scodec: s,
            dynamic_range: hdr,
        });
    }
    if let [first, second] = split.as_slice() {
        return Some(Codecs {
            vcodec: (*first).into(),
            acodec: (*second).into(),
            scodec: None,
            dynamic_range: None,
        });
    }
    None
}

/// Dynamic range implied by a video codec's dotted parts: Dolby Vision by
/// prefix, AV1 `av01.P.LLT.10` (fourth part is the bit depth) and VP9
/// profile 2 as HDR10. `parts` come after leading-zero normalisation.
fn video_dynamic_range(parts: &[&str]) -> Option<String> {
    match parts[0] {
        "dvh1" | "dvhe" => Some("DV".into()),
        "av1" if parts.get(3) == Some(&"10") => Some("HDR10".into()),
        "vp9" if parts.get(1) == Some(&"2") => Some("HDR10".into()),
        _ => None,
    }
}
