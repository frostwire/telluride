//! HLS (HTTP Live Streaming, `.m3u8`) playlists, RFC 8216.
//!
//! HLS comes in two layers. A *master playlist* lists the variants of one
//! presentation (renditions at different bitrates, alternate audio and
//! subtitle tracks); each variant points at a *media playlist* that lists the
//! actual segments. This module parses both:
//!
//! ```text
//!   master playlist ──parse_master──▶ Vec<ManifestFormat>   (format picker)
//!                                           │ the chosen format's URL
//!                                           ▼
//!   media playlist  ──parse_media───▶ MediaPlaylist
//!                                       ├─ init   (EXT-X-MAP, fMP4 only)
//!                                       ├─ keys   (EXT-X-KEY, AES-128)
//!                                       └─ segments ──▶ crate::download::hls
//! ```
//!
//! [`parse_master`] ports yt-dlp's `_parse_m3u8_formats_and_subtitles`: it
//! turns a master playlist into [`ManifestFormat`]s with the same
//! `format_id`, bitrate, resolution and codec fields. Media playlists are
//! handled by [`parse_media`] (segments, keys, init sections).
//!
//! Both functions take the playlist text and the URL it was fetched from
//! (relative URIs resolve against it), return typed errors and never panic,
//! whatever bytes the server sent.
//!
//! # Tags understood
//!
//! Master playlists: `EXTM3U`, `EXT-X-STREAM-INF` (`BANDWIDTH`,
//! `AVERAGE-BANDWIDTH`, `RESOLUTION`, `FRAME-RATE`, `CODECS`, `AUDIO`,
//! `VIDEO`, `NAME`, `PROGRESSIVE-URI`, `YT-EXT-AUDIO-CONTENT-ID`),
//! `EXT-X-MEDIA` (`TYPE` AUDIO, VIDEO, SUBTITLES; `GROUP-ID`, `NAME`, `URI`,
//! `LANGUAGE`, `DEFAULT`, `AUTOSELECT`) and DRM markers (`EXT-X-FAXS-CM`,
//! FairPlay/PlayReady `EXT-X-KEY` and `EXT-X-SESSION-KEY`).
//!
//! Media playlists: `EXTINF`, `EXT-X-BYTERANGE`, `EXT-X-KEY` (`METHOD`,
//! `URI`, `IV`, `KEYFORMAT`), `EXT-X-MAP` (`URI`, `BYTERANGE`),
//! `EXT-X-DISCONTINUITY`, `EXT-X-ENDLIST`, `EXT-X-MEDIA-SEQUENCE`,
//! `EXT-X-TARGETDURATION` and `EXT-X-PLAYLIST-TYPE`.
//!
//! # Tags ignored
//!
//! Everything else is skipped without error, as RFC 8216 section 6.3.1
//! requires of clients: `EXT-X-VERSION`, `EXT-X-INDEPENDENT-SEGMENTS`,
//! `EXT-X-PROGRAM-DATE-TIME`, `EXT-X-DATERANGE`, `EXT-X-I-FRAME-STREAM-INF`,
//! `EXT-X-SESSION-DATA`, `EXT-X-START`, `EXT-X-PART*`, `EXT-X-SERVER-CONTROL`,
//! `EXT-X-PRELOAD-HINT` (low-latency HLS is played as plain segments),
//! `EXT-X-GAP`, `EXT-X-BITRATE`, `EXT-X-CUE-*` and unknown tags.
//!
//! # Example
//!
//! ```
//! use telluride::formats::m3u8::{parse_master, M3u8Options};
//! use telluride::url::Url;
//!
//! let master = "#EXTM3U\n\
//! #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\"\n\
//! low/index.m3u8\n\
//! #EXT-X-STREAM-INF:BANDWIDTH=2400000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\"\n\
//! high/index.m3u8\n";
//! let base = Url::parse("https://cdn.example/v/master.m3u8").unwrap();
//! let playlist = parse_master(master, &base, &M3u8Options::default()).unwrap();
//! assert_eq!(playlist.formats.len(), 2);
//! assert_eq!(playlist.formats[1].format.format_id, "hls-2400");
//! assert_eq!(playlist.formats[1].format.url, "https://cdn.example/v/high/index.m3u8");
//! assert_eq!(playlist.formats[1].format.height, Some(720));
//! ```

use super::codecs::parse_codecs;
pub use super::ByteRange;
use super::{FormatExtra, ManifestFormat};
use crate::error::{Error, Result};
use crate::model::{Format, NO_CODEC};
use crate::url::Url;
use regex::Regex;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

/// The attributes of one tag line: `KEY=value` pairs with the quotes of
/// quoted-string values removed (RFC 8216 section 4.2).
///
/// Sorted by key (a [`BTreeMap`]) so iteration is deterministic. Produced by
/// [`parse_attributes`]; the values borrow from the line.
pub type Attributes<'a> = BTreeMap<&'a str, &'a str>;

/// Knobs that decide how [`parse_master`] names the formats it produces.
///
/// They mirror the `m3u8_id` and `live` arguments of yt-dlp's
/// `_extract_m3u8_formats`; extractors that call yt-dlp with other ids use the
/// same here so `format_id`s match the Python Telluride.
///
/// ```
/// use telluride::formats::m3u8::M3u8Options;
/// let o = M3u8Options::default();
/// assert_eq!(o.m3u8_id.as_deref(), Some("hls"));
/// assert!(!o.live);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3u8Options {
    /// Prefix of every `format_id` (`hls-720`). yt-dlp extractors pass `hls`.
    /// `None` drops the prefix, leaving only the bitrate or rendition name.
    pub m3u8_id: Option<String>,
    /// Live streams keep the bare id (`hls`) because their bandwidth moves
    /// between refreshes: no bitrate suffix is appended to the variants.
    pub live: bool,
}

/// `m3u8_id` of `hls`, not live: the settings nearly every extractor uses.
impl Default for M3u8Options {
    fn default() -> Self {
        M3u8Options {
            m3u8_id: Some("hls".into()),
            live: false,
        }
    }
}

/// A subtitle rendition (`EXT-X-MEDIA:TYPE=SUBTITLES`) found in a master
/// playlist. These never become [`ManifestFormat`]s: they are listed apart so
/// the caller can offer them as subtitles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleTrack {
    /// Language tag, `und` when the playlist gives none.
    pub lang: String,
    /// Absolute URL of the subtitle (or its WebVTT playlist).
    pub url: String,
    /// `vtt` for playlists, else the URL's extension.
    pub ext: String,
}

/// What a master playlist offers, as returned by [`parse_master`].
#[derive(Debug, Clone, PartialEq)]
pub struct MasterPlaylist {
    /// One entry per variant stream and per alternate audio/video rendition.
    pub formats: Vec<ManifestFormat>,
    /// Subtitle renditions.
    pub subtitles: Vec<SubtitleTrack>,
    /// The text was a media playlist: `formats` holds the single format that
    /// is the playlist itself, as in yt-dlp.
    pub is_media_playlist: bool,
    /// FairPlay, PlayReady or Flash Access markers were found.
    pub has_drm: bool,
}

/// True when the text is a media playlist rather than a master playlist.
///
/// The test is the presence of `EXT-X-TARGETDURATION`, a tag RFC 8216 section
/// 4.3.3.1 makes mandatory in media playlists and forbids in master ones; it
/// is the same test yt-dlp applies.
///
/// ```
/// use telluride::formats::m3u8::is_media_playlist;
/// assert!(is_media_playlist("#EXTM3U\n#EXT-X-TARGETDURATION:6\n"));
/// assert!(!is_media_playlist("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nv.m3u8\n"));
/// ```
pub fn is_media_playlist(text: &str) -> bool {
    text.contains("#EXT-X-TARGETDURATION")
}

/// Parses the attribute list of a tag line (`KEY=value,KEY="quoted value"`,
/// RFC 8216 section 4.2) the way yt-dlp's
/// `parse_m3u8_attributes` does: a regex scan over the whole line, so junk
/// before, between or after pairs is skipped. Later keys win. Keys are
/// upper-case letters, digits and `-`; an unquoted value ends at `,`; a quoted
/// value may contain commas but not quotes, and may not be empty. Malformed
/// pairs are skipped, never an error.
///
/// ```
/// use telluride::formats::m3u8::parse_attributes;
/// let a = parse_attributes(r#"#EXT-X-STREAM-INF:BANDWIDTH=800000,CODECS="avc1.4d401e,mp4a.40.2""#);
/// assert_eq!(a["BANDWIDTH"], "800000");
/// assert_eq!(a["CODECS"], "avc1.4d401e,mp4a.40.2");
/// ```
pub fn parse_attributes(line: &str) -> Attributes<'_> {
    let b = line.as_bytes();
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < b.len() {
        match attribute_at(line, i) {
            Ok((key, value, next)) => {
                out.insert(key, value);
                i = next;
            }
            Err(resume) => i = resume.max(i + 1),
        }
    }
    out
}

/// Whether `c` may appear in an attribute name (`[A-Z0-9-]`).
fn is_key_byte(c: u8) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'-'
}

/// Tries `[A-Z0-9-]+=("[^"]+"|[^",]+)(,|$)` at `start`. On failure returns
/// where scanning may resume (every start inside the key run fails alike).
fn attribute_at(line: &str, start: usize) -> std::result::Result<(&str, &str, usize), usize> {
    let b = line.as_bytes();
    let mut j = start;
    while j < b.len() && is_key_byte(b[j]) {
        j += 1;
    }
    if j == start || b.get(j) != Some(&b'=') {
        return Err(j);
    }
    let v = j + 1;
    let (value_end, value_start, after) = if b.get(v) == Some(&b'"') {
        let close = line[v + 1..].find('"').map(|p| v + 1 + p).ok_or(j)?;
        if close == v + 1 {
            return Err(j);
        }
        (close, v + 1, close + 1)
    } else {
        let end = b[v.min(b.len())..]
            .iter()
            .position(|&c| c == b'"' || c == b',')
            .map_or(b.len(), |p| v + p);
        if end == v {
            return Err(j);
        }
        (end, v, end)
    };
    match b.get(after) {
        None => Ok((&line[start..j], &line[value_start..value_end], after)),
        Some(b',') => Ok((&line[start..j], &line[value_start..value_end], after + 1)),
        Some(_) => Err(j),
    }
}

/// Splits on `\n` and `\r` alike, so CRLF, LF and bare-CR playlists all work
/// (empty lines appear between the halves of a CRLF and are skipped by callers).
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\r'])
}

/// Strips a BOM and leading blanks and checks the `#EXTM3U` header; the
/// returned text is what the line scanners should see.
fn require_header(text: &str) -> Result<&str> {
    let head = text.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with("#EXTM3U") {
        Ok(head)
    } else {
        Err(Error::Parse("not an HLS playlist (no #EXTM3U)".into()))
    }
}

/// yt-dlp's `HlsFD._has_drm`.
fn has_drm(text: &str) -> bool {
    lines(text).any(|line| {
        line.contains("#EXT-X-FAXS-CM:")
            || ["#EXT-X-KEY:", "#EXT-X-SESSION-KEY:"].iter().any(|tag| {
                line.find(tag).is_some_and(|at| {
                    let rest = &line[at + tag.len()..];
                    rest.contains("URI=\"skd://")
                        || rest.contains("KEYFORMAT=\"com.apple.streamingkeydelivery\"")
                        || rest.contains("KEYFORMAT=\"com.microsoft.playready\"")
                })
            })
    })
}

/// `float_or_none`: finite numbers only (yt-dlp would crash on `nan`).
fn float_or_none(s: Option<&str>) -> Option<f64> {
    s.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|f| f.is_finite())
}

/// Looks up an attribute and treats an empty value as absent.
fn non_empty<'a>(s: Option<&&'a str>) -> Option<&'a str> {
    s.copied().filter(|v| !v.is_empty())
}

/// Joins the present, non-empty parts with `-` (how `format_id`s are built).
fn join_nonempty(parts: &[Option<&str>]) -> String {
    parts
        .iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("-")
}

/// Resolves a playlist reference to an absolute URL string: absolute
/// `http(s)` references are kept verbatim (after checking they parse),
/// anything else is joined to `base` per RFC 3986. `None` if unresolvable.
fn resolve(base: &Url, reference: &str) -> Option<String> {
    let r = reference.trim();
    let lower = r.get(..8).unwrap_or(r).to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        // Keep the text as written (yt-dlp does), but only if it is a URL.
        return Url::parse(r).ok().map(|_| r.to_string());
    }
    base.join(r).ok().map(|u| u.to_string())
}

/// Matches `WIDTHxHEIGHT` in `RESOLUTION`.
fn resolution_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\d+)[xX](\d+)").expect("constant regex is valid"))
}

/// Unified Streaming Platform URLs encode bitrates in the path
/// (`...audio=128000-video=2400000...`); yt-dlp reads `abr`/`vbr` from them.
fn usp_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"audio.*?(?:%3D|=)(\d+)(?:-video.*?(?:%3D|=)(\d+))?")
            .expect("constant regex is valid")
    })
}

/// Working state while a master playlist is turned into formats: the audio
/// and video rendition groups seen so far, and the formats collected.
/// `audio_group_of` runs parallel to `formats` and records which audio group
/// each format belongs to, for [`Ctx::rank_audio_groups`].
struct Ctx<'a> {
    base: &'a Url,
    opts: &'a M3u8Options,
    drm: bool,
    groups: HashMap<&'a str, Vec<Attributes<'a>>>,
    formats: Vec<ManifestFormat>,
    audio_group_of: Vec<Option<String>>,
    subtitles: Vec<SubtitleTrack>,
}

/// Parses a master playlist (or a media playlist, which yields one format
/// pointing at `base`, as in yt-dlp).
///
/// Each `EXT-X-STREAM-INF` + URI pair becomes a [`ManifestFormat`] whose
/// `format_id` is `<m3u8_id>-<name or kbit/s>`; `EXT-X-MEDIA` audio/video
/// renditions with a `URI` become formats of their own (`<id>-<group>-<name>`),
/// alternate audio (`DEFAULT=NO` or `AUTOSELECT=NO`) gets a
/// `source_preference` of -2 so it never wins by accident, and subtitle
/// renditions land in [`MasterPlaylist::subtitles`]. A variant whose
/// `AUDIO` group has its own URIs is video-only (`acodec` = `none`), to be
/// merged with the audio rendition by the downloader. A `PROGRESSIVE-URI`
/// adds an extra plain-HTTP format. Variants lacking a URI line are dropped.
///
/// Relative URIs resolve against `base`. When `text` is itself a media
/// playlist the result has one format pointing at `base` and
/// [`MasterPlaylist::is_media_playlist`] set.
///
/// # Errors
/// [`Error::Parse`] when the text does not start with `#EXTM3U` (a leading
/// BOM and blank space are tolerated).
///
/// # Examples
///
/// Alternate audio renditions and the video-only variants that use them:
///
/// ```
/// use telluride::formats::m3u8::{parse_master, M3u8Options};
/// use telluride::url::Url;
///
/// let text = "#EXTM3U\n\
/// #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"English\",LANGUAGE=\"en\",DEFAULT=YES,URI=\"audio.m3u8\"\n\
/// #EXT-X-STREAM-INF:BANDWIDTH=1000000,RESOLUTION=854x480,CODECS=\"avc1.4d401f,mp4a.40.2\",AUDIO=\"aud\"\n\
/// v480.m3u8\n";
/// let base = Url::parse("https://cdn.example/m/master.m3u8").unwrap();
/// let pl = parse_master(text, &base, &M3u8Options::default()).unwrap();
/// assert_eq!(pl.formats.len(), 2);
/// // The variant is video only: its audio is the rendition.
/// let video = pl.formats.iter().find(|f| f.format.height == Some(480)).unwrap();
/// assert_eq!(video.format.acodec, "none");
/// let audio = pl.formats.iter().find(|f| f.format.vcodec == "none").unwrap();
/// assert_eq!(audio.extra.language.as_deref(), Some("en"));
/// ```
///
/// A non-playlist is a typed error:
///
/// ```
/// use telluride::formats::m3u8::{parse_master, M3u8Options};
/// use telluride::url::Url;
/// let base = Url::parse("https://cdn.example/x").unwrap();
/// assert!(parse_master("<html>", &base, &M3u8Options::default()).is_err());
/// ```
pub fn parse_master(text: &str, base: &Url, opts: &M3u8Options) -> Result<MasterPlaylist> {
    let text = require_header(text)?;
    let drm = has_drm(text);
    let id = opts.m3u8_id.as_deref();
    if is_media_playlist(text) {
        let mut f = Format::new(join_nonempty(&[id]), base.to_string(), "mp4");
        f.protocol = Some("m3u8_native".into());
        let extra = FormatExtra {
            has_drm: drm,
            ..FormatExtra::default()
        };
        return Ok(MasterPlaylist {
            formats: vec![ManifestFormat { format: f, extra }],
            subtitles: Vec::new(),
            is_media_playlist: true,
            has_drm: drm,
        });
    }
    let mut cx = Ctx {
        base,
        opts,
        drm,
        groups: HashMap::new(),
        formats: Vec::new(),
        audio_group_of: Vec::new(),
        subtitles: Vec::new(),
    };
    // EXT-X-MEDIA first, so variants listed before their renditions still
    // see the audio groups.
    for line in lines(text).filter(|l| l.starts_with("#EXT-X-MEDIA:")) {
        cx.add_media(parse_attributes(line));
    }
    cx.add_variants(text);
    cx.rank_audio_groups();
    Ok(MasterPlaylist {
        formats: cx.formats,
        subtitles: cx.subtitles,
        is_media_playlist: false,
        has_drm: drm,
    })
}

impl<'a> Ctx<'a> {
    /// Records a format and, for audio-only renditions that are not
    /// alternates, the group it belongs to.
    fn push(&mut self, f: ManifestFormat, audio_group: Option<String>) {
        self.formats.push(f);
        self.audio_group_of.push(audio_group);
    }

    /// The [`FormatExtra`] every format of this playlist starts from.
    fn base_extra(&self) -> FormatExtra {
        FormatExtra {
            has_drm: self.drm,
            manifest_url: Some(self.base.to_string()),
            ..FormatExtra::default()
        }
    }

    /// Handles one `EXT-X-MEDIA` line. Requires `TYPE`, `GROUP-ID` and `NAME`
    /// (RFC 8216 section 4.3.4.1); subtitles go to the subtitle list, audio
    /// and video renditions with a `URI` become formats. Renditions without a
    /// `URI` are muxed into the variant and only recorded in `groups`.
    fn add_media(&mut self, media: Attributes<'a>) {
        let (Some(kind), Some(group), Some(name)) = (
            non_empty(media.get("TYPE")),
            non_empty(media.get("GROUP-ID")),
            non_empty(media.get("NAME")),
        ) else {
            return;
        };
        self.groups.entry(group).or_default().push(media.clone());
        if kind == "SUBTITLES" {
            self.add_subtitle(&media);
        }
        if kind != "VIDEO" && kind != "AUDIO" {
            return;
        }
        let Some(uri) = non_empty(media.get("URI")) else {
            return;
        };
        let Some(url) = resolve(self.base, uri) else {
            return;
        };
        let is_audio = kind == "AUDIO";
        let alternate =
            media.get("DEFAULT") == Some(&"NO") || media.get("AUTOSELECT") == Some(&"NO");
        let id = self.opts.m3u8_id.as_deref();
        let mut f = Format::new(
            join_nonempty(&[id, Some(group), Some(name)]),
            url,
            if is_audio { "m4a" } else { "mp4" },
        );
        f.protocol = Some("m3u8_native".into());
        f.format_note = Some(name.to_string());
        if is_audio {
            f.vcodec = NO_CODEC.into();
        }
        let mut extra = self.base_extra();
        extra.language = media.get("LANGUAGE").map(|s| (*s).to_string());
        if is_audio && alternate {
            extra.source_preference = Some(-2.0);
        }
        let group_id = (is_audio && !alternate).then(|| group.to_string());
        self.push(ManifestFormat { format: f, extra }, group_id);
    }

    /// Records a subtitle rendition; an `.m3u8` subtitle is a WebVTT playlist.
    fn add_subtitle(&mut self, media: &Attributes<'a>) {
        let Some(uri) = non_empty(media.get("URI")) else {
            return;
        };
        let Some(url) = resolve(self.base, uri) else {
            return;
        };
        let mut ext = extension_of(&url);
        if ext == "m3u8" {
            ext = "vtt".into();
        }
        let lang = non_empty(media.get("LANGUAGE")).unwrap_or("und");
        self.subtitles.push(SubtitleTrack {
            lang: lang.to_string(),
            url,
            ext,
        });
    }

    /// The human name of a variant: its `NAME`, else the name of the first
    /// rendition of its `VIDEO` group, else the group id.
    fn stream_name(&self, inf: &Attributes<'a>) -> Option<String> {
        if let Some(name) = non_empty(inf.get("NAME")) {
            return Some(name.to_string());
        }
        let group_id = non_empty(inf.get("VIDEO"))?;
        match self.groups.get(group_id).and_then(|g| g.first()) {
            None => Some(group_id.to_string()),
            Some(r) => Some(non_empty(r.get("NAME")).unwrap_or(group_id).to_string()),
        }
    }

    /// Walks the `EXT-X-STREAM-INF` / URI line pairs. The attribute line is
    /// remembered until the next non-comment line, which is the variant URI.
    fn add_variants(&mut self, text: &'a str) {
        let mut inf: Attributes<'a> = BTreeMap::new();
        for line in lines(text) {
            if line.starts_with("#EXT-X-STREAM-INF:") {
                inf = parse_attributes(line);
            } else if line.starts_with('#') || line.trim().is_empty() {
                continue;
            } else {
                if let Some(url) = resolve(self.base, line.trim()) {
                    self.add_variant(&inf, url);
                }
                inf = BTreeMap::new();
            }
        }
    }

    /// Builds the format for one variant: bitrate (`AVERAGE-BANDWIDTH`
    /// preferred over `BANDWIDTH`, bits to kbit/s), size, frame rate, codecs,
    /// the id, and the optional `PROGRESSIVE-URI` twin.
    fn add_variant(&mut self, inf: &Attributes<'a>, url: String) {
        let bw =
            non_empty(inf.get("AVERAGE-BANDWIDTH")).or_else(|| non_empty(inf.get("BANDWIDTH")));
        let tbr = float_or_none(bw).map(|v| v / 1000.0);
        let id = self.opts.m3u8_id.as_deref();
        let mut stream_part = None;
        if !self.opts.live {
            let name = self.stream_name(inf);
            let shown = match tbr.filter(|t| *t != 0.0) {
                Some(t) => format!("{}", t as i64),
                None => self.formats.len().to_string(),
            };
            stream_part = Some(name.unwrap_or(shown));
        }
        let mut f = Format::new(
            join_nonempty(&[id, stream_part.as_deref()]),
            url.clone(),
            "",
        );
        f.tbr = tbr;
        f.fps = float_or_none(inf.get("FRAME-RATE").copied());
        f.protocol = Some("m3u8_native".into());
        if let Some(c) = resolution_re().captures(inf.get("RESOLUTION").copied().unwrap_or("")) {
            f.width = c[1].parse().ok();
            f.height = c[2].parse().ok();
        }
        if let Some(c) = usp_re().captures(&url) {
            let kbps = |m: Option<regex::Match<'_>>| {
                m.and_then(|m| m.as_str().parse::<f64>().ok())
                    .map(|v| v / 1000.0)
            };
            f.abr = kbps(c.get(1));
            f.vbr = kbps(c.get(2));
        }
        let mut extra = self.base_extra();
        let codecs = non_empty(inf.get("CODECS")).and_then(parse_codecs);
        if let Some(c) = &codecs {
            f.vcodec.clone_from(&c.vcodec);
            f.acodec.clone_from(&c.acodec);
            extra.dynamic_range.clone_from(&c.dynamic_range);
        }
        if let Some(yt) = non_empty(inf.get("YT-EXT-AUDIO-CONTENT-ID")) {
            extra.language = yt.split('.').next().map(str::to_string);
        }
        let audio_group = self.audio_group_for(inf, codecs.is_some(), &mut f);
        f.ext = if f.vcodec == NO_CODEC { "m4a" } else { "mp4" }.into();
        let progressive = non_empty(inf.get("PROGRESSIVE-URI")).map(str::to_string);
        let http = progressive.map(|p| {
            let mut h = f.clone();
            h.format_id = f.format_id.replace("hls-", "http-");
            h.protocol = Some("http".into());
            h.url = p;
            h
        });
        let mut http_extra = extra.clone();
        http_extra.manifest_url = None;
        self.push(ManifestFormat { format: f, extra }, audio_group.clone());
        if let Some(h) = http {
            self.push(
                ManifestFormat {
                    format: h,
                    extra: http_extra,
                },
                audio_group,
            );
        }
    }

    /// A variant naming an audio group whose renditions have their own URI
    /// carries video only; without CODECS it stays a complete format.
    fn audio_group_for(
        &self,
        inf: &Attributes<'a>,
        has_codecs: bool,
        f: &mut Format,
    ) -> Option<String> {
        let gid = non_empty(inf.get("AUDIO"))?;
        if !has_codecs || f.vcodec == NO_CODEC {
            return None;
        }
        let has_uri = self
            .groups
            .get(gid)
            .and_then(|g| g.first())
            .is_some_and(|m| m.get("URI").is_some_and(|u| !u.is_empty()));
        if has_uri {
            f.acodec = NO_CODEC.into();
        }
        Some(gid.to_string())
    }

    /// Audio-only renditions with just a GROUP-ID get a source preference
    /// from the quality of the video variants that use the group
    /// (yt-dlp issue 11178).
    fn rank_audio_groups(&mut self) {
        let mut video: Vec<(f64, u32, &str)> = self
            .formats
            .iter()
            .zip(&self.audio_group_of)
            .filter(|(f, g)| f.format.vcodec != NO_CODEC && g.is_some())
            .map(|(f, g)| {
                (
                    f.format.tbr.unwrap_or(0.0),
                    f.format.width.unwrap_or(0),
                    g.as_deref().unwrap_or(""),
                )
            })
            .collect();
        video.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut order: Vec<String> = Vec::new();
        for (_, _, g) in video {
            if !order.iter().any(|o| o == g) {
                order.push(g.to_string());
            }
        }
        if order.len() < 2 {
            return;
        }
        let (low, high) = (order[0].clone(), order[order.len() - 1].clone());
        for (f, g) in self.formats.iter_mut().zip(&self.audio_group_of) {
            let Some(g) = g else { continue };
            if f.format.vcodec != NO_CODEC {
                continue;
            }
            f.extra.source_preference =
                Some(order.iter().position(|o| o == g).map_or(-1.0, |p| p as f64));
            let quality = if *g == low {
                Some("low")
            } else if *g == high {
                Some("high")
            } else {
                None
            };
            let note = f.format.format_note.take();
            let joined = [note.as_deref(), quality]
                .iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(", ");
            f.format.format_note = Some(joined).filter(|s| !s.is_empty());
        }
    }
}

/// yt-dlp's `determine_ext` for a URL, lower-cased (`unknown_video` when
/// there is none).
///
/// The query string is ignored; the extension must be alphanumeric.
///
/// ```
/// use telluride::formats::m3u8::extension_of;
/// assert_eq!(extension_of("https://x.example/a/b.VTT?token=1"), "vtt");
/// assert_eq!(extension_of("https://x.example/stream"), "unknown_video");
/// ```
pub fn extension_of(url: &str) -> String {
    let path = url.split('?').next().unwrap_or(url);
    match path.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            ext.to_ascii_lowercase()
        }
        _ => "unknown_video".into(),
    }
}

// ---------------------------------------------------------------------------
// Media playlists
// ---------------------------------------------------------------------------

/// One media segment, or an initialization section (duration 0), with the
/// state in force when it plays (key, discontinuity, active init section).
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    /// Absolute URL.
    pub url: String,
    /// Seconds, from `EXTINF` (0 when the tag is missing or invalid).
    pub duration: f64,
    /// Sub-range of the resource, when the playlist says so.
    pub byte_range: Option<ByteRange>,
    /// Media sequence number (playlist `EXT-X-MEDIA-SEQUENCE` + position).
    pub sequence: u64,
    /// Index into [`MediaPlaylist::keys`] of the key that encrypts it.
    pub key: Option<usize>,
    /// An `EXT-X-DISCONTINUITY` precedes this segment.
    pub discontinuity: bool,
    /// A different `EXT-X-MAP` than the playlist's [`MediaPlaylist::init`]
    /// becomes active at this segment.
    pub init_override: Option<Box<Segment>>,
}

/// The `METHOD` attribute of `EXT-X-KEY` (RFC 8216 section 4.3.2.4).
/// `METHOD=NONE` is not a variant: it clears the active key instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyMethod {
    /// AES-128 CBC with PKCS7 padding: the only method Telluride decrypts.
    Aes128,
    /// `SAMPLE-AES` and friends: flagged, not supported.
    SampleAes,
    /// Anything else the playlist names.
    Other(String),
}

/// An `EXT-X-KEY` with a method other than `NONE`: how to fetch and apply
/// the decryption key of the segments that follow it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Encryption method.
    pub method: KeyMethod,
    /// Absolute URL of the key, when given.
    pub uri: Option<String>,
    /// Explicit 128-bit IV, big-endian; `None` means "use the sequence".
    pub iv: Option<[u8; 16]>,
    /// `KEYFORMAT`; `identity` when absent.
    pub key_format: String,
}

impl Key {
    /// True for AES-128 with the plain `identity` key format: the only
    /// combination the downloader can decrypt. DRM key formats (FairPlay,
    /// PlayReady, Widevine) are not supported.
    ///
    /// ```
    /// use telluride::formats::m3u8::{Key, KeyMethod};
    /// let k = Key {
    ///     method: KeyMethod::Aes128,
    ///     uri: Some("https://k.example/key".into()),
    ///     iv: None,
    ///     key_format: "identity".into(),
    /// };
    /// assert!(k.is_supported());
    /// ```
    pub fn is_supported(&self) -> bool {
        self.method == KeyMethod::Aes128 && self.key_format == "identity"
    }
}

/// A parsed media playlist, as returned by [`parse_media`]: everything the
/// downloader needs to fetch, decrypt and concatenate the stream.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaPlaylist {
    /// Media segments in order.
    pub segments: Vec<Segment>,
    /// The first `EXT-X-MAP` (fMP4 initialization section).
    pub init: Option<Segment>,
    /// Every key the playlist activates, in order (rotation adds entries).
    pub keys: Vec<Key>,
    /// No `EXT-X-ENDLIST` and not a VOD playlist: segments keep arriving.
    pub live: bool,
    /// Sum of the segment durations in seconds.
    pub total_duration: f64,
    /// `EXT-X-TARGETDURATION`.
    pub target_duration: Option<f64>,
    /// `EXT-X-MEDIA-SEQUENCE` (0 when absent).
    pub media_sequence: u64,
    /// Some key cannot be decrypted by us (SAMPLE-AES, vendor key formats).
    pub unsupported_encryption: bool,
    /// FairPlay, PlayReady or Flash Access markers were found.
    pub has_drm: bool,
}

impl MediaPlaylist {
    /// The key that encrypts `segment`, if any (`None` for clear segments
    /// and for keys switched off with `METHOD=NONE`).
    pub fn key_for(&self, segment: &Segment) -> Option<&Key> {
        segment.key.and_then(|i| self.keys.get(i))
    }

    /// The AES IV of `segment`: the key's explicit IV, else the segment's
    /// media sequence number as a big-endian 128-bit integer (RFC 8216
    /// section 5.2). `None` when the segment is not encrypted.
    ///
    /// ```
    /// use telluride::formats::m3u8::parse_media;
    /// use telluride::url::Url;
    /// let text = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:7\n\
    /// #EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\"\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n";
    /// let base = Url::parse("https://cdn.example/p/index.m3u8").unwrap();
    /// let pl = parse_media(text, &base).unwrap();
    /// let iv = pl.iv_for(&pl.segments[0]).unwrap();
    /// assert_eq!(iv[15], 7); // the media sequence number, big-endian
    /// ```
    pub fn iv_for(&self, segment: &Segment) -> Option<[u8; 16]> {
        let key = self.key_for(segment)?;
        Some(key.iv.unwrap_or_else(|| {
            let mut iv = [0u8; 16];
            iv[8..].copy_from_slice(&segment.sequence.to_be_bytes());
            iv
        }))
    }
}

/// Longest `EXTINF` duration accepted, so sums stay finite.
const MAX_SEGMENT_SECONDS: f64 = 1.0e9;

/// The value after `TAG:` when `line` is exactly that tag.
fn tag_value<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    line.strip_prefix(tag)?.strip_prefix(':')
}

/// The duration of `EXTINF:<duration>,<title>`; invalid, negative or
/// non-finite values become 0 and huge ones are clamped (never an error).
fn parse_extinf(value: &str) -> f64 {
    let d = value.split(',').next().unwrap_or("").trim();
    d.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map_or(0.0, |v| v.min(MAX_SEGMENT_SECONDS))
}

/// `length[@offset]`.
fn parse_byte_range(value: &str) -> Option<(u64, Option<u64>)> {
    let (len, off) = match value.trim().trim_matches('"').split_once('@') {
        Some((l, o)) => (l, Some(o)),
        None => (value.trim().trim_matches('"'), None),
    };
    let length = len.trim().parse().ok()?;
    let offset = match off {
        Some(o) => Some(o.trim().parse().ok()?),
        None => None,
    };
    Some((length, offset))
}

/// `0x...` of at most 32 hex digits, left-padded to 16 bytes.
fn parse_iv(value: &str) -> Option<[u8; 16]> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))?;
    if hex.is_empty() || hex.len() > 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let padded = format!("{hex:0>32}");
    let mut iv = [0u8; 16];
    for (i, byte) in iv.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&padded[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(iv)
}

/// Parser state for [`parse_media`]: tags like `EXTINF` and `EXT-X-BYTERANGE`
/// apply to the *next* URI line, so they wait here until it arrives. `last_end`
/// implements the "offset omitted: continue after the previous range of the
/// same resource" rule of RFC 8216 section 4.3.2.2.
struct MediaState<'a> {
    base: &'a Url,
    out: MediaPlaylist,
    duration: Option<f64>,
    range: Option<(u64, Option<u64>)>,
    last_end: Option<(String, u64)>,
    key: Option<usize>,
    discontinuity: bool,
    pending_map: Option<Segment>,
    ended: bool,
    vod: bool,
}

impl MediaState<'_> {
    /// Resolves a segment reference or fails with a bounded error message.
    fn absolute(&self, reference: &str) -> Result<String> {
        resolve(self.base, reference).ok_or_else(|| {
            Error::Parse(format!(
                "bad URI in playlist: {}",
                crate::util::truncate_for_log(reference, 100)
            ))
        })
    }

    /// Applies a byte range to `url`, continuing the previous range of the
    /// same resource when the offset is omitted.
    fn range_for(&mut self, url: &str, range: Option<(u64, Option<u64>)>) -> Option<ByteRange> {
        let (length, offset) = range?;
        let start = offset.unwrap_or_else(|| match &self.last_end {
            Some((u, end)) if u == url => *end,
            _ => 0,
        });
        self.last_end = Some((url.to_string(), start.saturating_add(length)));
        Some(ByteRange {
            offset: start,
            length,
        })
    }

    /// Handles `EXT-X-KEY`: records a new key, or clears the active one for
    /// `METHOD=NONE`. A key we cannot decrypt sets `unsupported_encryption`.
    fn key_tag(&mut self, line: &str) -> Result<()> {
        let attrs = parse_attributes(line);
        let method = match attrs.get("METHOD").copied() {
            None | Some("NONE") => {
                if attrs.contains_key("METHOD") {
                    self.key = None;
                }
                return Ok(());
            }
            Some("AES-128") => KeyMethod::Aes128,
            Some("SAMPLE-AES") | Some("SAMPLE-AES-CTR") | Some("SAMPLE-AES-CENC") => {
                KeyMethod::SampleAes
            }
            Some(other) => KeyMethod::Other(other.to_string()),
        };
        let uri = non_empty(attrs.get("URI")).map(|u| self.absolute_key_uri(u));
        if method == KeyMethod::Aes128 && uri.is_none() {
            return Err(Error::Parse("EXT-X-KEY AES-128 without URI".into()));
        }
        let iv = match non_empty(attrs.get("IV")) {
            Some(v) => Some(
                parse_iv(v).ok_or_else(|| Error::Parse("EXT-X-KEY has an invalid IV".into()))?,
            ),
            None => None,
        };
        let key = Key {
            method,
            uri,
            iv,
            key_format: non_empty(attrs.get("KEYFORMAT"))
                .unwrap_or("identity")
                .to_string(),
        };
        if !key.is_supported() {
            self.out.unsupported_encryption = true;
        }
        self.out.keys.push(key);
        self.key = Some(self.out.keys.len() - 1);
        Ok(())
    }

    /// Key URIs such as `skd://...` are not HTTP and stay as written.
    fn absolute_key_uri(&self, uri: &str) -> String {
        resolve(self.base, uri).unwrap_or_else(|| uri.to_string())
    }

    /// Handles `EXT-X-MAP`. The first becomes the playlist's init section; a
    /// different later one is attached to the next segment as an override.
    fn map_tag(&mut self, line: &str) -> Result<()> {
        let attrs = parse_attributes(line);
        let uri = non_empty(attrs.get("URI"))
            .ok_or_else(|| Error::Parse("EXT-X-MAP without URI".into()))?;
        let url = self.absolute(uri)?;
        let range = non_empty(attrs.get("BYTERANGE")).and_then(parse_byte_range);
        let range = range.map(|(l, o)| (l, Some(o.unwrap_or(0))));
        let byte_range = self.range_for(&url, range);
        let init = Segment {
            url,
            duration: 0.0,
            byte_range,
            sequence: 0,
            key: self.key,
            discontinuity: false,
            init_override: None,
        };
        if self.out.init.is_none() {
            self.out.init = Some(init);
        } else if self.out.init.as_ref() != Some(&init) {
            self.pending_map = Some(init);
        }
        Ok(())
    }

    /// Emits the segment for a URI line, consuming the pending tags.
    fn segment(&mut self, line: &str) -> Result<()> {
        if self.out.segments.len() >= super::MAX_SEGMENTS {
            return Err(Error::Parse("playlist has too many segments".into()));
        }
        let url = self.absolute(line.trim())?;
        let range = self.range.take();
        let byte_range = self.range_for(&url, range);
        let sequence = self
            .out
            .media_sequence
            .saturating_add(self.out.segments.len() as u64);
        let duration = self.duration.take().unwrap_or(0.0);
        self.out.total_duration += duration;
        self.out.segments.push(Segment {
            url,
            duration,
            byte_range,
            sequence,
            key: self.key,
            discontinuity: std::mem::take(&mut self.discontinuity),
            init_override: self.pending_map.take().map(Box::new),
        });
        Ok(())
    }

    /// Dispatches one `#` line; unknown tags and comments are ignored.
    fn tag(&mut self, line: &str) -> Result<()> {
        if let Some(v) = tag_value(line, "#EXTINF") {
            self.duration = Some(parse_extinf(v));
        } else if let Some(v) = tag_value(line, "#EXT-X-BYTERANGE") {
            self.range = parse_byte_range(v);
        } else if line.starts_with("#EXT-X-KEY:") {
            self.key_tag(line)?;
        } else if line.starts_with("#EXT-X-MAP:") {
            self.map_tag(line)?;
        } else if line == "#EXT-X-DISCONTINUITY" {
            self.discontinuity = true;
        } else if line.trim_end() == "#EXT-X-ENDLIST" {
            self.ended = true;
        } else if let Some(v) = tag_value(line, "#EXT-X-MEDIA-SEQUENCE") {
            // Only meaningful before the first segment.
            if self.out.segments.is_empty() {
                self.out.media_sequence = v.trim().parse().unwrap_or(0);
            }
        } else if let Some(v) = tag_value(line, "#EXT-X-TARGETDURATION") {
            self.out.target_duration = v
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|d| d.is_finite() && *d >= 0.0);
        } else if let Some(v) = tag_value(line, "#EXT-X-PLAYLIST-TYPE") {
            self.vod = v.trim() == "VOD";
        }
        Ok(())
    }
}

/// Parses a media playlist: segments with durations, byte ranges, keys and
/// the fMP4 init section.
///
/// Key rotation is kept: every `EXT-X-KEY` adds an entry to
/// [`MediaPlaylist::keys`] and each segment points at the key active for
/// it. `METHOD=NONE` switches encryption off again. [`MediaPlaylist::live`]
/// is set when there is no `EXT-X-ENDLIST` and the playlist type is not
/// `VOD`.
///
/// # Errors
/// [`Error::Parse`] when the text is not a playlist, is a master playlist,
/// has an AES-128 key without URI or with a malformed IV, an `EXT-X-MAP`
/// without URI, a segment URI that cannot be resolved, or more than
/// [`super::MAX_SEGMENTS`] segments.
///
/// # Examples
///
/// ```
/// use telluride::formats::m3u8::parse_media;
/// use telluride::url::Url;
///
/// let text = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n\
/// #EXT-X-MAP:URI=\"init.mp4\"\n\
/// #EXTINF:6.0,\nseg0.m4s\n#EXTINF:5.5,\nseg1.m4s\n#EXT-X-ENDLIST\n";
/// let base = Url::parse("https://cdn.example/v/index.m3u8").unwrap();
/// let pl = parse_media(text, &base).unwrap();
/// assert_eq!(pl.segments.len(), 2);
/// assert_eq!(pl.segments[1].url, "https://cdn.example/v/seg1.m4s");
/// assert_eq!(pl.init.as_ref().unwrap().url, "https://cdn.example/v/init.mp4");
/// assert!((pl.total_duration - 11.5).abs() < 1e-9);
/// assert!(!pl.live);
/// ```
pub fn parse_media(text: &str, base: &Url) -> Result<MediaPlaylist> {
    let text = require_header(text)?;
    if !is_media_playlist(text) && text.contains("#EXT-X-STREAM-INF") {
        return Err(Error::Parse(
            "master playlist where a media playlist was expected".into(),
        ));
    }
    let mut st = MediaState {
        base,
        out: MediaPlaylist {
            has_drm: has_drm(text),
            ..MediaPlaylist::default()
        },
        duration: None,
        range: None,
        last_end: None,
        key: None,
        discontinuity: false,
        pending_map: None,
        ended: false,
        vod: false,
    };
    for raw in lines(text) {
        let line = raw.trim_end();
        if line.starts_with('#') {
            st.tag(line)?;
        } else if !line.trim().is_empty() {
            st.segment(line)?;
        }
    }
    st.out.live = !st.ended && !st.vod;
    Ok(st.out)
}
