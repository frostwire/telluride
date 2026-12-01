//! MPEG-DASH manifests (`.mpd`, ISO/IEC 23009-1).
//!
//! A DASH manifest (Media Presentation Description) is an XML tree: a
//! `Period` holds `AdaptationSet`s (video, audio, text) and each holds
//! `Representation`s (one rendition at one bitrate). How the bytes of a
//! representation are addressed depends on which segment description
//! applies, searched on the Representation, then its AdaptationSet, then the
//! Period (children override parents):
//!
//! - `SegmentTemplate` with `$Number$` or `$Time$` URLs, driven by either a
//!   fixed `duration` or a `SegmentTimeline` of `S` entries (`t`, `d`, and
//!   `r` repeats; `r="-1"` runs to the end of the period);
//! - `SegmentList` with explicit `SegmentURL`s (and optional `mediaRange`);
//! - `SegmentBase`: the whole representation is one file and a `sidx` box at
//!   `indexRange` locates the pieces;
//! - none of those: a lone `BaseURL` is the media file itself.
//!
//! ```text
//!   MPD text ─parse_dom─▶ bounded XML tree
//!                            │ per Period / AdaptationSet / Representation
//!                            ▼
//!               inherited MsInfo (template, timeline, list, init)
//!                            │ plan_fragments
//!                            ▼
//!      Mpd { formats: Vec<MpdFormat { fragments }>, subtitles, .. }
//!                            │ identical representations of later periods
//!                            ▼ merged (fragments appended)
//!                crate::download::dash  (fetch and concatenate)
//! ```
//!
//! [`parse_mpd`] ports yt-dlp's `_parse_mpd_periods` / `_merge_mpd_periods`:
//! every `Representation` of video, audio and text `AdaptationSet`s becomes
//! an [`MpdFormat`] with the same `format_id`, bitrate, codecs and fragment
//! list yt-dlp computes, including `SegmentTemplate` (`$Number$`, `$Time$`,
//! `$Bandwidth$`, `$RepresentationID$` with `%0Nd` widths), `SegmentTimeline`
//! repeats, `SegmentList` and `BaseURL` chains. `SegmentBase` (one file with
//! a `sidx` index) is reported through [`SegmentBaseInfo`].
//!
//! Manifests are untrusted. The XML is read into a bounded tree (nesting and
//! node caps), the total number of segments is capped at
//! [`MAX_SEGMENTS`], and every malformed attribute
//! skips one representation (with a warning) instead of the whole manifest
//! or the process.
//!
//! # Example
//!
//! ```
//! use telluride::formats::mpd::{parse_mpd, MpdOptions};
//! use telluride::url::Url;
//!
//! let mpd = r#"<?xml version="1.0"?>
//! <MPD type="static" mediaPresentationDuration="PT20S">
//!  <Period>
//!   <AdaptationSet mimeType="video/mp4" codecs="avc1.64001f">
//!    <SegmentTemplate timescale="1000" duration="10000" startNumber="1"
//!      initialization="init-$RepresentationID$.mp4"
//!      media="seg-$RepresentationID$-$Number%03d$.m4s"/>
//!    <Representation id="v1" bandwidth="1500000" width="1280" height="720"/>
//!   </AdaptationSet>
//!  </Period>
//! </MPD>"#;
//! let base = Url::parse("https://cdn.example/dash/manifest.mpd").unwrap();
//! let parsed = parse_mpd(mpd, &base, &MpdOptions::default()).unwrap();
//! let f = &parsed.formats[0];
//! assert_eq!(f.format.format_id, "dash-v1");
//! assert!(f.is_fragmented());
//! // init segment + 2 media segments of 10 s
//! assert_eq!(f.fragments.len(), 3);
//! assert_eq!(f.fragments[1].url, "https://cdn.example/dash/seg-v1-001.m4s");
//! ```

use super::codecs::parse_codecs;
use super::{ByteRange, FormatExtra, MAX_SEGMENTS};
use crate::error::{Error, Result};
use crate::model::{Format, NO_CODEC};
use crate::url::Url;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use regex::Regex;
use std::rc::Rc;
use std::sync::OnceLock;

/// Deepest element nesting accepted (real MPDs stay under 8). Deeper
/// manifests are rejected with [`Error::Parse`] so the recursive consumers
/// cannot overflow the stack.
pub const MAX_DEPTH: usize = 64;
/// Most elements accepted in one manifest ([`MAX_SEGMENTS`]),
/// bounding the memory a hostile document can take.
pub const MAX_NODES: usize = MAX_SEGMENTS;

/// Knobs that decide how [`parse_mpd`] names the formats it produces.
///
/// Mirrors yt-dlp's `mpd_id` argument; extractors that pass another id to
/// yt-dlp pass the same here so `format_id`s match.
///
/// ```
/// use telluride::formats::mpd::MpdOptions;
/// assert_eq!(MpdOptions::default().mpd_id.as_deref(), Some("dash"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MpdOptions {
    /// Prefix of every `format_id` (`dash-video_1`). yt-dlp extractors pass
    /// `dash`.
    pub mpd_id: Option<String>,
}

/// `mpd_id` of `dash`.
impl Default for MpdOptions {
    fn default() -> Self {
        MpdOptions {
            mpd_id: Some("dash".into()),
        }
    }
}

/// One downloadable piece of a representation: an initialization segment or a
/// media segment, in playback order.
#[derive(Debug, Clone, PartialEq)]
pub struct MpdFragment {
    /// Absolute URL.
    pub url: String,
    /// Seconds, when the manifest says.
    pub duration: Option<f64>,
    /// Sub-range of the resource (`mediaRange`, `Initialization@range`).
    pub byte_range: Option<ByteRange>,
    /// The initialization segment (one per period, first in the list).
    pub is_init: bool,
}

/// Single-file representation indexed by a `sidx` box (`SegmentBase`): the
/// byte ranges a player needs to start random access. Telluride downloads the
/// file whole, so these are informational.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SegmentBaseInfo {
    /// `SegmentBase@indexRange` (the `sidx`).
    pub index_range: Option<ByteRange>,
    /// `Initialization@range` (the moov / init bytes).
    pub init_range: Option<ByteRange>,
}

/// A video or audio representation: the [`Format`] FrostWire reads plus the
/// fragment list the downloader needs. Produced by [`parse_mpd`].
#[derive(Debug, Clone, PartialEq)]
pub struct MpdFormat {
    /// What FrostWire reads. For fragmented media `url` is the manifest URL
    /// (as in yt-dlp, whose downloader reads `fragments`); for single-file
    /// media it is the file.
    pub format: Format,
    /// Sort and download hints (DRM flag, language, sample rate, ...).
    pub extra: FormatExtra,
    /// `Period@id`, or `period-N`.
    pub period_id: String,
    /// Resolved `BaseURL` fragments are relative to.
    pub fragment_base_url: Option<String>,
    /// Init segment followed by media segments; empty for single-file media.
    pub fragments: Vec<MpdFragment>,
    /// `SegmentBase` information for single-file media.
    pub segment_base: Option<SegmentBaseInfo>,
}

impl MpdFormat {
    /// True when downloading means fetching `fragments` one by one
    /// (protocol `http_dash_segments`), false for a single file at
    /// `format.url`.
    pub fn is_fragmented(&self) -> bool {
        self.format.protocol.as_deref() == Some("http_dash_segments")
    }
}

/// A text (subtitle) representation (`contentType="text"`, or a text MIME
/// type such as `application/ttml+xml`).
#[derive(Debug, Clone, PartialEq)]
pub struct MpdSubtitle {
    /// `lang`, `und` when absent.
    pub lang: String,
    /// `vtt`, `ttml`, `mp4`, ...
    pub ext: String,
    /// The file, or the manifest URL when `fragments` is non-empty.
    pub url: String,
    /// Fragments for segmented subtitles.
    pub fragments: Vec<MpdFragment>,
}

/// A parsed manifest, as returned by [`parse_mpd`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mpd {
    /// Video and audio representations, equal ones of different periods merged.
    pub formats: Vec<MpdFormat>,
    /// Text representations.
    pub subtitles: Vec<MpdSubtitle>,
    /// `type="dynamic"`: a live manifest that must be re-fetched.
    pub is_dynamic: bool,
    /// `mediaPresentationDuration` in seconds.
    pub duration: Option<f64>,
    /// Representations that were skipped and why.
    pub warnings: Vec<String>,
}

impl Mpd {
    /// The formats that are not DRM protected (no `ContentProtection`
    /// element on the representation or its adaptation set).
    pub fn usable(&self) -> impl Iterator<Item = &MpdFormat> {
        self.formats.iter().filter(|f| !f.extra.has_drm)
    }
}

// ---------------------------------------------------------------------------
// XML tree
// ---------------------------------------------------------------------------

/// A bounded, owned XML element: the manifest is read into this tree once so
/// the inheritance rules (child over parent) are simple lookups.
#[derive(Debug, Default)]
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.name == name)
    }
}

/// Attributes in a foreign namespace are invisible to yt-dlp's lookups,
/// except the two it names explicitly.
const FOREIGN_ATTRS: [&str; 2] = ["supplementalCodecs", "contentLength"];

fn node_from(e: &BytesStart<'_>) -> Node {
    let mut node = Node {
        name: e.local_name().into_inner().to_string(),
        ..Node::default()
    };
    for a in e.attributes().flatten() {
        let key = a.key.into_inner();
        let local = a.key.local_name().into_inner();
        if key != local && !FOREIGN_ATTRS.contains(&local) {
            continue;
        }
        let value = quick_xml::escape::unescape(&a.value)
            .map_or_else(|_| a.value.to_string(), |v| v.into_owned());
        node.attrs.push((local.to_string(), value));
    }
    node
}

fn push_entity(text: &mut String, name: &str, as_char: Option<char>) {
    if let Some(c) = as_char {
        text.push(c);
    } else if let Some(s) = quick_xml::escape::resolve_predefined_entity(name) {
        text.push_str(s);
    }
}

/// Reads the document into a [`Node`] tree, enforcing [`MAX_DEPTH`] and
/// [`MAX_NODES`] and rejecting malformed XML (unbalanced or unclosed tags, no
/// root) with [`Error::Parse`]. Only `BaseURL` text is retained.
fn parse_dom(text: &str) -> Result<Node> {
    let bad = |what: &str| Error::Parse(format!("invalid MPD XML: {what}"));
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Node> = Vec::new();
    let mut root: Option<Node> = None;
    let mut nodes = 0usize;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| bad(&crate::util::truncate_for_log(&e.to_string(), 120)))?;
        match event {
            Event::Eof => break,
            Event::Start(e) => {
                nodes += 1;
                if stack.len() >= MAX_DEPTH {
                    return Err(bad("elements nested too deeply"));
                }
                if nodes > MAX_NODES {
                    return Err(bad("too many elements"));
                }
                stack.push(node_from(&e));
            }
            Event::Empty(e) => {
                nodes += 1;
                if nodes > MAX_NODES {
                    return Err(bad("too many elements"));
                }
                attach(&mut stack, &mut root, node_from(&e))?;
            }
            Event::End(_) => {
                let done = stack.pop().ok_or_else(|| bad("unbalanced end tag"))?;
                attach(&mut stack, &mut root, done)?;
            }
            Event::Text(t) => collect_text(&mut stack, &t.xml10_content()),
            Event::CData(c) => collect_text(&mut stack, &c.xml10_content()),
            Event::GeneralRef(r) => {
                let c = r.resolve_char_ref().ok().flatten();
                if let Some(top) = stack.last_mut().filter(|n| n.name == "BaseURL") {
                    push_entity(&mut top.text, &r, c);
                }
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(bad("unclosed element"));
    }
    root.ok_or_else(|| bad("no root element"))
}

/// Only `BaseURL` text matters; collecting nothing else keeps big manifests
/// from copying whitespace between thousands of elements.
fn collect_text(stack: &mut [Node], text: &str) {
    if let Some(top) = stack.last_mut().filter(|n| n.name == "BaseURL") {
        top.text.push_str(text);
    }
}

fn attach(stack: &mut [Node], root: &mut Option<Node>, node: Node) -> Result<()> {
    match stack.last_mut() {
        Some(parent) => parent.children.push(node),
        None if root.is_none() => *root = Some(node),
        None => {
            return Err(Error::Parse(
                "invalid MPD XML: several root elements".into(),
            ))
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Small parsers
// ---------------------------------------------------------------------------

/// ISO 8601 durations as used by DASH (`PT1H2M3.5S`, `P1DT12H`) plus a bare
/// number of seconds. Years and months count 365 and 30 days. `None` for
/// anything else or a non-finite result.
///
/// ```
/// use telluride::formats::mpd::parse_iso_duration;
/// assert_eq!(parse_iso_duration("PT0H10M54.00S"), Some(654.0));
/// assert_eq!(parse_iso_duration("P1DT1S"), Some(86401.0));
/// assert_eq!(parse_iso_duration("soon"), None);
/// ```
pub fn parse_iso_duration(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Ok(v) = s.parse::<f64>() {
        return Some(v).filter(|v| v.is_finite() && *v >= 0.0);
    }
    let rest = s.strip_prefix('P').or_else(|| s.strip_prefix('p'))?;
    let (date, time) = match rest.split_once(['T', 't']) {
        Some((d, t)) => (d, t),
        None => (rest, ""),
    };
    let mut total = 0.0;
    total += designators(
        date,
        &[
            ('Y', 365.0 * 86400.0),
            ('M', 30.0 * 86400.0),
            ('W', 7.0 * 86400.0),
            ('D', 86400.0),
        ],
    )?;
    total += designators(time, &[('H', 3600.0), ('M', 60.0), ('S', 1.0)])?;
    Some(total).filter(|v| v.is_finite())
}

/// Sums `<number><designator>` groups in the given order.
fn designators(s: &str, units: &[(char, f64)]) -> Option<f64> {
    let mut total = 0.0;
    let mut num = String::new();
    let mut next_unit = 0;
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let pos = units
            .iter()
            .skip(next_unit)
            .position(|(u, _)| *u == c.to_ascii_uppercase())?;
        next_unit += pos + 1;
        total += num.parse::<f64>().ok()? * units[next_unit - 1].1;
        num.clear();
    }
    num.is_empty().then_some(total)
}

/// An attribute parsed as a number; `None` if absent or malformed.
fn int_attr<T: std::str::FromStr>(node: &Node, key: &str) -> Option<T> {
    node.attr(key).and_then(|v| v.trim().parse().ok())
}

/// `frameRate` is an integer or a ratio (`30000/1001`).
fn parse_frame_rate(s: &str) -> Option<f64> {
    let s = s.trim();
    let v = match s.split_once('/') {
        Some((n, d)) => {
            let (n, d): (f64, f64) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
            if d == 0.0 {
                return None;
            }
            n / d
        }
        None => s.parse().ok()?,
    };
    Some(v).filter(|v| v.is_finite() && *v >= 0.0)
}

/// `first-last` (inclusive) as a [`ByteRange`].
fn parse_range(s: &str) -> Option<ByteRange> {
    let (a, b) = s.trim().split_once('-')?;
    let (first, last): (u64, u64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    let length = last.checked_sub(first)?.checked_add(1)?;
    Some(ByteRange {
        offset: first,
        length,
    })
}

/// Whether a reference carries an `http(s)://` scheme.
fn is_http(s: &str) -> bool {
    let head = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    head.starts_with("http://") || head.starts_with("https://")
}

/// yt-dlp's `MIMETYPE2EXT` table: exact MIME types with a non-obvious
/// extension; everything else uses the subtype.
const MIME_MAP: &[(&str, &str)] = &[
    ("3gpp", "3gp"),
    ("mp2t", "ts"),
    ("mp4", "mp4"),
    ("mpeg", "mpeg"),
    ("mpegurl", "m3u8"),
    ("quicktime", "mov"),
    ("webm", "webm"),
    ("vp9", "vp9"),
    ("video/ogg", "ogv"),
    ("x-flv", "flv"),
    ("x-m4v", "m4v"),
    ("x-matroska", "mkv"),
    ("x-mng", "mng"),
    ("x-mp4-fragmented", "mp4"),
    ("x-ms-asf", "asf"),
    ("x-ms-wmv", "wmv"),
    ("x-msvideo", "avi"),
    ("vnd.dlna.mpeg-tts", "mpeg"),
    ("dash+xml", "mpd"),
    ("f4m+xml", "f4m"),
    ("hds+xml", "f4m"),
    ("vnd.apple.mpegurl", "m3u8"),
    ("vnd.ms-sstr+xml", "ism"),
    ("x-mpegurl", "m3u8"),
    ("audio/mp4", "m4a"),
    ("audio/mpeg", "mp3"),
    ("audio/webm", "webm"),
    ("audio/x-matroska", "mka"),
    ("audio/x-mpegurl", "m3u"),
    ("aacp", "aac"),
    ("flac", "flac"),
    ("midi", "mid"),
    ("ogg", "ogg"),
    ("wav", "wav"),
    ("wave", "wav"),
    ("x-aac", "aac"),
    ("x-flac", "flac"),
    ("x-m4a", "m4a"),
    ("x-realaudio", "ra"),
    ("x-wav", "wav"),
    ("avif", "avif"),
    ("bmp", "bmp"),
    ("gif", "gif"),
    ("jpeg", "jpg"),
    ("png", "png"),
    ("svg+xml", "svg"),
    ("tiff", "tif"),
    ("vnd.wap.wbmp", "wbmp"),
    ("webp", "webp"),
    ("x-icon", "ico"),
    ("x-jng", "jng"),
    ("x-ms-bmp", "bmp"),
    ("filmstrip+json", "fs"),
    ("smptett+xml", "tt"),
    ("ttaf+xml", "dfxp"),
    ("ttml+xml", "ttml"),
    ("x-ms-sami", "sami"),
    ("x-subrip", "srt"),
    ("x-srt", "srt"),
    ("gzip", "gz"),
    ("json", "json"),
    ("xml", "xml"),
    ("zip", "zip"),
];

/// yt-dlp's `mimetype2ext`: the file extension for a MIME type (parameters
/// such as `; codecs=` are ignored; a subtype's `+` becomes `.`).
///
/// ```
/// use telluride::formats::mpd::mimetype2ext;
/// assert_eq!(mimetype2ext("audio/mp4"), "m4a");
/// assert_eq!(mimetype2ext("video/mp4; codecs=avc1"), "mp4");
/// assert_eq!(mimetype2ext("application/ttml+xml"), "ttml");
/// ```
pub fn mimetype2ext(mime: &str) -> String {
    let mimetype = mime.split(';').next().unwrap_or("").trim().to_lowercase();
    let subtype = mimetype.rsplit('/').next().unwrap_or("");
    let last = subtype.rsplit('+').next().unwrap_or("");
    for key in [mimetype.as_str(), subtype, last] {
        if let Some((_, ext)) = MIME_MAP.iter().find(|(k, _)| *k == key) {
            return (*ext).to_string();
        }
    }
    subtype.replace('+', ".")
}

// ---------------------------------------------------------------------------
// Segment templates
// ---------------------------------------------------------------------------

/// Matches `$Number$`, `$Bandwidth$`, `$Time$` with an optional printf width
/// (`$Number%05d$`). `$RepresentationID$` is substituted beforehand and `$$`
/// is an escaped dollar (ISO/IEC 23009-1 section 5.3.9.4.4).
fn template_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\$(Number|Bandwidth|Time)(?:%([^$]+))?\$").expect("constant regex is valid")
    })
}

/// A parsed `$...$` template: literal text and identifiers with printf-style
/// formats.
#[derive(Debug, Clone, PartialEq)]
struct Template {
    parts: Vec<Piece>,
}

/// One part of a template: literal text or a substituted value.
#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Text(String),
    Value(Ident, Spec),
}

/// The identifiers a segment template may substitute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ident {
    Number,
    Bandwidth,
    Time,
}

/// `%0Nd`-style conversion: flags, width, precision, conversion letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spec {
    zero: bool,
    left: bool,
    plus: bool,
    space: bool,
    width: usize,
    precision: usize,
    conv: char,
}

impl Spec {
    const DEFAULT: Spec = Spec {
        zero: false,
        left: false,
        plus: false,
        space: false,
        width: 0,
        precision: 0,
        conv: 'd',
    };

    /// Python `%` formatting for the integer conversions.
    fn parse(s: &str) -> Option<Spec> {
        let mut spec = Spec::DEFAULT;
        let mut chars = s.chars().peekable();
        while let Some(&c) = chars.peek() {
            match c {
                '0' => spec.zero = true,
                '-' => spec.left = true,
                '+' => spec.plus = true,
                ' ' => spec.space = true,
                '#' => {}
                _ => break,
            }
            chars.next();
        }
        spec.width = take_number(&mut chars)?;
        if chars.peek() == Some(&'.') {
            chars.next();
            spec.precision = take_number(&mut chars)?;
        }
        spec.conv = chars.next().filter(|c| "diuxXo".contains(*c))?;
        chars.next().is_none().then_some(spec)
    }

    fn render(&self, v: i64) -> String {
        let magnitude = v.unsigned_abs();
        let mut digits = match self.conv {
            'x' => format!("{magnitude:x}"),
            'X' => format!("{magnitude:X}"),
            'o' => format!("{magnitude:o}"),
            _ => magnitude.to_string(),
        };
        while digits.len() < self.precision {
            digits.insert(0, '0');
        }
        let sign = if v < 0 {
            "-"
        } else if self.plus {
            "+"
        } else if self.space {
            " "
        } else {
            ""
        };
        let len = sign.len() + digits.len();
        if len >= self.width {
            return format!("{sign}{digits}");
        }
        let pad = self.width - len;
        if self.left {
            format!("{sign}{digits}{}", " ".repeat(pad))
        } else if self.zero {
            format!("{sign}{}{digits}", "0".repeat(pad))
        } else {
            format!("{}{sign}{digits}", " ".repeat(pad))
        }
    }
}

fn take_number(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<usize> {
    let mut n: usize = 0;
    let mut seen = false;
    while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
        n = n.checked_mul(10)?.checked_add(d as usize)?;
        if n > 1024 {
            return None;
        }
        seen = true;
        chars.next();
    }
    Some(if seen { n } else { 0 })
}

impl Template {
    /// yt-dlp's `prepare_template`: `$RepresentationID$` is substituted
    /// first; `$$` is a literal dollar; unknown `$X$` stay as written.
    /// `None` when a format spec is not a supported integer conversion.
    fn parse(tmpl: &str, representation_id: Option<&str>) -> Option<Template> {
        let tmpl = match representation_id {
            Some(id) => tmpl.replace("$RepresentationID$", id),
            None => tmpl.to_string(),
        };
        let mut parts = Vec::new();
        let mut last = 0;
        for m in template_re().captures_iter(&tmpl) {
            let whole = m.get(0)?;
            if whole.start() > last {
                parts.push(Piece::Text(tmpl[last..whole.start()].replace("$$", "$")));
            }
            let ident = match &m[1] {
                "Number" => Ident::Number,
                "Bandwidth" => Ident::Bandwidth,
                _ => Ident::Time,
            };
            let spec = match m.get(2) {
                Some(s) => Spec::parse(s.as_str())?,
                None => Spec::DEFAULT,
            };
            parts.push(Piece::Value(ident, spec));
            last = whole.end();
        }
        if last < tmpl.len() {
            parts.push(Piece::Text(tmpl[last..].replace("$$", "$")));
        }
        Some(Template { parts })
    }

    fn uses(&self, id: Ident) -> bool {
        self.parts
            .iter()
            .any(|p| matches!(p, Piece::Value(i, _) if *i == id))
    }

    fn render(&self, number: i64, bandwidth: i64, time: i64) -> String {
        let mut out = String::new();
        for p in &self.parts {
            match p {
                Piece::Text(t) => out.push_str(t),
                Piece::Value(Ident::Number, s) => out.push_str(&s.render(number)),
                Piece::Value(Ident::Bandwidth, s) => out.push_str(&s.render(bandwidth)),
                Piece::Value(Ident::Time, s) => out.push_str(&s.render(time)),
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Multi-segment info (inherited Period -> AdaptationSet -> Representation)
// ---------------------------------------------------------------------------

/// One `S` element of a `SegmentTimeline`: start `t` (ticks), duration `d`
/// (ticks) and `r` extra repeats (`-1`: until the period ends).
#[derive(Debug, Clone, Copy)]
struct TimelineEntry {
    t: i64,
    d: i64,
    r: i64,
}

/// One `SegmentURL` of a `SegmentList`.
#[derive(Debug, Clone, PartialEq)]
struct SegUrl {
    media: Option<String>,
    range: Option<ByteRange>,
}

/// yt-dlp's "multi-segment info": the segment description in force at one
/// level of the tree. Each level starts from its parent's value
/// ([`MsInfo::extend_from`]) and overrides what it declares itself;
/// `timeline` and `segment_urls` are shared (`Rc`) because every
/// representation of a set reads the same list.
#[derive(Debug, Clone)]
struct MsInfo {
    start_number: i64,
    timescale: i64,
    timeline: Option<Rc<Vec<TimelineEntry>>>,
    segment_duration: Option<f64>,
    initialization_url: Option<String>,
    initialization_range: Option<ByteRange>,
    segment_urls: Option<Rc<Vec<SegUrl>>>,
    media: Option<String>,
    initialization: Option<String>,
}

impl MsInfo {
    fn root() -> MsInfo {
        MsInfo {
            start_number: 1,
            timescale: 1,
            timeline: None,
            segment_duration: None,
            initialization_url: None,
            initialization_range: None,
            segment_urls: None,
            media: None,
            initialization: None,
        }
    }

    fn extract_common(&mut self, source: &Node) {
        if let Some(entries) = source.child("SegmentTimeline").map(timeline_entries) {
            if !entries.is_empty() {
                self.timeline = Some(Rc::new(entries));
            }
        }
        if source.attr("startNumber").is_some_and(|v| !v.is_empty()) {
            if let Some(n) = int_attr(source, "startNumber") {
                self.start_number = n;
            }
        }
        if source.attr("timescale").is_some_and(|v| !v.is_empty()) {
            if let Some(n) = int_attr(source, "timescale") {
                self.timescale = n;
            }
        }
        if let Some(d) = source
            .attr("duration")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d != 0.0)
        {
            self.segment_duration = Some(d);
        }
    }

    fn extract_initialization(&mut self, source: &Node) {
        if let Some(init) = source.child("Initialization") {
            if let Some(u) = init.attr("sourceURL") {
                self.initialization_url = Some(u.to_string());
            }
            self.initialization_range = init.attr("range").and_then(parse_range);
        }
    }

    /// yt-dlp's `extract_multisegment_info`.
    fn extend_from(&self, element: &Node) -> MsInfo {
        let mut ms = self.clone();
        if let Some(list) = element.child("SegmentList") {
            ms.extract_common(list);
            ms.extract_initialization(list);
            let urls: Vec<SegUrl> = list
                .children_named("SegmentURL")
                .map(|s| SegUrl {
                    media: s.attr("media").map(str::to_string),
                    range: s.attr("mediaRange").and_then(parse_range),
                })
                .collect();
            if !urls.is_empty() {
                ms.segment_urls = Some(Rc::new(urls));
            }
        } else if let Some(t) = element.child("SegmentTemplate") {
            ms.extract_common(t);
            if let Some(m) = t.attr("media").filter(|m| !m.is_empty()) {
                ms.media = Some(m.to_string());
            }
            match t.attr("initialization").filter(|i| !i.is_empty()) {
                Some(i) => ms.initialization = Some(i.to_string()),
                None => ms.extract_initialization(t),
            }
        }
        ms
    }
}

/// Reads the `S` children of a `SegmentTimeline`. An entry without a numeric
/// `d` is skipped; `t` defaults to 0 and `r` to 0 (no repeats).
fn timeline_entries(timeline: &Node) -> Vec<TimelineEntry> {
    timeline
        .children_named("S")
        .filter_map(|s| {
            let d: i64 = int_attr(s, "d")?;
            Some(TimelineEntry {
                t: int_attr(s, "t").unwrap_or(0),
                d,
                r: int_attr(s, "r").unwrap_or(0),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Parse context shared down the Period/AdaptationSet/Representation walk:
/// naming options, the manifest's own URL and directory, and the remaining
/// segment `budget` (see [`MAX_SEGMENTS`]), plus collected warnings.
struct Cx<'a> {
    opts: &'a MpdOptions,
    manifest_url: String,
    /// The manifest's directory, the base for relative `BaseURL`s.
    dir: Url,
    mpd_duration: Option<f64>,
    budget: usize,
    warnings: Vec<String>,
}

/// What one `Representation` turned into.
enum Produced {
    Format(Box<MpdFormat>),
    Subtitle(MpdSubtitle),
}

/// Parses a DASH manifest.
///
/// `base` is the URL the manifest was fetched from; relative `BaseURL`s and
/// segment paths resolve against its directory.
///
/// Every video and audio `Representation` becomes an [`MpdFormat`] with id
/// `<mpd_id>-<representation id>` (the content type name when the
/// representation has no `id`). Representations with a `ContentProtection`
/// element are returned but flagged (see [`Mpd::usable`]);
/// representations with an unusable attribute (non-numeric `bandwidth`, a
/// template with an unsupported format, an unresolvable URL) are skipped and
/// named in [`Mpd::warnings`]. Representations identical across periods are
/// merged so ad breaks and chapters become one continuous download.
/// Subtitle sets land in [`Mpd::subtitles`].
/// # Errors
/// [`Error::Parse`] for malformed XML, a root element other than `MPD`,
/// nesting deeper than [`MAX_DEPTH`], more than [`MAX_NODES`] elements, or
/// more than [`MAX_SEGMENTS`] segments in total.
///
/// # Examples
///
/// A manifest that is not DASH is a typed error, never a panic:
///
/// ```
/// use telluride::formats::mpd::{parse_mpd, MpdOptions};
/// use telluride::url::Url;
/// let base = Url::parse("https://cdn.example/m.mpd").unwrap();
/// assert!(parse_mpd("<html/>", &base, &MpdOptions::default()).is_err());
/// assert!(parse_mpd("not xml", &base, &MpdOptions::default()).is_err());
/// ```
pub fn parse_mpd(text: &str, base: &Url, opts: &MpdOptions) -> Result<Mpd> {
    let root = parse_dom(text.trim_start_matches('\u{feff}').trim_start())?;
    if root.name != "MPD" {
        return Err(Error::Parse("XML document is not a DASH MPD".into()));
    }
    let dir = base
        .join("./")
        .map_err(|_| Error::Parse("manifest URL has no directory".into()))?;
    let mut cx = Cx {
        opts,
        manifest_url: base.to_string(),
        dir,
        mpd_duration: root
            .attr("mediaPresentationDuration")
            .and_then(parse_iso_duration),
        budget: MAX_SEGMENTS,
        warnings: Vec::new(),
    };
    let mut merged = Merger {
        formats: Vec::new(),
        index: std::collections::HashMap::new(),
        subtitles: Vec::new(),
    };
    for (idx, period) in root.children_named("Period").enumerate() {
        for produced in cx.period(&root, period, idx)? {
            match produced {
                Produced::Format(f) => merged.add(*f),
                Produced::Subtitle(s) => merged.subtitles.push(s),
            }
        }
    }
    Ok(Mpd {
        formats: merged.formats,
        subtitles: merged.subtitles,
        is_dynamic: root.attr("type") == Some("dynamic"),
        duration: cx.mpd_duration,
        warnings: cx.warnings,
    })
}

/// yt-dlp's `_merge_mpd_periods`: a representation that is identical in a
/// later period (same URL base, codecs, bitrate, ...) continues the earlier
/// one, so its fragments are appended.
///
/// Keyed by the identity fields; `index` maps a key to its slot in `formats`.
struct Merger {
    formats: Vec<MpdFormat>,
    index: std::collections::HashMap<String, usize>,
    subtitles: Vec<MpdSubtitle>,
}

impl Merger {
    /// Adds a format, or appends its fragments to the identical earlier one.
    fn add(&mut self, f: MpdFormat) {
        let mut shape = f.format.clone();
        shape.format_id.clear();
        let key = format!(
            "{shape:?}{:?}{:?}{:?}",
            f.extra, f.fragment_base_url, f.segment_base
        );
        match self.index.get(&key) {
            Some(&i) => self.formats[i].fragments.extend(f.fragments),
            None => {
                self.index.insert(key, self.formats.len());
                self.formats.push(f);
            }
        }
    }
}

/// The trimmed text of an element, `None` when absent or blank.
fn text_of(node: Option<&Node>) -> Option<String> {
    node.map(|n| n.text.trim().to_string())
        .filter(|t| !t.is_empty())
}

impl Cx<'_> {
    /// Walks one `Period`: resolves its `BaseURL` and duration and turns every
    /// `Representation` of every `AdaptationSet` into formats or subtitles.
    fn period(&mut self, mpd: &Node, period: &Node, idx: usize) -> Result<Vec<Produced>> {
        let period_id = period
            .attr("id")
            .map_or_else(|| format!("period-{idx}"), str::to_string);
        let mut period_duration = period
            .attr("duration")
            .and_then(parse_iso_duration)
            .filter(|d| *d != 0.0)
            .or(self.mpd_duration);
        let period_ms = MsInfo::root().extend_from(period);
        let mut out = Vec::new();
        for aset in period.children_named("AdaptationSet") {
            let aset_ms = period_ms.extend_from(aset);
            for rep in aset.children_named("Representation") {
                let scope = Scope {
                    mpd,
                    period,
                    aset,
                    rep,
                    period_id: &period_id,
                };
                if let Some(p) = self.representation(&scope, &aset_ms, &mut period_duration)? {
                    out.push(p);
                }
            }
        }
        Ok(out)
    }

    /// Records a warning and drops one representation (`Ok(None)`).
    fn skip(&mut self, rep: &Node, why: &str) -> Result<Option<Produced>> {
        let id = rep.attr("id").unwrap_or("?");
        self.warnings
            .push(format!("skipped representation {id}: {why}"));
        Ok(None)
    }

    /// The `BaseURL` chain as yt-dlp builds it (representation first,
    /// prepended up to the first absolute one), resolved against the
    /// manifest directory.
    fn base_url(&self, s: &Scope<'_>) -> Option<Url> {
        let mut chain = String::new();
        for el in [s.rep, s.aset, s.period, s.mpd] {
            if let Some(t) = text_of(el.child("BaseURL")) {
                chain = format!("{t}{chain}");
                if is_http(&chain) {
                    break;
                }
            }
        }
        if is_http(&chain) {
            Url::parse(&chain).ok()
        } else {
            self.dir.join(&chain).ok()
        }
    }

    /// Builds the format (or subtitle) of one `Representation`.
    fn representation(
        &mut self,
        s: &Scope<'_>,
        aset_ms: &MsInfo,
        period_duration: &mut Option<f64>,
    ) -> Result<Option<Produced>> {
        let attr = |k: &str| s.rep.attr(k).or_else(|| s.aset.attr(k));
        let mime = attr("mimeType").unwrap_or("");
        let codec_str = attr("codecs").unwrap_or("");
        let codecs = if mime == "application/x-rawcc" {
            None
        } else {
            parse_codecs(codec_str)
        };
        let Some(content_type) = content_type(attr("contentType"), mime, codecs.as_ref()) else {
            return self.skip(s.rep, "unknown MIME type");
        };
        let Some(base_url) = self.base_url(s) else {
            return self.skip(s.rep, "unusable BaseURL");
        };
        let rep_id = attr("id").map(str::to_string);
        let bandwidth: Option<i64> = attr("bandwidth").and_then(|v| v.trim().parse().ok());
        let ext = if mime.is_empty() {
            if content_type == ContentType::Audio {
                "m4a"
            } else {
                "mp4"
            }
            .to_string()
        } else {
            mimetype2ext(mime)
        };
        let mut format_id = rep_id.clone().unwrap_or_else(|| content_type.name().into());
        if let Some(prefix) = &self.opts.mpd_id {
            format_id = format!("{prefix}-{format_id}");
        }
        let ms = aset_ms.extend_from(s.rep);
        let plan = match self.plan_fragments(
            &ms,
            rep_id.as_deref(),
            bandwidth,
            &base_url,
            *period_duration,
        )? {
            Ok(p) => p,
            Err(why) => return self.skip(s.rep, &why),
        };
        let mut format = Format::new(format_id, base_url.to_string(), ext.clone());
        let mut extra = FormatExtra {
            manifest_url: Some(self.manifest_url.clone()),
            has_drm: s.aset.child("ContentProtection").is_some()
                || s.rep.child("ContentProtection").is_some(),
            ..FormatExtra::default()
        };
        if let Some(rate) = bandwidth {
            format.tbr = Some(rate as f64 / 1000.0);
        }
        format.filesize = s
            .rep
            .child("BaseURL")
            .and_then(|b| int_attr::<u64>(b, "contentLength"));
        let fragmented = plan.fragments.is_some();
        if fragmented {
            format.url.clone_from(&self.manifest_url);
        }
        format.protocol = Some(if fragmented {
            "http_dash_segments".to_string()
        } else {
            base_url.scheme.clone()
        });
        let mut fragments = plan.fragments.unwrap_or_default();
        if fragmented && period_duration.is_none_or(|d| d == 0.0) {
            *period_duration = sum_durations(&fragments);
        }
        self.budget = self.budget.saturating_sub(fragments.len());
        if content_type == ContentType::Text {
            return Ok(Some(Produced::Subtitle(MpdSubtitle {
                lang: attr("lang").unwrap_or("und").to_string(),
                ext,
                url: if fragmented {
                    self.manifest_url.clone()
                } else {
                    base_url.to_string()
                },
                fragments: std::mem::take(&mut fragments),
            })));
        }
        fill_media_format(
            &mut format,
            &mut extra,
            &content_type,
            codecs,
            media_attrs(&attr),
        );
        let segment_base = (!fragmented).then(|| segment_base_info(s)).flatten();
        Ok(Some(Produced::Format(Box::new(MpdFormat {
            format,
            extra,
            period_id: s.period_id.to_string(),
            fragment_base_url: fragmented.then(|| base_url.to_string()),
            fragments,
            segment_base,
        }))))
    }
}

/// The four enclosing elements of the representation being processed, for
/// attribute lookups that fall back from Representation to AdaptationSet to
/// Period to MPD.
struct Scope<'a> {
    mpd: &'a Node,
    period: &'a Node,
    aset: &'a Node,
    rep: &'a Node,
    period_id: &'a str,
}

/// Attributes that only matter for video and audio formats.
struct MediaAttrs<'a> {
    width: Option<&'a str>,
    height: Option<&'a str>,
    asr: Option<&'a str>,
    frame_rate: Option<&'a str>,
    lang: Option<&'a str>,
    supplemental: Option<&'a str>,
}

fn media_attrs<'a>(attr: &impl Fn(&str) -> Option<&'a str>) -> MediaAttrs<'a> {
    MediaAttrs {
        width: attr("width"),
        height: attr("height"),
        asr: attr("audioSamplingRate"),
        frame_rate: attr("frameRate"),
        lang: attr("lang"),
        supplemental: attr("supplementalCodecs"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// The kind of an adaptation set, decided by [`content_type`].
enum ContentType {
    Video,
    Audio,
    Text,
}

impl ContentType {
    fn name(self) -> &'static str {
        match self {
            ContentType::Video => "video",
            ContentType::Audio => "audio",
            ContentType::Text => "text",
        }
    }
}

/// `contentType`, else the MIME type's top-level type, else guessed from the
/// codecs; images and unknown types give `None`.
fn content_type(
    declared: Option<&str>,
    mime: &str,
    codecs: Option<&super::codecs::Codecs>,
) -> Option<ContentType> {
    let top = declared.unwrap_or_else(|| mime.split('/').next().unwrap_or(""));
    match top {
        "video" => return Some(ContentType::Video),
        "audio" => return Some(ContentType::Audio),
        "text" => return Some(ContentType::Text),
        _ => {}
    }
    if matches!(mime, "image/avif" | "image/jpeg") {
        return None;
    }
    if let Some(c) = codecs {
        if c.vcodec != NO_CODEC {
            return Some(ContentType::Video);
        }
        if c.acodec != NO_CODEC {
            return Some(ContentType::Audio);
        }
        if c.scodec.is_some() {
            return Some(ContentType::Text);
        }
    }
    matches!(
        mimetype2ext(mime).as_str(),
        "tt" | "dfxp" | "ttml" | "xml" | "json"
    )
    .then_some(ContentType::Text)
}

/// Total seconds of the fragments, `None` when no fragment has a duration.
fn sum_durations(fragments: &[MpdFragment]) -> Option<f64> {
    if fragments.is_empty() || fragments.iter().any(|f| f.is_init) {
        return None;
    }
    let mut total = 0.0;
    for f in fragments {
        total += f.duration?;
    }
    Some(total).filter(|t| *t != 0.0)
}

/// Fills codecs, size, frame rate, bitrate and extension of a video or audio
/// [`Format`] from the representation's attributes.
fn fill_media_format(
    format: &mut Format,
    extra: &mut FormatExtra,
    content_type: &ContentType,
    codecs: Option<super::codecs::Codecs>,
    a: MediaAttrs<'_>,
) {
    let parse_u32 = |v: Option<&str>| v.and_then(|v| v.trim().parse::<u32>().ok());
    format.width = parse_u32(a.width);
    format.height = parse_u32(a.height);
    format.fps = a.frame_rate.and_then(parse_frame_rate);
    extra.asr = parse_u32(a.asr);
    extra.language = a
        .lang
        .filter(|l| !matches!(*l, "mul" | "und" | "zxx" | "mis"))
        .map(str::to_string);
    let note = format!("DASH {}", content_type.name());
    format.format_note = Some(match a.supplemental {
        Some(sc) if !sc.is_empty() => format!("{note}, {sc}"),
        _ => note,
    });
    extra.container = Some(format!("{}_dash", format.ext));
    match codecs {
        Some(c) => {
            format.vcodec = c.vcodec;
            format.acodec = c.acodec;
            extra.dynamic_range = c.dynamic_range;
        }
        // Declared type is all we know: audio-only is not video.
        None if *content_type == ContentType::Audio => format.vcodec = NO_CODEC.into(),
        None => format.acodec = NO_CODEC.into(),
    }
}

/// `SegmentBase` ranges (`indexRange`, `Initialization@range`), when present.
fn segment_base_info(s: &Scope<'_>) -> Option<SegmentBaseInfo> {
    let sb = [s.rep, s.aset, s.period]
        .into_iter()
        .find_map(|el| el.child("SegmentBase"))?;
    Some(SegmentBaseInfo {
        index_range: sb.attr("indexRange").and_then(parse_range),
        init_range: sb
            .child("Initialization")
            .and_then(|i| i.attr("range"))
            .and_then(parse_range),
    })
}

/// `scheme://host[:port]/dir/` of `base`: what a plain relative path is
/// appended to.
fn directory_prefix(base: &Url) -> String {
    let mut out = format!("{}://{}", base.scheme, base.host);
    if let Some(port) = base.port {
        out.push_str(&format!(":{port}"));
    }
    let dir = base.path.rfind('/').map_or("/", |i| &base.path[..=i]);
    out.push_str(dir);
    out
}

/// A reference that joins by plain concatenation: relative path with no
/// scheme, no leading slash and no `.`/`..` segments.
fn is_plain_relative(r: &str) -> bool {
    let path = r.split(['?', '#']).next().unwrap_or("");
    !r.is_empty()
        && !r.starts_with(['/', '?', '#', '\\'])
        && !path.contains(':')
        && !path.split('/').any(|seg| seg == "." || seg == "..")
        && !r.contains(|c: char| c.is_whitespace() || c.is_control())
}

/// The fragments of one representation, or `None` for unfragmented media.
///
/// `None` fragments with an `Ok` plan means the representation is a single
/// file addressed by its `BaseURL`.
struct Plan {
    fragments: Option<Vec<MpdFragment>>,
}

impl Cx<'_> {
    /// yt-dlp's fragment construction. The outer `Result` is a hard error
    /// (segment cap); the inner `Err` is a reason to skip this
    /// representation.
    fn plan_fragments(
        &mut self,
        ms: &MsInfo,
        rep_id: Option<&str>,
        bandwidth: Option<i64>,
        base_url: &Url,
        period_duration: Option<f64>,
    ) -> Result<std::result::Result<Plan, String>> {
        let bw = bandwidth.unwrap_or(0);
        let directory = directory_prefix(base_url);
        let resolve = |location: &str| -> Option<String> {
            if is_http(location) {
                Some(location.to_string())
            } else if is_plain_relative(location) {
                // The common case, thousands of times per manifest: no
                // dot segments or scheme, so resolving is concatenation.
                Some(format!("{directory}{location}"))
            } else {
                base_url.join(location).ok().map(|u| u.to_string())
            }
        };
        let mut init: Option<MpdFragment> = None;
        let init_url = match &ms.initialization {
            Some(t) => match Template::parse(t, rep_id) {
                Some(t) if t.uses(Ident::Bandwidth) && bandwidth.is_none() => {
                    return Ok(Err("initialization needs a bandwidth".into()))
                }
                Some(t) => Some(t.render(0, bw, 0)),
                None => return Ok(Err("unsupported initialization template".into())),
            },
            None => ms.initialization_url.clone(),
        };
        if let Some(u) = init_url {
            let Some(url) = resolve(&u) else {
                return Ok(Err("unresolvable initialization URL".into()));
            };
            init = Some(MpdFragment {
                url,
                duration: None,
                byte_range: ms.initialization_range,
                is_init: true,
            });
        }
        let media = match self.media_fragments(
            ms,
            rep_id,
            bandwidth,
            base_url,
            period_duration,
            &resolve,
        )? {
            Ok(m) => m,
            Err(why) => return Ok(Err(why)),
        };
        let fragments = media.map(|m| init.into_iter().chain(m).collect());
        Ok(Ok(Plan { fragments }))
    }

    /// Spends `n` segments of the manifest-wide budget, failing the whole
    /// parse with [`Error::Parse`] when it is exhausted.
    fn take_budget(&mut self, n: u64) -> Result<usize> {
        let n = usize::try_from(n).unwrap_or(usize::MAX);
        if n > self.budget {
            return Err(Error::Parse(format!(
                "manifest expands to more than {MAX_SEGMENTS} segments"
            )));
        }
        Ok(n)
    }

    #[allow(clippy::type_complexity)]
    /// Fragments of a `SegmentList` or a plain `SegmentTemplate` with a fixed
    /// `duration` (number-addressed segments sized from the period).
    fn media_fragments(
        &mut self,
        ms: &MsInfo,
        rep_id: Option<&str>,
        bandwidth: Option<i64>,
        base_url: &Url,
        period_duration: Option<f64>,
        resolve: &dyn Fn(&str) -> Option<String>,
    ) -> Result<std::result::Result<Option<Vec<MpdFragment>>, String>> {
        if ms.timescale <= 0 {
            return Ok(Err("timescale must be positive".into()));
        }
        let timescale = ms.timescale as f64;
        if let (None, Some(media)) = (&ms.segment_urls, &ms.media) {
            let Some(tmpl) = Template::parse(media, rep_id) else {
                return Ok(Err("unsupported media template".into()));
            };
            if tmpl.uses(Ident::Bandwidth) && bandwidth.is_none() {
                return Ok(Err("media template needs a bandwidth".into()));
            }
            return self.template_fragments(
                ms,
                &tmpl,
                bandwidth.unwrap_or(0),
                period_duration,
                resolve,
            );
        }
        let Some(urls) = &ms.segment_urls else {
            return Ok(Ok(None));
        };
        let seg_duration = ms.segment_duration.map(|d| d / timescale);
        let location = |u: &SegUrl| -> Option<(String, Option<ByteRange>)> {
            let url = match &u.media {
                Some(m) => resolve(m)?,
                None => base_url.to_string(),
            };
            Some((url, u.range))
        };
        let mut out = Vec::new();
        if let Some(timeline) = &ms.timeline {
            let mut index = 0usize;
            'entries: for e in timeline.iter() {
                let duration = Some(e.d as f64 / timescale);
                let repeats = e.r.max(0) as u64 + 1;
                self.take_budget(out.len() as u64 + repeats)?;
                for _ in 0..repeats {
                    let Some((url, byte_range)) = urls.get(index).and_then(location) else {
                        break 'entries;
                    };
                    out.push(MpdFragment {
                        url,
                        duration,
                        byte_range,
                        is_init: false,
                    });
                    index += 1;
                }
            }
        } else {
            for u in urls.iter() {
                let Some((url, byte_range)) = location(u) else {
                    return Ok(Err("unresolvable SegmentURL".into()));
                };
                out.push(MpdFragment {
                    url,
                    duration: seg_duration.filter(|d| *d != 0.0),
                    byte_range,
                    is_init: false,
                });
            }
        }
        Ok(Ok(Some(out)))
    }

    /// Fragments of a `SegmentTemplate` driven by a `SegmentTimeline`:
    /// each `S` yields `1 + r` segments whose `$Time$` advances by `d`, and
    /// `$Number$` counts from `startNumber`.
    #[allow(clippy::type_complexity)]
    fn template_fragments(
        &mut self,
        ms: &MsInfo,
        tmpl: &Template,
        bandwidth: i64,
        period_duration: Option<f64>,
        resolve: &dyn Fn(&str) -> Option<String>,
    ) -> Result<std::result::Result<Option<Vec<MpdFragment>>, String>> {
        let timescale = ms.timescale as f64;
        let mut out = Vec::new();
        let push = |out: &mut Vec<MpdFragment>,
                    number: i64,
                    time: i64,
                    duration: Option<f64>|
         -> std::result::Result<(), String> {
            let url = resolve(&tmpl.render(number, bandwidth, time))
                .ok_or_else(|| "unresolvable media URL".to_string())?;
            out.push(MpdFragment {
                url,
                duration,
                byte_range: None,
                is_init: false,
            });
            Ok(())
        };
        match (&ms.timeline, tmpl.uses(Ident::Number)) {
            (None, true) => {
                let Some(sd) = ms.segment_duration else {
                    return Ok(Err(
                        "SegmentTemplate has neither a timeline nor a duration".into()
                    ));
                };
                let seconds = sd / timescale;
                let total = (period_duration.unwrap_or(0.0) / seconds).ceil();
                if !total.is_finite() || total < 0.0 {
                    return Ok(Err("segment count is not finite".into()));
                }
                let total = self.take_budget(total as u64)?;
                for i in 0..total as i64 {
                    if let Err(e) = push(
                        &mut out,
                        ms.start_number.saturating_add(i),
                        0,
                        Some(seconds),
                    ) {
                        return Ok(Err(e));
                    }
                }
            }
            (None, false) => {
                return Ok(Err(
                    "SegmentTemplate media has no $Number$ and no timeline".into()
                ))
            }
            (Some(timeline), _) => {
                let mut time: i64 = 0;
                let mut number = ms.start_number;
                let mut consumed: i64 = 0;
                let period_ticks = period_duration.map(|d| d * timescale);
                for e in timeline.iter() {
                    if e.t != 0 {
                        time = e.t;
                    }
                    let repeats = timeline_repeats(e, consumed, period_ticks);
                    self.take_budget(repeats + out.len() as u64 + 1)?;
                    let duration = Some(e.d as f64 / timescale);
                    for _ in 0..=repeats {
                        if let Err(w) = push(&mut out, number, time, duration) {
                            return Ok(Err(w));
                        }
                        number = number.saturating_add(1);
                        time = time.saturating_add(e.d);
                    }
                    consumed = consumed.saturating_add(e.d.saturating_mul(repeats as i64 + 1));
                }
            }
        }
        Ok(Ok(Some(out)))
    }
}

/// `r` extra repeats of a timeline entry; `-1` means "until the end of the
/// period" when that is known.
fn timeline_repeats(e: &TimelineEntry, consumed: i64, period_ticks: Option<f64>) -> u64 {
    if e.r >= 0 {
        return e.r as u64;
    }
    match period_ticks {
        Some(total) if e.d > 0 => {
            let left = (total - consumed as f64).max(0.0);
            ((left / e.d as f64).ceil() as u64).saturating_sub(1)
        }
        _ => 0,
    }
}
