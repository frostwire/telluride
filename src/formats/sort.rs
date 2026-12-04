//! yt-dlp's format ordering (`FormatSorter`).
//!
//! A video page usually offers dozens of formats; which one is "best" is a
//! policy, and FrostWire expects the same answer yt-dlp would give. This
//! module reimplements `yt_dlp.utils.FormatSorter` so the pick agrees.
//!
//! Formats are sorted worst to best, so the **last** element is what
//! `-f best` picks. Formats are compared field by field in the order of a
//! [`SortSpec`]; the first field where two formats differ decides, and later
//! fields only break ties. The default order is yt-dlp's:
//!
//! ```text
//! hidden, aud_or_vid, hasvid, ie_pref, lang, quality, res, fps, hdr:12,
//! vcodec, channels, acodec, size, br, asr, proto, ext, hasaud, source, id
//! ```
//!
//! Extractors may put their own fields in front (one video website sends
//! `quality, res, fps, hdr:12, source, vcodec, channels, acodec, lang, proto`);
//! [`SortSpec::parse`] understands yt-dlp's `[+]field[:limit|~limit]` syntax
//! for them. Only what [`Format`] (and the optional [`FormatExtra`]) can
//! express is sorted on: `quality`, `preference`, `source_preference`,
//! `language_preference`, `asr`, `channels` and `dynamic_range` default to
//! yt-dlp's "not set" values unless a [`FormatExtra`] provides them.
//!
//! # Semantics worth knowing
//!
//! - Numeric fields rank bigger-is-better; a missing value ranks below every
//!   present one. `res` is the smaller of height and width (so portrait and
//!   landscape rank alike), `br` the first non-zero of `tbr`, `vbr`, `abr`,
//!   `size` the exact size else the estimate.
//! - `vcodec`, `acodec`, `hdr`, `proto`, `vext` and `aext` are *ordered*
//!   fields: they rank by position in a preference list (AV1 above VP9.2
//!   above VP9 above HEVC above AVC above VP8 for video; FLAC, WAV, Opus,
//!   Vorbis, AAC, MP4A, MP3, AC-4, E-AC-3, AC-3, DTS for audio; DV, HDR12,
//!   HDR10+, HDR10, HLG, SDR for dynamic range; https over http over HLS over
//!   DASH for protocol).
//! - A `:limit` (`res:720`) prefers the best value not exceeding the limit
//!   and only then values above it, smallest first; `~limit` prefers the
//!   value closest to it; a leading `+` reverses the field.
//! - `id` compares as text and is the last tie-break, so the order is total
//!   and deterministic.
//!
//! # Example
//!
//! ```
//! use telluride::formats::sort::{sort_by_preference, SortSpec};
//! use telluride::model::Format;
//!
//! let mk = |id: &str, height: u32| {
//!     let mut f = Format::new(id, "https://e.example/v.mp4", "mp4");
//!     f.height = Some(height);
//!     f.vcodec = "avc1.64001f".into();
//!     f
//! };
//! let mut formats = vec![mk("1080", 1080), mk("360", 360), mk("720", 720)];
//! // Cap at 720p: the best format not above the limit comes last.
//! let spec = SortSpec::parse(&["res:720"]).unwrap();
//! sort_by_preference(&mut formats, &spec);
//! assert_eq!(formats.last().unwrap().format_id, "720");
//! ```

use super::codecs::parse_codecs;
use super::m3u8::extension_of;
use super::{FormatExtra, ManifestFormat};
use crate::error::{Error, Result};
use crate::model::{Format, NO_CODEC};
use regex::Regex;
use std::cmp::Ordering;
use std::sync::OnceLock;

/// Something that has a [`Format`] and, optionally, the extra sort hints.
///
/// Implemented for [`Format`] (no hints), [`ManifestFormat`] and
/// [`super::mpd::MpdFormat`]; lets [`sort_by_preference`] rank any of them
/// without converting.
pub trait Sortable {
    /// The format to rank.
    fn format(&self) -> &Format;
    /// Hints beyond [`Format`]; `None` means "all unset".
    fn extra(&self) -> Option<&FormatExtra> {
        None
    }
}

impl Sortable for Format {
    fn format(&self) -> &Format {
        self
    }
}

impl Sortable for ManifestFormat {
    fn format(&self) -> &Format {
        &self.format
    }
    fn extra(&self) -> Option<&FormatExtra> {
        Some(&self.extra)
    }
}

impl Sortable for super::mpd::MpdFormat {
    fn format(&self) -> &Format {
        &self.format
    }
    fn extra(&self) -> Option<&FormatExtra> {
        Some(&self.extra)
    }
}

/// Sorts worst to best with yt-dlp's default order ([`SortSpec::default`]).
///
/// The sort is stable and total (ties fall through to `format_id`), so the
/// result does not depend on the input order. After sorting, the best format
/// is the last element.
///
/// ```
/// use telluride::formats::sort::sort_formats;
/// use telluride::model::Format;
/// let mut low = Format::new("low", "https://e.com/l.mp4", "mp4");
/// low.height = Some(360);
/// low.vcodec = "avc1".into();
/// let mut high = low.clone();
/// high.format_id = "high".into();
/// high.height = Some(1080);
/// let mut v = vec![high.clone(), low];
/// sort_formats(&mut v);
/// assert_eq!(v.last(), Some(&high));
/// ```
pub fn sort_formats(formats: &mut [Format]) {
    sort_by_preference(formats, &SortSpec::default());
}

/// Sorts anything [`Sortable`] by `spec`, worst to best. Equal formats keep
/// their relative order.
///
/// Use this instead of [`sort_formats`] to apply an extractor's own field
/// order (see [`SortSpec::parse`]) or to sort [`ManifestFormat`]s with their
/// hints.
///
/// ```
/// use telluride::formats::sort::{sort_by_preference, SortSpec};
/// use telluride::model::Format;
/// let mut small = Format::new("a", "https://e.example/a.mp4", "mp4");
/// small.filesize = Some(10);
/// let mut big = Format::new("b", "https://e.example/b.mp4", "mp4");
/// big.filesize = Some(1000);
/// let mut v = vec![big.clone(), small.clone()];
/// // "+size" reverses the size field: smaller is better.
/// sort_by_preference(&mut v, &SortSpec::parse(&["+size"]).unwrap());
/// assert_eq!(v.last(), Some(&small));
/// ```
pub fn sort_by_preference<T: Sortable>(items: &mut [T], spec: &SortSpec) {
    items.sort_by_cached_key(|it| SortKey(spec.keys(&Prepared::new(it.format(), it.extra()))));
}

/// A format's keys, compared field by field (lexicographically, like the
/// Python tuples yt-dlp sorts on).
struct SortKey(Vec<Key>);

impl Ord for SortKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .iter()
            .zip(&other.0)
            .map(|(x, y)| x.cmp_key(y))
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    }
}

impl PartialOrd for SortKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for SortKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for SortKey {}

// ---------------------------------------------------------------------------
// Sort keys: yt-dlp's (class, value, tie-break) tuples
// ---------------------------------------------------------------------------

/// One comparable key. `class` orders first: -10 for a missing value, -1 for
/// a value above a `:limit` (worse than any in range), 0 for a normal value,
/// 1 for text. `num`/`tie` mirror yt-dlp's `(value, tie-break)` pair.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    class: i32,
    num: f64,
    tie: f64,
    text: Option<String>,
}

impl Key {
    /// Python's `None` field value: sorts below everything.
    const MISSING: Key = Key {
        class: -10,
        num: 0.0,
        tie: 0.0,
        text: None,
    };

    fn num(class: i32, num: f64, tie: f64) -> Key {
        // `+ 0.0` turns -0.0 into 0.0: Python's tuples treat them as equal.
        Key {
            class,
            num: num + 0.0,
            tie: tie + 0.0,
            text: None,
        }
    }

    /// Class, then text (when both are text), then number, then tie-break.
    fn cmp_key(&self, o: &Key) -> Ordering {
        self.class
            .cmp(&o.class)
            .then_with(|| match (&self.text, &o.text) {
                (Some(a), Some(b)) => a.cmp(b),
                _ => self.num.total_cmp(&o.num).then(self.tie.total_cmp(&o.tie)),
            })
    }
}

// ---------------------------------------------------------------------------
// Fields
// ---------------------------------------------------------------------------

/// A sortable field (after alias resolution). Variant names follow yt-dlp's
/// canonical field names; see [`resolve_name`] for the accepted aliases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Hidden,
    AudOrVid,
    HasVid,
    IePref,
    Lang,
    Quality,
    Res,
    Fps,
    Hdr,
    VCodec,
    Channels,
    ACodec,
    Size,
    Br,
    Asr,
    Proto,
    VExt,
    AExt,
    HasAud,
    Source,
    Id,
    Filesize,
    FsApprox,
    Height,
    Width,
    Tbr,
    Vbr,
    Abr,
}

/// What a name in a sort string stands for.
enum Resolved {
    One(Field),
    Two(Field, Field),
}

/// Maps a name from a sort string (case-insensitive, with yt-dlp's aliases:
/// `resolution` for `res`, `bitrate` for `br`, ...) to its field(s). `codec`
/// and `ext` stand for the video and audio field pair.
fn resolve_name(name: &str) -> Option<Resolved> {
    use Field::*;
    let one = |f| Some(Resolved::One(f));
    match name.to_ascii_lowercase().as_str() {
        "hidden" => one(Hidden),
        "aud_or_vid" => one(AudOrVid),
        "hasvid" | "video" | "has_video" => one(HasVid),
        "hasaud" | "audio" | "has_audio" => one(HasAud),
        "ie_pref" | "preference" | "extractor" | "extractor_preference" => one(IePref),
        "lang" | "language_preference" => one(Lang),
        "quality" => one(Quality),
        "res" | "dimension" | "resolution" => one(Res),
        "fps" | "framerate" => one(Fps),
        "hdr" => one(Hdr),
        "vcodec" | "video_codec" => one(VCodec),
        "acodec" | "audio_codec" => one(ACodec),
        "channels" | "audio_channels" => one(Channels),
        "size" | "filesize_estimate" => one(Size),
        "br" | "bitrate" => one(Br),
        "asr" | "samplerate" => one(Asr),
        "proto" | "protocol" => one(Proto),
        "vext" | "video_ext" => one(VExt),
        "aext" | "audio_ext" => one(AExt),
        "source" | "source_preference" => one(Source),
        "id" | "format_id" => one(Id),
        "filesize" => one(Filesize),
        "fs_approx" | "filesize_approx" => one(FsApprox),
        "height" => one(Height),
        "width" => one(Width),
        "tbr" | "total_bitrate" => one(Tbr),
        "vbr" | "video_bitrate" => one(Vbr),
        "abr" | "audio_bitrate" => one(Abr),
        "codec" => Some(Resolved::Two(VCodec, ACodec)),
        "ext" | "extension" => Some(Resolved::Two(VExt, AExt)),
        _ => None,
    }
}

/// One entry of the sort order: a field with its modifiers.
#[derive(Debug, Clone, PartialEq)]
struct Setting {
    field: Field,
    reverse: bool,
    closest: bool,
    limit: Option<f64>,
}

/// The ordered list of fields formats are compared on, with each field's
/// modifiers (`+` reverse, `:limit`, `~closest`).
///
/// Built with [`SortSpec::parse`]; the [`Default`] is yt-dlp's default order.
/// Pass it to [`sort_by_preference`].
#[derive(Debug, Clone, PartialEq)]
pub struct SortSpec {
    order: Vec<Setting>,
}

/// yt-dlp's `FormatSorter.default`: the order applied after any
/// extractor-specific fields.
const DEFAULT_ORDER: [&str; 20] = [
    "hidden",
    "aud_or_vid",
    "hasvid",
    "ie_pref",
    "lang",
    "quality",
    "res",
    "fps",
    "hdr:12",
    "vcodec",
    "channels",
    "acodec",
    "size",
    "br",
    "asr",
    "proto",
    "ext",
    "hasaud",
    "source",
    "id",
];

/// yt-dlp's default order, with no extractor fields.
impl Default for SortSpec {
    fn default() -> Self {
        SortSpec::parse(&[]).expect("the built-in default order is valid")
    }
}

impl SortSpec {
    /// Builds the order as yt-dlp does: `hidden, aud_or_vid, hasvid,
    /// ie_pref` first, then `extractor_fields`, then the default order;
    /// repeated fields count once.
    ///
    /// Each entry is `[+]field[:limit]` or `[+]field~limit` (`+` reverses,
    /// `:limit` prefers values up to the limit, `~limit` the closest one).
    ///
    /// # Errors
    /// [`Error::Usage`] for an unknown field, a malformed entry or a limit
    /// that is not a number (or a known codec/extension for ordered fields).
    ///
    /// ```
    /// use telluride::formats::sort::SortSpec;
    /// assert!(SortSpec::parse(&["quality", "res", "hdr:12", "vcodec:vp9.2"]).is_ok());
    /// assert!(SortSpec::parse(&["nonsense"]).is_err());
    /// ```
    pub fn parse(extractor_fields: &[&str]) -> Result<SortSpec> {
        let mut order: Vec<Setting> = Vec::new();
        let forced = ["hidden", "aud_or_vid", "hasvid", "ie_pref"];
        for entry in forced
            .iter()
            .chain(extractor_fields)
            .chain(DEFAULT_ORDER.iter())
        {
            add_entry(&mut order, entry)?;
        }
        Ok(SortSpec { order })
    }

    /// The key vector of one prepared format, one entry per setting.
    fn keys(&self, p: &Prepared) -> Vec<Key> {
        self.order.iter().map(|s| p.key(s)).collect()
    }
}

/// The error yt-dlp prints for an unparsable sort entry.
fn bad(entry: &str) -> Error {
    Error::Usage(format!("Invalid format sort string \"{entry}\""))
}

/// Splits `[+]field[:~]limit` (yt-dlp's `FormatSorter.regex`).
/// `(reverse, field, (separator, limit))` of one sort entry.
type Entry<'a> = (bool, &'a str, Option<(char, &'a str)>);

fn split_entry(entry: &str) -> Option<Entry<'_>> {
    let s = entry.trim();
    let (reverse, s) = match s.strip_prefix('+') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(s.len());
    let (name, rest) = s.split_at(end);
    if name.is_empty() {
        return None;
    }
    let mut chars = rest.chars();
    match chars.next() {
        None => Some((reverse, name, None)),
        Some(sep @ (':' | '~')) => Some((reverse, name, Some((sep, chars.as_str().trim_end())))),
        Some(_) => None,
    }
}

/// Adds one sort entry, expanding aliases that stand for two fields and
/// skipping a field already present (the first mention wins, as in yt-dlp).
fn add_entry(order: &mut Vec<Setting>, entry: &str) -> Result<()> {
    let (reverse, name, limit) = split_entry(entry).ok_or_else(|| bad(entry))?;
    let closest = limit.is_some_and(|(sep, _)| sep == '~');
    let limit_text = limit.map(|(_, t)| t);
    let fields: Vec<(Field, Option<&str>)> = match resolve_name(name).ok_or_else(|| bad(entry))? {
        Resolved::One(f) => vec![(f, limit_text)],
        Resolved::Two(a, b) => match limit_text {
            None => vec![(a, None), (b, None)],
            Some(t) => {
                let mut parts = t.split(':');
                vec![(a, parts.next()), (b, parts.next())]
            }
        },
    };
    for (field, text) in fields {
        if order.iter().any(|s| s.field == field) {
            continue;
        }
        let limit = match text {
            Some(t) => Some(resolve_limit(field, t).ok_or_else(|| bad(entry))?),
            None => None,
        };
        order.push(Setting {
            field,
            reverse,
            closest: closest && limit.is_some(),
            limit,
        });
    }
    Ok(())
}

/// A limit as a number: the rank of a codec/extension/protocol for ordered
/// fields, else a plain (byte) count.
fn resolve_limit(field: Field, text: &str) -> Option<f64> {
    match field {
        Field::Hdr => Some(rank(&HDR, Some(&text.to_lowercase()))),
        Field::VCodec => Some(rank(&VCODEC, Some(&text.to_lowercase()))),
        Field::ACodec => Some(rank(&ACODEC, Some(&text.to_lowercase()))),
        Field::Proto => Some(rank(&PROTO, Some(&text.to_lowercase()))),
        Field::VExt => Some(rank(&VEXT, Some(&text.to_lowercase()))),
        Field::AExt => Some(rank(&AEXT, Some(&text.to_lowercase()))),
        Field::Id => None,
        Field::Filesize | Field::FsApprox | Field::Size => parse_bytes(text),
        _ => text.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
    }
}

/// yt-dlp's `parse_bytes`: `10M`, `1.5GiB`, `500k`, plain numbers.
///
/// Units are case-insensitive. A bare `k`, `m`, ... or a `kb` suffix is
/// decimal (powers of 1000); an `i` (`KiB`, `MiB`) makes it binary (powers of
/// 1024). Returns `None` for text that is not a number with a known unit.
/// Used for `size:` limits in sort strings.
///
/// ```
/// use telluride::formats::sort::parse_bytes;
/// assert_eq!(parse_bytes("10M"), Some(10_000_000.0));
/// assert_eq!(parse_bytes("1KiB"), Some(1024.0));
/// assert_eq!(parse_bytes("lots"), None);
/// ```
pub fn parse_bytes(s: &str) -> Option<f64> {
    let s = s.trim().to_lowercase();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let unit = unit.trim();
    let exp = ["", "k", "m", "g", "t", "p", "e", "z", "y"]
        .iter()
        .position(|u| {
            unit == *u
                || (!u.is_empty() && (unit == format!("{u}b") || unit == format!("{u}ib")))
                || (u.is_empty() && unit == "b")
        })?;
    let base: f64 = if unit.contains('i') { 1024.0 } else { 1000.0 };
    let v = n * base.powi(exp as i32);
    Some(v).filter(|v| v.is_finite())
}

// ---------------------------------------------------------------------------
// Ordered fields (codec, hdr, protocol, extension rankings)
// ---------------------------------------------------------------------------

/// An entry of yt-dlp's ordered lists: a pattern, or Python `None`.
#[derive(Clone, Copy)]
enum Pat {
    Re(&'static str),
    Null,
}

/// One ordered-field preference list (video codecs, protocols, ...). Entries
/// are tried in order and the rank is `len - index`, so earlier is better.
/// Patterns compile lazily, once.
struct Ordered {
    patterns: &'static [Pat],
    /// Entries are regular expressions (matched at the start) rather than
    /// exact strings.
    regex: bool,
    compiled: OnceLock<Vec<Option<Regex>>>,
}

use Pat::{Null, Re};

/// Video codec preference: AV1, VP9.2, VP9, HEVC, AVC, VP8, MPEG-4/H.263,
/// Theora, other, unset, `none`.
static VCODEC: Ordered = Ordered {
    patterns: &[
        Re("av0?1"),
        Re(r"vp0?9\.0?2"),
        Re("vp0?9"),
        Re("[hx]265|he?vc?"),
        Re("[hx]264|avc"),
        Re("vp0?8"),
        Re("mp4v|h263"),
        Re("theora"),
        Re(""),
        Null,
        Re("none"),
    ],
    regex: true,
    compiled: OnceLock::new(),
};
/// Audio codec preference: lossless first, then Opus, Vorbis, AAC, MP4A, MP3,
/// AC-4, E-AC-3, AC-3, DTS, other, unset, `none`.
static ACODEC: Ordered = Ordered {
    patterns: &[
        Re("[af]lac"),
        Re("wav|aiff"),
        Re("opus"),
        Re("vorbis|ogg"),
        Re("aac"),
        Re("mp?4a?"),
        Re("mp3"),
        Re("ac-?4"),
        Re("e-?a?c-?3"),
        Re("ac-?3"),
        Re("dts"),
        Re(""),
        Null,
        Re("none"),
    ],
    regex: true,
    compiled: OnceLock::new(),
};
/// Dynamic range preference: Dolby Vision, HDR12, HDR10+, HDR10, HLG, other,
/// SDR, unset.
static HDR: Ordered = Ordered {
    patterns: &[
        Re("dv"),
        Re("(hdr)?12"),
        Re(r"(hdr)?10\+"),
        Re("(hdr)?10"),
        Re("hlg"),
        Re(""),
        Re("sdr"),
        Null,
    ],
    regex: true,
    compiled: OnceLock::new(),
};
/// Protocol preference: https/ftps, http/ftp, HLS, DASH, websocket
/// fragments, RTMP, other, websocket, f4m.
static PROTO: Ordered = Ordered {
    patterns: &[
        Re("(ht|f)tps"),
        Re("(ht|f)tp$"),
        Re("m3u8.*"),
        Re(".*dash"),
        Re("websocket_frag"),
        Re("rtmpe?"),
        Re(""),
        Re("ws|websocket"),
        Re("f4"),
    ],
    regex: true,
    compiled: OnceLock::new(),
};
/// Video container preference: mp4, mov, webm, flv, other, none.
static VEXT: Ordered = Ordered {
    patterns: &[
        Re("mp4"),
        Re("mov"),
        Re("webm"),
        Re("flv"),
        Re(""),
        Re("none"),
    ],
    regex: false,
    compiled: OnceLock::new(),
};
/// Audio container preference: m4a, aac, mp3, ogg, opus, webm/weba, other,
/// none.
static AEXT: Ordered = Ordered {
    patterns: &[
        Re("m4a"),
        Re("aac"),
        Re("mp3"),
        Re("ogg"),
        Re("opus"),
        Re("web[am]"),
        Re(""),
        Re("none"),
    ],
    regex: true,
    compiled: OnceLock::new(),
};

impl Ordered {
    /// The compiled patterns (`None` for `Null` and the empty catch-all).
    fn regexes(&self) -> &[Option<Regex>] {
        self.compiled.get_or_init(|| {
            self.patterns
                .iter()
                .map(|p| match p {
                    Re(s) if !s.is_empty() => Regex::new(&format!("^(?:{s})")).ok(),
                    _ => None,
                })
                .collect()
        })
    }
}

/// yt-dlp's ordered-field rank: higher is better. `None` is Python's `None`
/// (field not set). A value matching no pattern ranks as the empty catch-all
/// entry; regex lists match at the start of the value.
fn rank(list: &Ordered, value: Option<&str>) -> f64 {
    let len = list.patterns.len();
    let empty_pos = list
        .patterns
        .iter()
        .position(|p| matches!(p, Re("")))
        .unwrap_or(len + 1);
    let to_rank = |idx: usize| len as f64 - idx as f64;
    if let (true, Some(v)) = (list.regex, value) {
        let hit = list
            .regexes()
            .iter()
            .position(|r| r.as_ref().is_some_and(|r| r.is_match(v)));
        return to_rank(hit.unwrap_or(empty_pos));
    }
    let pos = list.patterns.iter().position(|p| match (p, value) {
        (Null, None) => true,
        (Re(s), Some(v)) => *s == v,
        _ => false,
    });
    to_rank(pos.unwrap_or(empty_pos))
}

// ---------------------------------------------------------------------------
// Per-format values
// ---------------------------------------------------------------------------

/// A format with the derived values yt-dlp's `_fill_sorting_fields` makes.
struct Prepared {
    height: Option<f64>,
    width: Option<f64>,
    fps: Option<f64>,
    tbr: Option<f64>,
    vbr: Option<f64>,
    abr: Option<f64>,
    filesize: Option<f64>,
    fs_approx: Option<f64>,
    asr: Option<f64>,
    channels: Option<f64>,
    preference: Option<f64>,
    language_preference: Option<f64>,
    quality: Option<f64>,
    source: Option<f64>,
    vcodec: Option<String>,
    acodec: Option<String>,
    dynamic_range: Option<String>,
    protocol: String,
    video_ext: String,
    audio_ext: String,
    id: String,
}

/// yt-dlp's `[hx]265|he?vc?`: HEVC, which FLV's spec does not allow.
fn hevc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new("^(?:[hx]265|he?vc?)").expect("constant regex is valid"))
}

/// A codec string as a rankable value: empty and `unknown` mean "unset".
fn codec_value(c: &str) -> Option<String> {
    match c {
        "" | "unknown" => None,
        c => Some(c.to_lowercase()),
    }
}

/// Python truthiness for numbers: zero and non-finite count as unset.
fn truthy(v: Option<f64>) -> Option<f64> {
    v.filter(|x| *x != 0.0 && x.is_finite())
}

/// yt-dlp's `determine_protocol`: the format's own protocol, else inferred
/// from the URL (`rtmp`, `.m3u8`, `.f4m`, or the URL scheme).
fn determine_protocol(f: &Format) -> String {
    if let Some(p) = f.protocol.as_ref().filter(|p| !p.is_empty()) {
        return p.clone();
    }
    if f.url.starts_with("rtmp") {
        return "rtmp".into();
    }
    match extension_of(&f.url).as_str() {
        "m3u8" => "m3u8_native".into(),
        "f4m" => "f4m".into(),
        _ => f
            .url
            .split_once("://")
            .map_or(String::new(), |(s, _)| s.to_string()),
    }
}

impl Prepared {
    /// Derives the sort values yt-dlp's `_fill_sorting_fields` computes:
    /// container names from the codecs, bitrates from each other, and the
    /// -100 preference for HEVC in FLV (which the container cannot carry).
    fn new(f: &Format, extra: Option<&FormatExtra>) -> Prepared {
        let default_extra = FormatExtra::default();
        let e = extra.unwrap_or(&default_extra);
        let ext = if f.ext.is_empty() {
            extension_of(&f.url)
        } else {
            f.ext.clone()
        };
        let (vcodec_none, acodec_none) = (f.vcodec == NO_CODEC, f.acodec == NO_CODEC);
        let (video_ext, audio_ext) = if vcodec_none {
            let a = if acodec_none {
                "none".to_string()
            } else {
                ext.clone()
            };
            ("none".to_string(), a)
        } else {
            (ext.clone(), "none".to_string())
        };
        let hevc_in_flv =
            ext == "flv" && e.preference.is_none() && hevc_re().is_match(&f.vcodec.to_lowercase());
        let finite = |v: Option<f64>| v.filter(|x| x.is_finite());
        let (tbr, vbr, abr) = fill_bitrates(
            finite(f.tbr),
            finite(f.vbr),
            finite(f.abr),
            vcodec_none,
            acodec_none,
        );
        Prepared {
            height: f.height.map(f64::from),
            width: f.width.map(f64::from),
            fps: finite(f.fps),
            tbr,
            vbr,
            abr,
            filesize: f.filesize.map(|v| v as f64),
            fs_approx: f.filesize_approx.map(|v| v as f64),
            asr: e.asr.map(f64::from),
            channels: e.channels.map(f64::from),
            preference: if hevc_in_flv {
                Some(-100.0)
            } else {
                finite(e.preference)
            },
            language_preference: finite(e.language_preference),
            quality: finite(e.quality),
            source: finite(e.source_preference),
            vcodec: codec_value(&f.vcodec),
            acodec: codec_value(&f.acodec),
            // With hints, only what they say counts (as in yt-dlp, where the
            // parser that knew the codec string set it); a bare `Format`
            // gets it from its codec string.
            dynamic_range: match extra {
                Some(e) => e.dynamic_range.clone(),
                None => parse_codecs(&f.vcodec).and_then(|c| c.dynamic_range),
            }
            .map(|d| d.to_lowercase()),
            protocol: determine_protocol(f).to_lowercase(),
            video_ext: video_ext.to_lowercase(),
            audio_ext: audio_ext.to_lowercase(),
            id: f.format_id.clone(),
        }
    }

    /// The comparable key of this format for one sort setting.
    fn key(&self, s: &Setting) -> Key {
        use Field::*;
        let num = |v: Option<f64>| Value::Num(v);
        let value = match s.field {
            Hidden => Value::Num(Some(match self.preference {
                Some(p) if p < -1000.0 => p,
                _ => -1.0,
            })),
            IePref => Value::Num(Some(self.preference.unwrap_or(-1.0))),
            AudOrVid => Value::Num(Some(f64::from(u8::from(
                self.vcodec.as_deref() != Some(NO_CODEC)
                    || self.acodec.as_deref() != Some(NO_CODEC),
            )))),
            HasVid => boolean(self.vcodec.as_deref() != Some(NO_CODEC)),
            HasAud => boolean(self.acodec.as_deref() != Some(NO_CODEC)),
            Lang => Value::Num(Some(self.language_preference.unwrap_or(-1.0))),
            Quality => Value::Num(Some(self.quality.unwrap_or(-1.0))),
            Source => Value::Num(Some(self.source.unwrap_or(-1.0))),
            Res => Value::Num(Some(
                [self.height, self.width]
                    .into_iter()
                    .flatten()
                    .filter(|v| *v != 0.0)
                    .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.min(v))))
                    .unwrap_or(0.0),
            )),
            Fps => num(self.fps),
            Height => num(self.height),
            Width => num(self.width),
            Tbr => num(self.tbr),
            Vbr => num(self.vbr),
            Abr => num(self.abr),
            Asr => num(self.asr),
            Channels => num(self.channels),
            Filesize => num(self.filesize),
            FsApprox => num(self.fs_approx),
            Size => num(first_truthy(&[self.filesize, self.fs_approx])),
            Br => num(first_truthy(&[self.tbr, self.vbr, self.abr])),
            Hdr => Value::Num(Some(rank(&HDR, self.dynamic_range.as_deref()))),
            VCodec => Value::Num(Some(rank(&VCODEC, self.vcodec.as_deref()))),
            ACodec => Value::Num(Some(rank(&ACODEC, self.acodec.as_deref()))),
            Proto => Value::Num(Some(rank(&PROTO, Some(&self.protocol)))),
            VExt => Value::Num(Some(rank(&VEXT, Some(&self.video_ext)))),
            AExt => Value::Num(Some(rank(&AEXT, Some(&self.audio_ext)))),
            Id => Value::Text(self.id.clone()),
        };
        value.into_key(s)
    }
}

/// yt-dlp's boolean fields: `0` when true, `-1` when false.
fn boolean(has: bool) -> Value {
    Value::Num(Some(if has { 0.0 } else { -1.0 }))
}

/// The first value that is set and non-zero.
fn first_truthy(values: &[Option<f64>]) -> Option<f64> {
    values.iter().copied().find_map(truthy)
}

/// yt-dlp's tail of `_fill_sorting_fields`: derive missing bitrates.
fn fill_bitrates(
    tbr: Option<f64>,
    vbr: Option<f64>,
    abr: Option<f64>,
    vcodec_none: bool,
    acodec_none: bool,
) -> (Option<f64>, Option<f64>, Option<f64>) {
    let mut vbr = if vcodec_none { Some(0.0) } else { vbr };
    let mut abr = if acodec_none { Some(0.0) } else { abr };
    if truthy(vbr).is_none() && !vcodec_none {
        vbr = truthy(tbr.zip(abr).map(|(t, a)| t - a));
    }
    if truthy(abr).is_none() && !acodec_none {
        abr = truthy(vbr.zip(tbr).map(|(v, t)| t - v));
    }
    let tbr = if truthy(tbr).is_none() {
        truthy(vbr.zip(abr).map(|(v, a)| v + a))
    } else {
        tbr
    };
    (tbr, vbr, abr)
}

/// A raw field value before limits and reversal turn it into a [`Key`].
enum Value {
    Num(Option<f64>),
    Text(String),
}

impl Value {
    /// yt-dlp's `_calculate_field_preference_from_value` tail.
    fn into_key(self, s: &Setting) -> Key {
        let v = match self {
            Value::Text(t) => {
                return Key {
                    class: 1,
                    num: 0.0,
                    tie: 0.0,
                    text: Some(t),
                }
            }
            Value::Num(None) => return Key::MISSING,
            Value::Num(Some(v)) => v,
        };
        match s.limit {
            Some(limit) if s.closest => Key::num(
                0,
                -(v - limit).abs(),
                if s.reverse { v - limit } else { limit - v },
            ),
            limit => {
                let within = limit.is_none_or(|l| v <= l);
                if !s.reverse && within {
                    Key::num(0, v, 0.0)
                } else if limit.is_none()
                    || (s.reverse && Some(v) == limit)
                    || limit.is_some_and(|l| v > l)
                {
                    Key::num(0, -v, 0.0)
                } else {
                    Key::num(-1, v, 0.0)
                }
            }
        }
    }
}
