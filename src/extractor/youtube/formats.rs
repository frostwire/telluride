//! From `streamingData` to [`Format`]s: collecting the `n`/`sig` challenges, applying solved
//! answers to the URLs, describing each stream and ordering them worst to best.
//!
//! Ported from `_extract_formats_and_subtitles` in yt-dlp's `extractor/youtube/_video.py`.
//!
//! # Pipeline
//!
//! 1. [`collect_challenges`] gathers every `n` value and scrambled-signature length of the
//!    streams that would be used, for the solver ([`challenges`](super::challenges)).
//! 2. [`final_url`] turns each stream into a downloadable URL: a ciphered stream gets its
//!    unscrambled signature appended ([`apply_signature`]), and `n` is replaced by its solved
//!    answer ([`set_query_param`]). A stream whose challenge was not solved gives `None` and is
//!    dropped.
//! 3. [`build_formats`] describes each stream (codecs from `mimeType` via [`split_mime`] and
//!    [`parse_codecs`], falling back to the [`itag`] table; sizes; `format_note`),
//!    de-duplicates across clients (first client wins per itag, audio track and DRC flag) and
//!    sorts worst to best.
//!
//! Streams that are never listed: live adaptive fragments (`targetDurationSec`), OTF streams
//! (they need fragment walking) and DRM-protected ones.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::youtube::formats::{build_formats, ClientResponse, Solved};
//! use serde_json::json;
//!
//! let body = json!({"streamingData": {"formats": [{
//!     "itag": 18, "url": "https://x.example/videoplayback?ratebypass=yes",
//!     "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"",
//!     "height": 360, "width": 640, "bitrate": 500000
//! }]}});
//! let responses = [ClientResponse { client: "visionos", body }];
//! let formats = build_formats(&responses, &Solved::default(), Some(60.0));
//! assert_eq!(formats.len(), 1);
//! assert_eq!(formats[0].format_id, "18");
//! assert!(formats[0].has_video() && formats[0].has_audio());
//! ```

use super::itag;
use super::jv;
use crate::model::{Format, NO_CODEC};
use crate::url::{form_decode, percent_decode, percent_encode};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One client's `player` answer.
#[derive(Debug, Clone)]
pub struct ClientResponse {
    /// yt-dlp's client name, `tv_samsung`.
    pub client: &'static str,
    /// The JSON body.
    pub body: Value,
}

/// What a stream URL still needs before it can be downloaded (see [`stream_url`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamUrl {
    /// A ready URL.
    Direct(String),
    /// A `signatureCipher`: the base URL, the scrambled signature `s` and the
    /// query parameter (`sp`) the solved signature goes into.
    Cipher {
        /// The URL to append the signature to.
        url: String,
        /// The scrambled signature.
        s: String,
        /// Parameter name for the solved signature (default `signature`).
        sp: String,
    },
}

/// Reads a stream's URL or cipher; `None` when it has neither (or the cipher is malformed).
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::{stream_url, StreamUrl};
/// use serde_json::json;
///
/// let direct = json!({"url": "https://x.example/v"});
/// assert_eq!(stream_url(&direct), Some(StreamUrl::Direct("https://x.example/v".into())));
///
/// let cipher = json!({"signatureCipher": "s=AB&sp=sig&url=https%3A%2F%2Fx.example%2Fv%3Fa%3D1"});
/// assert_eq!(
///     stream_url(&cipher),
///     Some(StreamUrl::Cipher { url: "https://x.example/v?a=1".into(), s: "AB".into(), sp: "sig".into() })
/// );
/// assert_eq!(stream_url(&json!({})), None);
/// ```
pub fn stream_url(stream: &Value) -> Option<StreamUrl> {
    if let Some(u) = stream.get("url").and_then(Value::as_str) {
        return Some(StreamUrl::Direct(u.to_string()));
    }
    let cipher = stream.get("signatureCipher")?.as_str()?;
    let pairs = decode_pairs(cipher);
    let get = |k: &str| pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.clone());
    let url = get("url").filter(|u| u.starts_with("http"))?;
    let s = get("s").filter(|s| !s.is_empty())?;
    Some(StreamUrl::Cipher {
        url,
        s,
        sp: get("sp").filter(|p| !p.is_empty()).unwrap_or_else(|| "signature".into()),
    })
}

/// Splits a query string into form-decoded `(key, value)` pairs.
fn decode_pairs(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (form_decode(k), form_decode(v))
        })
        .collect()
}

/// The decoded value of query parameter `key` of a URL string (first occurrence; the fragment
/// is ignored).
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::query_value;
///
/// assert_eq!(query_value("https://h.example/p?a=1&n=x%20y#frag", "n").as_deref(), Some("x y"));
/// assert_eq!(query_value("https://h.example/p", "n"), None);
/// ```
pub fn query_value(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or(query);
    decode_pairs(query)
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Replaces (or appends) query parameter `key` in `url`, leaving the other
/// parameters byte for byte as they were (signed URLs break if re-encoded).
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::set_query_param;
///
/// assert_eq!(set_query_param("https://h.example/p?a=1&n=old&b=%2F", "n", "new"), "https://h.example/p?a=1&n=new&b=%2F");
/// assert_eq!(set_query_param("https://h.example/p?a=1", "n", "v"), "https://h.example/p?a=1&n=v");
/// ```
pub fn set_query_param(url: &str, key: &str, value: &str) -> String {
    let (base, frag) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let (path, query) = match base.split_once('?') {
        Some((p, q)) => (p, q),
        None => (base, ""),
    };
    let encoded = percent_encode(value);
    let mut replaced = false;
    let mut parts: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let k = p.split_once('=').map_or(p, |(k, _)| k);
            if percent_decode(k) == key {
                replaced = true;
                format!("{k}={encoded}")
            } else {
                p.to_string()
            }
        })
        .collect();
    if !replaced {
        parts.push(format!("{key}={encoded}"));
    }
    let mut out = format!("{path}?{}", parts.join("&"));
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// Every challenge the responses contain, as collected by [`collect_challenges`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Challenges {
    /// `n` values (one answer each).
    pub n: BTreeSet<String>,
    /// Lengths of scrambled signatures; one permutation answers all of a length.
    pub sig_lens: BTreeSet<usize>,
}

impl Challenges {
    /// True when there is nothing to solve.
    pub fn is_empty(&self) -> bool {
        self.n.is_empty() && self.sig_lens.is_empty()
    }
}

/// Solved challenges: `n` -> answer, signature length -> index permutation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Solved {
    /// Answers to `n` challenges.
    pub n: BTreeMap<String, String>,
    /// For each scrambled-signature length, the output index list: the solved
    /// signature is `spec.map(|i| s[i])`.
    pub sig: BTreeMap<usize, Vec<usize>>,
}

/// All streams of a response (`formats` then `adaptiveFormats`).
fn streams(body: &Value) -> impl Iterator<Item = &Value> {
    ["formats", "adaptiveFormats"]
        .into_iter()
        .filter_map(move |k| body.pointer(&format!("/streamingData/{k}"))?.as_array())
        .flatten()
        .filter(|v| v.is_object())
}

/// Collects the challenges of all streams that we would actually use (skipped streams, see the
/// module docs, contribute none).
pub fn collect_challenges(responses: &[ClientResponse]) -> Challenges {
    let mut out = Challenges::default();
    for stream in responses.iter().flat_map(|r| streams(&r.body)) {
        if skip_stream(stream) {
            continue;
        }
        match stream_url(stream) {
            Some(StreamUrl::Direct(u)) => {
                if let Some(n) = query_value(&u, "n") {
                    out.n.insert(n);
                }
            }
            Some(StreamUrl::Cipher { url, s, .. }) => {
                out.sig_lens.insert(s.chars().count());
                if let Some(n) = query_value(&url, "n") {
                    out.n.insert(n);
                }
            }
            None => {}
        }
    }
    out
}

/// Streams yt-dlp never lists: live adaptive fragments, OTF (needs `sq=`
/// fragment walking) and DRM-protected ones.
fn skip_stream(stream: &Value) -> bool {
    stream.get("targetDurationSec").is_some()
        || stream.get("type").and_then(Value::as_str) == Some("FORMAT_STREAM_TYPE_OTF")
        || stream
            .get("drmFamilies")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
}

/// Applies a solved signature (`spec` indexes into the scrambled `s`, by character). `None`
/// when `spec` points outside `s`.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::apply_signature;
///
/// assert_eq!(apply_signature("abcd", &[3, 0, 2]).as_deref(), Some("dac"));
/// assert_eq!(apply_signature("abcd", &[9]), None);
/// ```
pub fn apply_signature(s: &str, spec: &[usize]) -> Option<String> {
    let chars: Vec<char> = s.chars().collect();
    spec.iter().map(|&i| chars.get(i).copied()).collect()
}

/// Resolves a stream to its final URL, or `None` if a challenge is unsolved.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::{final_url, Solved};
/// use serde_json::json;
///
/// let stream = json!({"url": "https://h.example/v?n=abc&x=1"});
/// // Unsolved `n`: the stream is unusable (it would be throttled).
/// assert_eq!(final_url(&stream, &Solved::default()), None);
///
/// let mut solved = Solved::default();
/// solved.n.insert("abc".into(), "xyz".into());
/// assert_eq!(final_url(&stream, &solved).as_deref(), Some("https://h.example/v?n=xyz&x=1"));
/// ```
pub fn final_url(stream: &Value, solved: &Solved) -> Option<String> {
    let mut url = match stream_url(stream)? {
        StreamUrl::Direct(u) => u,
        StreamUrl::Cipher { url, s, sp } => {
            let spec = solved.sig.get(&s.chars().count())?;
            let sig = apply_signature(&s, spec)?;
            // yt-dlp appends the signature as is: its alphabet is URL-safe.
            format!("{url}&{sp}={sig}")
        }
    };
    if let Some(n) = query_value(&url, "n") {
        let answer = solved.n.get(&n)?;
        url = set_query_param(&url, "n", answer);
    }
    Some(url)
}

/// `video/mp4` -> `mp4`, `audio/mp4` -> `m4a`, ... (yt-dlp's `mimetype2ext`); `None` for types
/// outside the handful the video website serves.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::mime_to_ext;
///
/// assert_eq!(mime_to_ext("audio/mp4"), Some("m4a"));
/// assert_eq!(mime_to_ext("audio/webm"), Some("webm"));
/// assert_eq!(mime_to_ext("text/plain"), None);
/// ```
pub fn mime_to_ext(mime: &str) -> Option<&'static str> {
    Some(match mime.trim().to_ascii_lowercase().as_str() {
        "video/mp4" => "mp4",
        "audio/mp4" => "m4a",
        "video/webm" | "audio/webm" => "webm",
        "video/3gpp" => "3gp",
        "audio/3gpp" => "3gp",
        "video/x-flv" => "flv",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        _ => return None,
    })
}

/// `(video codec, audio codec)` of an RFC 6381 codecs list, `"none"` where a
/// kind is absent (yt-dlp's `parse_codecs`). The first codec of each kind wins.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::parse_codecs;
///
/// assert_eq!(parse_codecs("avc1.4D400C, mp4a.40.2"), ("avc1.4D400C".into(), "mp4a.40.2".into()));
/// assert_eq!(parse_codecs("opus"), ("none".into(), "opus".into()));
/// ```
pub fn parse_codecs(codecs: &str) -> (String, String) {
    const VIDEO: &[&str] = &[
        "avc1", "avc2", "avc3", "avc4", "vp9", "vp8", "hev1", "hev2", "h263", "h264", "mp4v",
        "hvc1", "av1", "av01", "vp0", "theora", "dvh1", "dvhe",
    ];
    const AUDIO: &[&str] = &[
        "mp4a", "opus", "vorbis", "flac", "mp3", "ac-3", "ec-3", "eac3", "dtsc", "dtse", "dtsh",
        "dtsl", "ac-4", "alac", "mha1",
    ];
    let (mut v, mut a) = (None, None);
    for codec in codecs.split(',').map(str::trim).filter(|c| !c.is_empty()) {
        let family = codec.split('.').next().unwrap_or(codec).to_ascii_lowercase();
        let is_video = VIDEO.iter().any(|p| family.starts_with(p));
        if is_video && v.is_none() {
            v = Some(codec.to_string());
        } else if AUDIO.iter().any(|p| family.starts_with(p)) && a.is_none() {
            a = Some(codec.to_string());
        }
    }
    (
        v.unwrap_or_else(|| NO_CODEC.into()),
        a.unwrap_or_else(|| NO_CODEC.into()),
    )
}

/// Splits `video/mp4; codecs="avc1.4D400C"` into `("video/mp4", "avc1.4D400C")`; the codecs
/// part is empty when absent.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::split_mime;
///
/// assert_eq!(split_mime(r#"video/mp4; codecs="avc1.4D400C""#), ("video/mp4".into(), "avc1.4D400C".into()));
/// assert_eq!(split_mime("audio/webm"), ("audio/webm".into(), String::new()));
/// ```
pub fn split_mime(mime: &str) -> (String, String) {
    let (kind, rest) = mime.split_once(';').unwrap_or((mime, ""));
    let codecs = rest
        .split_once("codecs=")
        .map(|(_, c)| c.trim().trim_matches('"').to_string())
        .unwrap_or_default();
    (kind.trim().to_string(), codecs)
}

/// yt-dlp's `http_chunk_size`: googlevideo throttles one long un-ranged request
/// of an adaptive stream (32 KB/s measured) but serves 10 MiB ranges at full
/// speed. Streams with `ratebypass=yes` (muxed itag 18) are not throttled.
pub const GOOGLEVIDEO_CHUNK: u64 = 10 * 1024 * 1024;

/// The chunk size to request for `url`, if it needs one: googlevideo `videoplayback` URLs that
/// are not `ratebypass=yes`.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::formats::{chunk_size_for, GOOGLEVIDEO_CHUNK};
///
/// let adaptive = "https://rr1---sn-x.googlevideo.com/videoplayback?itag=137";
/// assert_eq!(chunk_size_for(adaptive), Some(GOOGLEVIDEO_CHUNK));
/// assert_eq!(chunk_size_for("https://rr1---sn-x.googlevideo.com/videoplayback?ratebypass=yes"), None);
/// assert_eq!(chunk_size_for("https://other.example/video.mp4"), None);
/// ```
pub fn chunk_size_for(url: &str) -> Option<u64> {
    let u = crate::url::Url::parse(url).ok()?;
    let throttled = u.host_is("googlevideo.com")
        && u.path.ends_with("/videoplayback")
        && query_value(url, "ratebypass").as_deref() != Some("yes");
    throttled.then_some(GOOGLEVIDEO_CHUNK)
}

/// Whether the URL says the stream is AI-upscaled (`xtags` contains `sr=1`).
fn is_super_resolution(url: &str) -> bool {
    query_value(url, "xtags")
        .is_some_and(|x| x.split(':').any(|kv| kv == "sr=1"))
}

/// The order of yt-dlp's `quality` field: audio-only formats rank below video.
const QUALITIES: &[&str] = &[
    "tiny",
    "audio_quality_ultralow",
    "audio_quality_low",
    "audio_quality_medium",
    "audio_quality_high",
    "small",
    "medium",
    "large",
    "hd720",
    "hd1080",
    "hd1440",
    "hd2160",
    "hd2880",
    "highres",
];

/// Position of a quality name in [`QUALITIES`]; unknown names rank below all of them.
fn quality_rank(q: &str) -> f64 {
    QUALITIES.iter().position(|x| *x == q).map_or(-1.0, |i| i as f64)
}

/// The sort keys of one format, kept beside it until the final ordering.
struct Ranked {
    /// The format itself.
    format: Format,
    /// Position of the quality name, minus half a step for DRC audio.
    quality: f64,
    /// yt-dlp's `source_preference`: itag 22 ranks below the others at the same quality.
    source: i32,
}

/// Describes one stream as a [`Format`]: ids (`-drc`/`-sr` suffixes), codecs, container, sizes,
/// bitrates, note, and the chunk size. `None` without an itag.
fn describe(stream: &Value, url: String, duration: Option<f64>) -> Option<Ranked> {
    let itag_num = stream.get("itag").and_then(jv::as_u64);
    let itag = itag_num.map(|i| i.to_string())?;
    let table = itag_num.and_then(|i| itag::lookup(u32::try_from(i).ok()?));
    let is_drc = stream.get("isDrc").and_then(Value::as_bool) == Some(true);
    let super_res = is_super_resolution(&url);
    let mime = stream.get("mimeType").and_then(Value::as_str).unwrap_or("");
    let (kind, codec_list) = split_mime(mime);
    let (mut vcodec, mut acodec) = parse_codecs(&codec_list);
    let mut ext = mime_to_ext(&kind).map(str::to_string);
    if codec_list.is_empty() {
        if let Some(t) = table {
            vcodec = t.vcodec.to_string();
            acodec = t.acodec.to_string();
            ext = ext.or_else(|| Some(t.ext.to_string()));
        }
    }
    let format_id = if is_drc {
        format!("{itag}-drc")
    } else if super_res {
        format!("{itag}-sr")
    } else {
        itag.clone()
    };
    let mut format = Format::new(format_id, url, ext.unwrap_or_else(|| "mp4".into()));
    format.vcodec = vcodec;
    format.acodec = acodec;
    format.protocol = Some("https".into());
    format.http_chunk_size = chunk_size_for(&format.url);
    format.height = stream.get("height").and_then(jv::as_u64).map(|h| h as u32);
    format.width = stream.get("width").and_then(jv::as_u64).map(|w| w as u32);
    if format.height.is_none() {
        format.height = table.and_then(|t| t.height);
    }
    format.fps = stream
        .get("fps")
        .and_then(jv::as_u64)
        .filter(|f| *f > 1)
        .map(|f| f as f64);
    format.filesize = stream.get("contentLength").and_then(jv::as_u64);
    let tbr = stream
        .get("averageBitrate")
        .or_else(|| stream.get("bitrate"))
        .and_then(jv::as_f64)
        .map(|b| b / 1000.0);
    format.tbr = tbr;
    let format_duration = stream
        .get("approxDurationMs")
        .and_then(jv::as_f64)
        .map(|ms| ms / 1000.0)
        .or(duration);
    format.filesize_approx = match (tbr, format_duration) {
        (Some(t), Some(d)) if t > 0.0 && d > 0.0 => Some((d * t * 125.0) as u64),
        _ => None,
    };
    match (format.has_video(), format.has_audio()) {
        (false, true) => {
            format.abr = tbr.or(table.and_then(|t| t.abr).map(f64::from));
            format.vbr = Some(0.0);
        }
        (true, false) => {
            format.vbr = tbr;
            format.abr = Some(0.0);
        }
        _ => {}
    }
    let quality = quality_for(stream, &itag);
    format.format_note = note(stream, &quality, is_drc, super_res);
    Some(Ranked {
        quality: quality_rank(&quality) - if is_drc { 0.5 } else { 0.0 },
        source: if itag == "22" { -5 } else { -1 },
        format,
    })
}

/// yt-dlp's `quality` string, with its fix-ups (`tiny` audio, itag 17).
fn quality_for(stream: &Value, itag: &str) -> String {
    let q = stream.get("quality").and_then(Value::as_str).unwrap_or("");
    let audio_q = stream
        .get("audioQuality")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if itag == "17" {
        return "tiny".into();
    }
    if (q == "tiny" || q.is_empty()) && !audio_q.is_empty() {
        return audio_q;
    }
    q.to_string()
}

/// The human `format_note`: audio track, quality label, DRC, AI-upscale, projection, spatial
/// audio, comma-separated.
fn note(stream: &Value, quality: &str, is_drc: bool, super_res: bool) -> Option<String> {
    let track = stream.get("audioTrack");
    let display = track
        .and_then(|t| t.get("displayName"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let default = track
        .and_then(|t| t.get("audioIsDefault"))
        .and_then(Value::as_bool)
        == Some(true);
    let track_note = [display, if default { "(default)" } else { "" }]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let name = stream
        .get("qualityLabel")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| quality.replace("audio_quality_", ""));
    let projection = stream
        .get("projectionType")
        .and_then(Value::as_str)
        .map(|p| p.replace("RECTANGULAR", "").to_ascii_lowercase())
        .unwrap_or_default();
    let spatial = stream
        .get("spatialAudioType")
        .and_then(Value::as_str)
        .map(|p| p.replace("SPATIAL_AUDIO_TYPE_", "").to_ascii_lowercase())
        .unwrap_or_default();
    let parts: Vec<String> = [
        track_note,
        name,
        if is_drc { "DRC".into() } else { String::new() },
        if super_res { "AI-upscaled".into() } else { String::new() },
        projection,
        spatial,
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// What makes a stream unique across clients: (itag, audio track id, DRC flag).
fn stream_id(stream: &Value) -> (String, String, bool) {
    (
        stream
            .get("itag")
            .and_then(jv::as_u64)
            .map(|i| i.to_string())
            .unwrap_or_default(),
        stream
            .pointer("/audioTrack/id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        stream.get("isDrc").and_then(Value::as_bool) == Some(true),
    )
}

/// Builds the format list from every response, first client wins per stream,
/// and returns it ordered worst to best like yt-dlp's default sort. Streams with an unsolved
/// challenge, without an itag, or in the skipped kinds are left out. `duration` (seconds) is the
/// fallback for estimating `filesize_approx` from the bitrate.
pub fn build_formats(
    responses: &[ClientResponse],
    solved: &Solved,
    duration: Option<f64>,
) -> Vec<Format> {
    let mut seen = BTreeSet::new();
    let mut ranked: Vec<Ranked> = Vec::new();
    for stream in responses.iter().flat_map(|r| streams(&r.body)) {
        if skip_stream(stream) {
            continue;
        }
        let id = stream_id(stream);
        if id.0.is_empty() || seen.contains(&id) {
            continue;
        }
        let Some(url) = final_url(stream, solved) else {
            continue;
        };
        if let Some(r) = describe(stream, url, duration) {
            seen.insert(id);
            ranked.push(r);
        }
    }
    sort_ranked(&mut ranked);
    ranked.into_iter().map(|r| r.format).collect()
}

/// yt-dlp's video codec preference (AV1 best, then VP9, H.265, H.264, ...).
fn vcodec_rank(v: &str) -> i32 {
    let f = v.split('.').next().unwrap_or(v).to_ascii_lowercase();
    match f.as_str() {
        "av01" | "av1" => 7,
        "vp9" | "vp09" => 6,
        "hev1" | "hvc1" | "h265" | "hev2" => 5,
        "avc1" | "avc2" | "avc3" | "avc4" | "h264" => 4,
        "vp8" | "vp08" => 3,
        "h263" => 2,
        "theora" => 1,
        _ => 0,
    }
}

/// yt-dlp's audio codec preference (lossless best, then Opus, Vorbis, AAC, ...).
fn acodec_rank(a: &str) -> i32 {
    let f = a.split('.').next().unwrap_or(a).to_ascii_lowercase();
    match f.as_str() {
        "flac" | "alac" => 9,
        "opus" => 8,
        "vorbis" => 7,
        "mp4a" | "aac" => 6,
        "mp3" => 5,
        "eac3" | "ec-3" => 4,
        "ac-3" | "ac3" => 3,
        _ => 0,
    }
}

/// Ascending order of yt-dlp's default sort:
/// `hasvid, quality, res, fps, source, vcodec, acodec, bitrate`.
fn sort_ranked(list: &mut [Ranked]) {
    let key = |r: &Ranked| {
        let f = &r.format;
        (
            // Audio-only streams first (yt-dlp sorts `hasvid` ahead of `quality`).
            if f.has_video() { 1.0e3 } else { 0.0 } + r.quality,
            f64::from(f.height.unwrap_or(0)),
            f.fps.unwrap_or(0.0),
            f64::from(r.source),
            f64::from(vcodec_rank(&f.vcodec)),
            f64::from(acodec_rank(&f.acodec)),
            f.tbr.unwrap_or(0.0),
        )
    };
    list.sort_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        ka.0.total_cmp(&kb.0)
            .then(ka.1.total_cmp(&kb.1))
            .then(ka.2.total_cmp(&kb.2))
            .then(ka.3.total_cmp(&kb.3))
            .then(ka.4.total_cmp(&kb.4))
            .then(ka.5.total_cmp(&kb.5))
            .then(ka.6.total_cmp(&kb.6))
    });
}
