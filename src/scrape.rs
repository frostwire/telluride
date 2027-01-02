//! Helpers shared by the site extractors, ported from the corners of
//! yt-dlp's `extractor/common.py` and `utils/` that more than one site needs:
//! JSON path lookup, balanced-JSON extraction from scripts, extension and URL
//! sanity checks, JSON fetching, format ordering and the final validation.
//!
//! Everything here treats its input as hostile: no panics, no recursion on
//! attacker-controlled depth, no unbounded allocation beyond the input size.
//!
//! If [`html`](crate::html) answers "what does this *page* say?", this module answers the
//! questions an extractor asks next. The functions fall into groups:
//!
//! - **JSON lookups** ([`json_get`], [`str_at`], [`u64_at`], [`f64_at`], [`u32_at`],
//!   [`balanced_json`], [`search_json`]): tolerant `traverse_obj`, because sites are inconsistent
//!   about numbers-as-strings and missing keys.
//! - **Fetching** ([`get_text`], [`get_json`], [`parse_json`], [`json_with_status`],
//!   [`json_array`]): thin wrappers over [`http::get_ok`](crate::http::get_ok) with the right error
//!   mapping, and no response body ever in an error message.
//! - **Small parsers** ([`determine_ext`], [`url_or_none`], [`date_from_timestamp`],
//!   [`text_date`], [`truncate_string`], [`clean_html`], [`base64_decode`], [`xor_cipher`],
//!   [`sha1_hex`], [`clean_podcast_url`], [`js_call_arg`]): ports of yt-dlp utilities.
//! - **Manifests** ([`hls_formats`] and variants, [`dash_formats`]): fetch and expand a master
//!   playlist or MPD into [`Format`]s.
//! - **Building the answer** ([`new_info`], [`format_from_url`], [`ranked`] / [`sort_ranked`],
//!   [`finish`] / [`finish_ordered`], [`dedupe_format_ids`], [`delegate`]): the beginning and the
//!   end of every extractor.
//!
//! # Examples
//!
//! The shape of a typical extractor body, over an API answer already in hand:
//!
//! ```
//! use telluride::scrape::{finish, format_from_url, new_info, parse_json, str_at, u32_at};
//! use telluride::model::Extracted;
//!
//! let api = parse_json(r#"{"title":"Sunset","files":[{"url":"https://cdn.example.com/s.mp4","h":"720"}]}"#)?;
//!
//! let mut info = new_info("example", "Example", "s1", &str_at(&api, &["title"]).unwrap(), "https://example.com/s1");
//! let mut f = format_from_url("720p", &str_at(&api, &["files", "0", "url"]).unwrap());
//! f.height = u32_at(&api, &["files", "0", "h"]); // a number given as a string still works
//! info.formats.push(f);
//!
//! let Extracted::Video(video) = finish("Example", info)? else { unreachable!() };
//! assert_eq!(video.formats[0].height, Some(720));
//! assert_eq!(video.ext, "mp4");
//! # Ok::<(), telluride::Error>(())
//! ```

use crate::error::{Error, Result};
use crate::http::{get_ok, Fetcher, Request};
use crate::model::{Extracted, Format, Info};
use regex::Regex;
use serde_json::Value;

/// A lazily compiled, process-wide regex: `re!(r"...")` yields `&'static Regex`.
///
/// The pattern is compiled on first use and cached in a `static` at the call site, so calling
/// it in a hot function costs a lookup, not a compile. The pattern **must be a valid regex
/// literal**: an invalid one panics the first time it runs (a bug caught by any test that
/// reaches the line, never by input). Exported at the crate root (`telluride::re!`).
///
/// # Examples
///
/// ```
/// let id = telluride::re!(r"/video/(\d+)").captures("https://x.com/video/42").unwrap();
/// assert_eq!(&id[1], "42");
/// ```
#[macro_export]
macro_rules! re {
    ($pattern:expr) => {{
        static CELL: ::std::sync::OnceLock<::regex::Regex> = ::std::sync::OnceLock::new();
        CELL.get_or_init(|| ::regex::Regex::new($pattern).expect("static regex is valid"))
    }};
}

/// Walks `path` through objects (by key) and arrays (by decimal index), like
/// yt-dlp's `traverse_obj(data, ('a', 'b', 0))`. `None` as soon as a step is missing, is the wrong
/// kind of value or an index is out of range; never panics.
///
/// # Examples
///
/// ```
/// use telluride::scrape::json_get;
///
/// let v = serde_json::json!({"a": {"b": [10, 20]}});
/// assert_eq!(json_get(&v, &["a", "b", "1"]), Some(&serde_json::json!(20)));
/// assert_eq!(json_get(&v, &["a", "x"]), None);
/// assert_eq!(json_get(&v, &[]), Some(&v));
/// ```
pub fn json_get<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(v, |cur, key| match cur {
        Value::Object(m) => m.get(*key),
        Value::Array(a) => key.parse::<usize>().ok().and_then(|i| a.get(i)),
        _ => None,
    })
}

/// A non-empty string at `path`; numbers and booleans are not coerced (an empty string is `None`
/// too, since "missing" and "empty" mean the same to an extractor).
///
/// # Examples
///
/// ```
/// let v = serde_json::json!({"t": "hi", "e": "", "n": 5});
/// assert_eq!(telluride::scrape::str_at(&v, &["t"]).as_deref(), Some("hi"));
/// assert_eq!(telluride::scrape::str_at(&v, &["e"]), None);
/// assert_eq!(telluride::scrape::str_at(&v, &["n"]), None);
/// ```
pub fn str_at(v: &Value, path: &[&str]) -> Option<String> {
    json_get(v, path)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A non-negative integer at `path`: JSON integers, whole floats and numeric
/// strings are accepted (sites are inconsistent about it). Negative and non-finite values are
/// `None`; fractions are truncated.
///
/// # Examples
///
/// ```
/// use telluride::scrape::u64_at;
///
/// let v = serde_json::json!({"a": 7, "b": "8", "c": 9.0, "d": -1, "e": "x"});
/// assert_eq!(u64_at(&v, &["a"]), Some(7));
/// assert_eq!(u64_at(&v, &["b"]), Some(8));
/// assert_eq!(u64_at(&v, &["c"]), Some(9));
/// assert_eq!(u64_at(&v, &["d"]), None);
/// assert_eq!(u64_at(&v, &["e"]), None);
/// ```
pub fn u64_at(v: &Value, path: &[&str]) -> Option<u64> {
    match json_get(v, path)? {
        Value::Number(n) => n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0)
                .map(|f| f as u64)
        }),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

/// A finite float at `path`; numeric strings are accepted (frame rates, bitrates).
///
/// # Examples
///
/// ```
/// let v = serde_json::json!({"fps": "29.97"});
/// assert_eq!(telluride::scrape::f64_at(&v, &["fps"]), Some(29.97));
/// ```
pub fn f64_at(v: &Value, path: &[&str]) -> Option<f64> {
    match json_get(v, path)? {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

/// [`u64_at`] narrowed to `u32` (heights, widths); `None` when it does not fit.
pub fn u32_at(v: &Value, path: &[&str]) -> Option<u32> {
    u64_at(v, path).and_then(|n| u32::try_from(n).ok())
}

/// Returns the text of the balanced JSON object or array that starts at the
/// first `{` or `[` of `text`, respecting string literals and escapes. A single linear scan
/// with a depth counter (no recursion), so nesting depth cannot overflow the stack. `None` when
/// the brackets never balance. The result is *not* validated as JSON.
///
/// # Examples
///
/// ```
/// use telluride::scrape::balanced_json;
///
/// let script = r#"var cfg = {"a": "}", "b": [1, {"c": 2}]}; other();"#;
/// assert_eq!(balanced_json(script), Some(r#"{"a": "}", "b": [1, {"c": 2}]}"#));
/// assert_eq!(balanced_json("{ unterminated"), None);
/// ```
pub fn balanced_json(text: &str) -> Option<&str> {
    let start = text.find(['{', '['])?;
    let bytes = text.as_bytes();
    let (mut depth, mut in_str, mut esc) = (0usize, false, false);
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            match (esc, b) {
                (true, _) => esc = false,
                (false, b'\\') => esc = true,
                (false, b'"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&text[start..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// yt-dlp's `_search_json`: finds `start` in `text` and parses the balanced
/// JSON value that follows it. How extractors read `ytInitialData = {...};`-style blobs out of
/// a page's scripts. `None` when the marker is absent or what follows is not valid JSON.
///
/// # Examples
///
/// ```
/// use regex::Regex;
/// use telluride::scrape::search_json;
///
/// let page = "<script>window.__DATA__ = {\"id\": 5};</script>";
/// let start = Regex::new(r"window\.__DATA__\s*=\s*").unwrap();
/// assert_eq!(search_json(page, &start).unwrap()["id"], 5);
/// ```
pub fn search_json(text: &str, start: &Regex) -> Option<Value> {
    let m = start.find(text)?;
    let tail = &text[m.end()..];
    let json = balanced_json(tail)?;
    serde_json::from_str(json).ok()
}

/// A format with the sort hints yt-dlp keeps beside it (`quality`,
/// `preference`, ...), for extractors whose order the default sort alone
/// does not give. Built by [`ranked`], sorted by [`sort_ranked`].
pub struct Ranked {
    /// The format.
    pub format: Format,
    /// Sort hints (`quality`, `preference`, ...), see [`crate::formats::FormatExtra`].
    pub extra: crate::formats::FormatExtra,
}

impl crate::formats::sort::Sortable for Ranked {
    fn format(&self) -> &Format {
        &self.format
    }
    fn extra(&self) -> Option<&crate::formats::FormatExtra> {
        Some(&self.extra)
    }
}

/// Wraps `format` with yt-dlp's `quality` and `preference` hints (higher is better; `None`
/// means "no opinion").
///
/// # Examples
///
/// ```
/// use telluride::{model::Format, scrape::{ranked, sort_ranked}};
///
/// let sd = ranked(Format::new("sd", "https://e.com/sd.mp4", "mp4"), Some(2.0), None);
/// let hd = ranked(Format::new("hd", "https://e.com/hd.mp4", "mp4"), Some(1.0), None);
/// // The site's own quality hint beats everything else, so "sd" sorts last (best) here.
/// let sorted = sort_ranked(vec![hd, sd], &[]);
/// assert_eq!(sorted.last().map(|f| f.format_id.as_str()), Some("sd"));
/// ```
pub fn ranked(format: Format, quality: Option<f64>, preference: Option<f64>) -> Ranked {
    Ranked {
        format,
        extra: crate::formats::FormatExtra {
            quality,
            preference,
            ..crate::formats::FormatExtra::default()
        },
    }
}

/// Sorts worst to best with yt-dlp's order, `fields` being the extractor's
/// `_format_sort_fields` (tried first; an unparsable list falls back to the default order).
/// See [`formats::sort`](crate::formats::sort) for the field syntax. The sort is stable.
pub fn sort_ranked(mut items: Vec<Ranked>, fields: &[&str]) -> Vec<Format> {
    let spec = crate::formats::sort::SortSpec::parse(fields).unwrap_or_default();
    crate::formats::sort::sort_by_preference(&mut items, &spec);
    items.into_iter().map(|r| r.format).collect()
}

/// The extension of a URL path (`.mp4`), lower-cased, like yt-dlp's
/// `determine_ext`: query and fragment are ignored, and only short
/// alphanumeric suffixes count (at most five characters).
///
/// # Examples
///
/// ```
/// use telluride::scrape::determine_ext;
///
/// assert_eq!(determine_ext("https://cdn.x.com/a/Clip.MP4?token=1#t").as_deref(), Some("mp4"));
/// assert_eq!(determine_ext("https://x.com/watch"), None);
/// assert_eq!(determine_ext("https://x.com/watch?f=a.mp4"), None); // the query is ignored
/// ```
pub fn determine_ext(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let last = path.rsplit('/').next()?;
    let (_, ext) = last.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| ext.to_ascii_lowercase())
}

const AUDIO_EXTS: &[&str] = &[
    "aac", "ac3", "aiff", "alac", "amr", "ape", "dts", "eac3", "f4a", "f4b", "flac", "isma", "m4a",
    "m4b", "m4p", "m4r", "mid", "midi", "mka", "mp2", "mp3", "mpga", "oga", "ogg", "opus", "ra",
    "spx", "vorbis", "wav", "weba", "wma",
];
const VIDEO_EXTS: &[&str] = &[
    "3g2", "3gp", "asf", "avi", "divx", "f4v", "flv", "ismv", "m2ts", "m4v", "mk3d", "mkv", "mov",
    "mp4", "mpeg", "mpg", "mts", "ogv", "ogx", "rm", "rmvb", "ts", "vob", "vp9", "webm", "wmv",
];
const ANIMATED_IMAGE_EXTS: &[&str] = &["apng", "avif", "gif", "mng", "webp"];
/// The extensions of playlists, which name a protocol and not the saved file.
const MANIFEST_EXTS: &[&str] = &["f4m", "ism", "m3u8", "mpd", "smil"];

fn has_ext(extensions: &[&str], ext: &str) -> bool {
    extensions
        .iter()
        .any(|known| known.eq_ignore_ascii_case(ext))
}

/// Whether the extension identifies an audio-only file.
pub(crate) fn is_audio_ext(ext: &str) -> bool {
    has_ext(AUDIO_EXTS, ext)
}

/// Whether the extension identifies a video container.
pub(crate) fn is_video_ext(ext: &str) -> bool {
    has_ext(VIDEO_EXTS, ext)
}

/// Whether the extension identifies an animated image format.
pub(crate) fn is_animated_image_ext(ext: &str) -> bool {
    has_ext(ANIMATED_IMAGE_EXTS, ext)
}

/// Whether a download may be saved with this extension, ignoring case.
pub(crate) fn is_media_ext(ext: &str) -> bool {
    is_audio_ext(ext) || is_video_ext(ext) || is_animated_image_ext(ext)
}

/// The extension of the media or manifest at `url`. Anything else, such as the
/// `php` of a script that serves the video, says nothing about the file: `mp4`.
pub(crate) fn media_ext(url: &str) -> String {
    determine_ext(url)
        .filter(|ext| is_media_ext(ext) || MANIFEST_EXTS.contains(&ext.as_str()))
        .unwrap_or_else(|| "mp4".to_string())
}

/// yt-dlp's `url_or_none`: an `http(s)`, `rtmp*`, `mms`, `ftp` or
/// scheme-relative URL; the latter is returned with `https:`. Anything else (`javascript:`,
/// `data:`, a bare path, an empty string) is `None`.
///
/// # Examples
///
/// ```
/// use telluride::scrape::url_or_none;
///
/// assert_eq!(url_or_none("//cdn.x.com/a.mp4").as_deref(), Some("https://cdn.x.com/a.mp4"));
/// assert_eq!(url_or_none("javascript:void(0)"), None);
/// ```
pub fn url_or_none(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(rest) = t.strip_prefix("//") {
        return (!rest.is_empty()).then(|| format!("https://{rest}"));
    }
    let (scheme, rest) = t.split_once("://")?;
    let ok = !rest.is_empty()
        && matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "rtmp" | "rtmps" | "rtmpt" | "rtmpe" | "mms" | "ftp" | "ftps"
        );
    ok.then(|| t.to_string())
}

/// Seconds since the epoch to `YYYYMMDD` (UTC), like `upload_date`. Total over all `i64`
/// inputs that fit the calendar arithmetic.
///
/// # Examples
///
/// ```
/// use telluride::scrape::date_from_timestamp;
///
/// assert_eq!(date_from_timestamp(0), "19700101");
/// assert_eq!(date_from_timestamp(1_709_982_000), "20240309");
/// ```
pub fn date_from_timestamp(ts: i64) -> String {
    let z = ts.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}")
}

/// yt-dlp's `truncate_string(s, left)`: strings longer than `left` characters
/// keep their first `left - 3` characters and end in `...`, so the result is never longer than
/// `left`. (Unlike [`util::truncate_for_log`](crate::util::truncate_for_log), which appends
/// the ellipsis *after* `max` characters.)
///
/// # Examples
///
/// ```
/// use telluride::scrape::truncate_string;
///
/// assert_eq!(truncate_string("abcdefghij", 6), "abc...");
/// assert_eq!(truncate_string("short", 6), "short");
/// ```
pub fn truncate_string(s: &str, left: usize) -> String {
    if s.chars().count() <= left {
        s.to_string()
    } else {
        format!(
            "{}...",
            s.chars().take(left.saturating_sub(3)).collect::<String>()
        )
    }
}

/// The geo-restriction error for a page that shows a "not available in your area" wall
/// instead of its player: some video sites answer HTTP 200 with that notice to the regions
/// they refuse. Ask only after extraction has failed, so a mention of the phrase on a page
/// that plays can never break it.
///
/// # Examples
///
/// ```
/// use telluride::scrape::area_wall;
///
/// let page = "<p> This content is not available in your area </p>";
/// assert!(area_wall(page, "Example", "42").is_some());
/// assert!(area_wall("<p>Hello</p>", "Example", "42").is_none());
/// ```
pub fn area_wall(page: &str, key: &'static str, id: &str) -> Option<Error> {
    crate::re!(r">\s*This content is not available in your area\s*<")
        .is_match(page)
        .then(|| {
            Error::extractor(
                key,
                format!(
                    "{id}: This video is not available from your location due to geo restriction"
                ),
            )
        })
}

/// yt-dlp's `clean_html`: `<br>` and paragraph ends become newlines, other
/// tags vanish, entities are decoded, whitespace around lines is trimmed. For turning a
/// description's HTML into the plain text FrostWire shows.
///
/// # Examples
///
/// ```
/// use telluride::scrape::clean_html;
///
/// assert_eq!(clean_html("Hello<br>&amp; <b>welcome</b></p><p>Bye"), "Hello\n& welcome\nBye");
/// ```
pub fn clean_html(s: &str) -> String {
    let breaks = crate::re!(r"(?i)<br\s*/?>|</p>\s*<p[^>]*>");
    let tags = crate::re!(r"<[^>]*>");
    let with_breaks = breaks.replace_all(s, "\n");
    let stripped = tags.replace_all(&with_breaks, "");
    crate::util::html_unescape(&stripped)
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Decodes standard (or URL-safe) base64, ignoring padding and whitespace.
/// Returns `None` on any other character. (Padding is optional because sites strip it.)
///
/// # Examples
///
/// ```
/// use telluride::scrape::base64_decode;
///
/// assert_eq!(base64_decode("aGVsbG8"), Some(b"hello".to_vec()));
/// assert_eq!(base64_decode("aGVs bG8="), Some(b"hello".to_vec()));
/// assert_eq!(base64_decode("a$b"), None);
/// ```
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// XORs `data` with `key` repeated (an empty key returns `data` unchanged). The weak obfuscation
/// some players put on URLs; applying it twice is the identity.
///
/// # Examples
///
/// ```
/// use telluride::scrape::xor_cipher;
///
/// let secret = xor_cipher(b"k", b"abc");
/// assert_eq!(xor_cipher(b"k", &secret), b"abc");
/// ```
pub fn xor_cipher(key: &[u8], data: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    data.iter()
        .zip(key.iter().cycle())
        .map(|(d, k)| d ^ k)
        .collect()
}

/// Dates written with a month name (`Nov 07, 2017`, `7 November 2017`,
/// `Monday, 29 Nov 2012`) or numerically (`2017-11-07`) to `YYYYMMDD`; the
/// month-name subset of yt-dlp's `unified_strdate`. Month names are matched by their first
/// three letters (English only); a day outside 1..=31 is `None`. Falls back to
/// [`util::unified_date`](crate::util::unified_date) for numeric dates.
///
/// # Examples
///
/// ```
/// use telluride::scrape::text_date;
///
/// assert_eq!(text_date("Nov 07, 2017").as_deref(), Some("20171107"));
/// assert_eq!(text_date("Monday, 29 Nov 2012").as_deref(), Some("20121129"));
/// assert_eq!(text_date("2017-11-07").as_deref(), Some("20171107"));
/// ```
pub fn text_date(s: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let month_of = |name: &str| {
        let lower = name.to_ascii_lowercase();
        MONTHS
            .iter()
            .position(|m| lower.starts_with(m))
            .map(|i| i + 1)
    };
    let day_first = crate::re!(r"\b(\d{1,2})(?:st|nd|rd|th)?\s+([A-Za-z]{3,9})\.?,?\s+(\d{4})\b");
    let month_first = crate::re!(r"\b([A-Za-z]{3,9})\.?\s+(\d{1,2})(?:st|nd|rd|th)?,?\s+(\d{4})\b");
    let (y, m, d) = if let Some(c) = day_first.captures(s).filter(|c| month_of(&c[2]).is_some()) {
        (
            c[3].to_string(),
            month_of(&c[2])?,
            c[1].parse::<u32>().ok()?,
        )
    } else if let Some(c) = month_first
        .captures(s)
        .filter(|c| month_of(&c[1]).is_some())
    {
        (
            c[3].to_string(),
            month_of(&c[1])?,
            c[2].parse::<u32>().ok()?,
        )
    } else {
        return crate::util::unified_date(s);
    };
    (1..=31).contains(&d).then(|| format!("{y}{m:02}{d:02}"))
}

/// SHA-1 of `data` as lowercase hex. Some site APIs sign requests with it
/// (an `X-Jam-Call` header); it is not used for anything security relevant. A hand-rolled SHA-1
/// avoids a dependency; **do not use it to protect anything**.
///
/// # Examples
///
/// ```
/// assert_eq!(
///     telluride::scrape::sha1_hex(b"abc"),
///     "a9993e364706816aba3e25717850c26c9cd0d89d"
/// );
/// ```
pub fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        for (hv, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *hv = hv.wrapping_add(v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

/// yt-dlp's `clean_podcast_url`: drops the analytics redirect prefixes
/// (`chtbl.com/track/...`, `dts.podtrac.com/redirect.mp3/...`, ...) that
/// podcast hosts put in front of the real media URL.
///
/// # Examples
///
/// ```
/// use telluride::scrape::clean_podcast_url;
///
/// assert_eq!(
///     clean_podcast_url("https://chtbl.com/track/ABC/traffic.example.com/ep1.mp3"),
///     "https://traffic.example.com/ep1.mp3"
/// );
/// ```
pub fn clean_podcast_url(url: &str) -> String {
    let stripped = crate::re!(
        r"(?:(?:chtbl\.com/track|media\.blubrry\.com|play\.podtrac\.com|chrt\.fm/track|mgln\.ai/e)(?:/[^/.]+)?|(?:dts|www)\.podtrac\.com/(?:pts/)?redirect\.[0-9a-z]{3,4}|flex\.acast\.com|pd(?:cn\.co|st\.fm)/e|[0-9]\.gum\.fm|pscrb\.fm/rss/p)/"
    )
    .replace(url, "");
    crate::re!(r"^\w+://(\w+://)")
        .replace(&stripped, "$1")
        .into_owned()
}

/// GETs `url` (2xx required) and returns the body as text (lossy UTF-8).
///
/// # Errors
/// [`Error::Network`] / [`Error::Http`].
pub fn get_text(fetcher: &dyn Fetcher, url: &str) -> Result<String> {
    Ok(get_ok(fetcher, &Request::get(url))?.text())
}

/// Sends `req` and parses a 2xx body as JSON. The usual way to call a site's API.
///
/// # Errors
/// [`Error::Network`], [`Error::Http`], or [`Error::Parse`] for bad JSON.
pub fn get_json(fetcher: &dyn Fetcher, req: &Request) -> Result<Value> {
    let resp = get_ok(fetcher, req)?;
    parse_json(&resp.text())
}

/// Parses `text` as JSON without echoing it in the error (a body can carry a token).
///
/// # Examples
///
/// ```
/// use telluride::{scrape::parse_json, Error};
///
/// assert_eq!(parse_json("[1,2]").unwrap()[1], 2);
/// assert!(matches!(parse_json("<html>"), Err(Error::Parse(_))));
/// ```
///
/// # Errors
/// [`Error::Parse`].
pub fn parse_json(text: &str) -> Result<Value> {
    serde_json::from_str(text)
        .map_err(|e| Error::Parse(format!("Unable to parse JSON response: {e}")))
}

/// Sends `req` and returns the status plus the body as JSON when it is one.
/// Used by sites whose error answers (404, 403) carry the reason in JSON; the status is the
/// caller's to interpret, and a body that is not JSON is `None`, not an error.
///
/// # Errors
/// [`Error::Network`] only.
pub fn json_with_status(fetcher: &dyn Fetcher, req: &Request) -> Result<(u16, Option<Value>)> {
    let resp = fetcher.fetch(req)?;
    Ok((resp.status, serde_json::from_slice(&resp.body).ok()))
}

/// GETs `req` and returns the JSON array it answers, or an empty list when the
/// request fails, answers a non-2xx status or is not an array: the media-list
/// endpoints of several adult video websites are best-effort (yt-dlp's
/// `fatal=False`).
pub fn json_array(fetcher: &dyn Fetcher, req: &Request) -> Vec<Value> {
    let Ok(resp) = get_ok(fetcher, req) else {
        return Vec::new();
    };
    match serde_json::from_slice::<Value>(&resp.body) {
        Ok(Value::Array(a)) => a,
        _ => Vec::new(),
    }
}

/// A format from a bare media URL: extension from the URL, protocol from
/// scheme and extension (`m3u8_native` for `.m3u8`, `http_dash_segments` for
/// `.mpd`). Codecs stay `unknown` until the caller says otherwise. The extension defaults to
/// `mp4` when the URL has none that media files use.
///
/// # Examples
///
/// ```
/// use telluride::scrape::format_from_url;
///
/// let f = format_from_url("hd", "https://cdn.x.com/a.m3u8?sig=1");
/// assert_eq!(f.ext, "m3u8");
/// assert_eq!(f.protocol.as_deref(), Some("m3u8_native"));
/// assert_eq!(format_from_url("x", "https://cdn.x.com/play").ext, "mp4");
/// ```
pub fn format_from_url(format_id: &str, url: &str) -> Format {
    let ext = media_ext(url);
    let protocol = match ext.as_str() {
        "m3u8" => "m3u8_native".to_string(),
        "mpd" => "http_dash_segments".to_string(),
        _ => url.split("://").next().unwrap_or("https").to_string(),
    };
    let mut f = Format::new(format_id, url, ext);
    f.protocol = Some(protocol);
    f
}

/// Fetches the HLS master playlist at `url` and expands it into renditions
/// named `{id}-...` (yt-dlp's `_extract_m3u8_formats` with `m3u8_id=id`).
/// DRM-protected playlists yield nothing. When the playlist cannot be
/// fetched or parsed (some CDNs refuse non-browser clients) the manifest
/// itself is offered as one `m3u8_native` format, so the downloader can still
/// try it; yt-dlp would drop it with a warning.
///
/// Network access goes through `fetcher`, so it can be exercised offline:
///
/// ```
/// # use std::collections::BTreeMap;
/// # use telluride::error::{Error, Result};
/// # use telluride::http::{Fetcher, Request, Response, Stream};
/// # struct Master;
/// # impl Fetcher for Master {
/// #     fn fetch(&self, req: &Request) -> Result<Response> {
/// #         let body = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\nlow.m3u8\n\
/// #                     #EXT-X-STREAM-INF:BANDWIDTH=2800000,RESOLUTION=1280x720\nhigh.m3u8\n";
/// #         Ok(Response { status: 200, final_url: req.url.clone(), headers: BTreeMap::new(), body: body.as_bytes().to_vec() })
/// #     }
/// #     fn open(&self, _: &Request) -> Result<Stream> { Err(Error::Network("n/a".into())) }
/// # }
/// let formats = telluride::scrape::hls_formats(&Master, "https://cdn.example.com/master.m3u8", "hls", false);
/// assert_eq!(formats.len(), 2);
/// assert!(formats.iter().any(|f| f.height == Some(720)));
/// ```
pub fn hls_formats(fetcher: &dyn Fetcher, url: &str, id: &str, live: bool) -> Vec<Format> {
    hls_formats_with(fetcher, url, Some(id), live)
}

/// [`hls_formats`] with an optional `m3u8_id` (sites that give no rendition names pass
/// none, which makes yt-dlp number the renditions).
pub fn hls_formats_with(
    fetcher: &dyn Fetcher,
    url: &str,
    id: Option<&str>,
    live: bool,
) -> Vec<Format> {
    hls_formats_headers(fetcher, url, id, live, &[])
}

/// [`hls_formats_with`] for CDNs that insist on request headers (a
/// `Referer`, typically): they are sent for the playlist and recorded in each
/// returned format's `http_headers` so the downloader repeats them. This is the function the
/// others delegate to; yt-dlp's standard headers are always sent underneath.
pub fn hls_formats_headers(
    fetcher: &dyn Fetcher,
    url: &str,
    id: Option<&str>,
    live: bool,
    headers: &[(&str, &str)],
) -> Vec<Format> {
    use crate::formats::m3u8::{parse_master, M3u8Options};
    // yt-dlp sends its standard headers (Accept, Accept-Language, ...) on every
    // request, with the site's own on top; some CDNs refuse a bare request.
    let mut req = Request::get(url);
    for (k, v) in crate::http::std_headers() {
        req = req.header(&k, &v);
    }
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let parsed = get_ok(fetcher, &req).ok().and_then(|resp| {
        let base = crate::url::Url::parse(&resp.final_url)
            .or_else(|_| crate::url::Url::parse(url))
            .ok()?;
        let opts = M3u8Options {
            m3u8_id: id.map(str::to_string),
            live,
        };
        parse_master(&resp.text(), &base, &opts).ok()
    });
    let mut formats: Vec<Format> = match parsed {
        Some(m) if m.has_drm => Vec::new(),
        Some(m) if !m.formats.is_empty() => m.formats.into_iter().map(|f| f.format).collect(),
        _ => {
            let mut f = format_from_url(id.unwrap_or("hls"), url);
            f.protocol = Some("m3u8_native".into());
            vec![f]
        }
    };
    for f in &mut formats {
        for (k, v) in headers {
            f.http_headers.insert((*k).to_string(), (*v).to_string());
        }
    }
    formats
}

/// The first quoted argument of the player-script call `name(...)` (either
/// quote style), as in `html5player.setVideoTitle('...')`. Two adult video websites
/// share this player. `None` when the call is absent or its argument is empty or unquoted.
///
/// # Examples
///
/// ```
/// use telluride::scrape::js_call_arg;
///
/// let page = "html5player.setVideoTitle('Hot summer');";
/// assert_eq!(js_call_arg(page, "html5player.setVideoTitle").as_deref(), Some("Hot summer"));
/// ```
pub fn js_call_arg(page: &str, name: &str) -> Option<String> {
    let re = Regex::new(&format!(
        r#"{}\s*\(\s*(?:"([^"]+)"|'([^']+)')"#,
        regex::escape(name)
    ))
    .ok()?;
    re.captures(page)
        .and_then(|c| c.get(1).or_else(|| c.get(2)))
        .map(|m| m.as_str().to_string())
}

/// Moves the format `better` after `worse` when the sorter left it before
/// (yt-dlp ranks them with an explicit `quality`, which [`Format`] does not
/// carry). Does nothing unless both are present. `formats` is worst to best, so "better" must
/// come later.
///
/// # Examples
///
/// ```
/// use telluride::{model::Format, scrape::rank_above};
///
/// let mut v = vec![
///     Format::new("hd", "https://e.com/hd.mp4", "mp4"),
///     Format::new("sd", "https://e.com/sd.mp4", "mp4"),
/// ];
/// rank_above(&mut v, "hd", "sd"); // hd was sorted before sd: swap them
/// assert_eq!(v[1].format_id, "hd");
/// ```
pub fn rank_above(formats: &mut [Format], better: &str, worse: &str) {
    let pos = |id: &str| formats.iter().position(|f| f.format_id == id);
    if let (Some(b), Some(w)) = (pos(better), pos(worse)) {
        if b < w {
            formats.swap(b, w);
        }
    }
}

/// yt-dlp's `_check_formats`: keeps only the formats whose URL answers. Meant
/// for manifest formats (small playlists), because the whole body is read. Non-`http` URLs are
/// kept. Sequential (one request per format); compare [`probe`](crate::probe), which tests
/// direct links in parallel and reads only their first bytes.
pub fn check_formats(fetcher: &dyn Fetcher, formats: &mut Vec<Format>) {
    formats.retain(|f| {
        if !f.url.starts_with("http") {
            return true;
        }
        let mut req = Request::get(&f.url);
        for (k, v) in &f.http_headers {
            req = req.header(k, v);
        }
        get_ok(fetcher, &req).is_ok()
    });
}

/// Fetches the DASH manifest at `url` and expands it into representations
/// named `{id}-...` (yt-dlp's `_extract_mpd_formats`). Falls back to one
/// `http_dash_segments` format holding the manifest URL when it cannot be
/// fetched or parsed; DRM representations are dropped.
///
/// Mirror of [`hls_formats`] for `.mpd` manifests (see [`formats::mpd`](crate::formats::mpd)).
pub fn dash_formats(fetcher: &dyn Fetcher, url: &str, id: &str) -> Vec<Format> {
    use crate::formats::mpd::{parse_mpd, MpdOptions};
    let parsed = get_ok(fetcher, &Request::get(url)).ok().and_then(|resp| {
        let base = crate::url::Url::parse(&resp.final_url)
            .or_else(|_| crate::url::Url::parse(url))
            .ok()?;
        let opts = MpdOptions {
            mpd_id: Some(id.to_string()),
        };
        parse_mpd(&resp.text(), &base, &opts).ok()
    });
    match parsed {
        Some(m) if m.usable().next().is_some() => m.usable().map(|f| f.format.clone()).collect(),
        Some(m) if !m.formats.is_empty() => Vec::new(),
        _ => {
            let mut f = format_from_url(id, url);
            f.protocol = Some("http_dash_segments".into());
            vec![f]
        }
    }
}

/// A fresh [`Info`] with the identity fields every extractor sets: `extractor` (display name),
/// `key` (yt-dlp's `extractor_key`), `id`, `title` (whitespace-collapsed) and the page URL.
/// Everything else is empty for the extractor to fill.
///
/// # Examples
///
/// ```
/// let info = telluride::scrape::new_info("example", "Example", "ID", "  A\n title ", "https://video.example.com/watch?v=ID");
/// assert_eq!(info.title, "A title");
/// assert_eq!(info.extractor_key, "Example");
/// assert!(info.formats.is_empty());
/// ```
pub fn new_info(extractor: &str, key: &str, id: &str, title: &str, webpage_url: &str) -> Info {
    Info {
        id: id.to_string(),
        title: crate::util::clean_text(title),
        extractor: extractor.to_string(),
        extractor_key: key.to_string(),
        webpage_url: webpage_url.to_string(),
        ..Info::default()
    }
}

/// Final step of every extractor: drops unusable formats, orders them, picks
/// the default container and refuses an empty result with yt-dlp's wording. Every extractor
/// ends with `finish(KEY, info)`.
///
/// # Errors
/// [`Error::Extractor`] when no format has a URL.
pub fn finish(key: &'static str, mut info: Info) -> Result<Extracted> {
    crate::formats::sort::sort_formats(&mut info.formats);
    finish_ordered(key, info)
}

/// yt-dlp's `process_video_result` turns whitespace in format ids into `_`
/// (`Audio Only` becomes `Audio_Only`) and renames repeated ids to `id-0`,
/// `id-1`, ... (by position among the repeats). FrostWire keys its UI on `format_id`, so ids
/// must be unique within a video.
///
/// # Examples
///
/// ```
/// use telluride::{model::Format, scrape::dedupe_format_ids};
///
/// let mut v = vec![
///     Format::new("Audio Only", "https://e.com/1", "m4a"),
///     Format::new("x", "https://e.com/2", "mp4"),
///     Format::new("x", "https://e.com/3", "mp4"),
/// ];
/// dedupe_format_ids(&mut v);
/// let ids: Vec<_> = v.iter().map(|f| f.format_id.as_str()).collect();
/// assert_eq!(ids, ["Audio_Only", "x-0", "x-1"]);
/// ```
pub fn dedupe_format_ids(formats: &mut [Format]) {
    for f in formats.iter_mut() {
        if f.format_id.contains(char::is_whitespace) {
            f.format_id = f.format_id.split_whitespace().collect::<Vec<_>>().join("_");
        }
    }
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for f in formats.iter() {
        *counts.entry(f.format_id.clone()).or_default() += 1;
    }
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for f in formats.iter_mut() {
        if counts.get(&f.format_id).copied().unwrap_or(0) > 1 {
            let n = seen.entry(f.format_id.clone()).or_default();
            f.format_id = format!("{}-{n}", f.format_id);
            *n += 1;
        }
    }
}

/// Like [`finish`] for extractors that already ordered `formats` worst to best
/// (sites whose preference is not expressible in the generic sort key).
///
/// # Errors
/// [`Error::Extractor`] when no format has a URL.
pub fn finish_ordered(key: &'static str, mut info: Info) -> Result<Extracted> {
    info.formats.retain(|f| !f.url.is_empty());
    if info.formats.is_empty() {
        return Err(Error::extractor(key, "No video formats found"));
    }
    dedupe_format_ids(&mut info.formats);
    if info.ext.is_empty() {
        // Manifest extensions are not containers: prefer the last real one.
        info.ext = info
            .formats
            .iter()
            .rfind(|f| !matches!(f.ext.as_str(), "m3u8" | "mpd"))
            .map_or_else(|| "mp4".to_string(), |f| f.ext.clone());
    }
    Ok(Extracted::Video(Box::new(info)))
}

thread_local! {
    /// How many [`delegate`] hops this thread is inside; bounds the recursion.
    static DELEGATION_DEPTH: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// Hands `target` (a URL found in a page: an external player, a quoted
/// post, ...) back to the extractor registry, like yt-dlp's `url_result`.
/// Chains are cut after three hops so a page that points at itself cannot
/// recurse forever.
///
/// # Errors
/// [`Error::Extractor`] when the chain is too deep, else whatever the
/// delegated extraction returns.
pub fn delegate(
    ctx: &crate::extractor::Context<'_>,
    key: &'static str,
    target: &str,
) -> Result<Extracted> {
    const MAX_HOPS: u8 = 3;
    let depth = DELEGATION_DEPTH.with(std::cell::Cell::get);
    if depth >= MAX_HOPS {
        return Err(Error::extractor(key, "Too many embedded-page redirections"));
    }
    DELEGATION_DEPTH.with(|d| d.set(depth + 1));
    let result = crate::extractor::extract(ctx, target);
    DELEGATION_DEPTH.with(|d| d.set(depth));
    result
}

/// One URL per extractor that FrostWire users paste, used by the site fuzz
/// target to reach every extractor with arbitrary bodies. Each sample must be
/// claimed by exactly the extractor it is listed for. Extend it with every
/// new extractor.
pub const SAMPLE_URLS: &[&str] = &[
    "https://streamable.com/dnd1",
    "https://coub.com/view/5u5n1",
    "https://www.bitchute.com/video/UGlrF9o9b-Q/",
    "https://imgur.com/A61SaA1",
    "https://rumble.com/embed/v2e7kjc/",
    "https://archive.org/details/Cops1922",
    "https://youtube-dl.bandcamp.com/track/youtube-dl-test-song",
    "https://www.ted.com/talks/sir_ken_robinson_do_schools_kill_creativity",
    "https://ok.ru/video/20079905452",
    "https://clips.twitch.tv/FaintLightGullWholeWheat",
    "https://www.mixcloud.com/dholbach/cryptkeeper/",
    "https://bsky.app/profile/bsky.app/post/3l3vgf77uco2g",
    "https://vimeo.com/76979871",
    "https://medal.tv/games/valorant/clips/jTBFnLKdLy15K",
    "https://www.vidlii.com/watch?v=tJluaH4BJ3v",
    "https://soundcloud.com/forss/flickermood",
    "https://framatube.org/videos/watch/9c9de5e8-0a1e-484a-b099-e80766180a6d",
    "https://www.flickr.com/photos/forestwander-nature-pictures/5645318632/",
    "https://www.pinterest.com/pin/664281013778109217/",
    "https://rutube.ru/video/3eac3b4561676c17df9132a9a1e62e3e/",
    "https://www.twitch.tv/videos/2928653119",
    "https://commons.wikimedia.org/wiki/File:Die_Temperaturkurve_der_Erde_(ZDF,_Terra_X)_720p_HD_50FPS.webm",
    "https://share.vidyard.com/watch/PaQzDAT1h8JqB8ivEu2j6Y",
    "https://www.jamendo.com/track/196219/stories-from-emona-i",
    "https://audius.co/ZEVY/sweater-weather-zevy-remix",
    "https://www.bandlab.com/track/04b37e88dba24967b9dac8eb8567ff39_07d7f906fc96ee11b75e000d3a428fff",
    "https://audioboom.com/posts/7398103",
    "https://api.spreaker.com/episode/12534508",
    "https://api.simplecast.com/episodes/b6dc49a2-9404-4853-9aa9-9cfc097be876",
    "https://vocaroo.com/1de8yA3LNe77",
    "https://api.spreaker.com/show/4652058",
    "https://framatube.org/c/framasoft_channel/videos",
    "https://www.twitch.tv/riotgames/videos",
    "https://audius.co/ZEVY/playlist/some-list-1",
    "https://soundcloud.com/the-concept-band/sets/the-royal-concept-ep",
    "https://blazo.bandcamp.com/album/jazz-format-mixtape-vol-1",
    "https://www.jamendo.com/album/29279/between-two-worlds",
    "https://www.bitchute.com/embed/UGlrF9o9b-Q/",
    "https://rumble.com/v2gszuq-augustine-college-faith-seeking-understanding-interview-with-todd-anderson.html",
    "https://www.xvideos.com/video.olutcti3fd3/is_she_hot_or_what_carwash_milf",
    "https://www.xnxx.com/video-55awb78/skyrim_test_video",
    "https://www.eporner.com/video-YNSm41ldw8s/she-s-worth-the-stretch/",
    "https://www.eporner.com/embed/3YRUtzMcWn0",
    "https://xhamster.com/videos/my-verification-video-scottishmistress23-11937369",
    "https://xhamster.com/xembed.php?video=3328539",
    "https://www.instagram.com/reel/Chunk8-jurw/",
    "https://x.com/DavidToons_/status/1578353380363501568",
    "https://x.com/i/broadcasts/1MKgNNXAZdmxL",
    "https://www.threads.com/@zuck/post/CuVZDmnuDzw",
    "https://www.pornhub.com/view_video.php?viewkey=ph5a1b2c3d4e5f6",
    "https://www.pornhub.com/model/test-model/videos",
    "https://www.redtube.com/38864951",
    "https://www.youporn.com/watch/505835/sex-ed-is-it-safe-to-masturbate-daily/",
    "https://www.youporn.com/category/popular-with-women/popular/",
    "https://www.tube8.com/porn-video/79004711/",
];
