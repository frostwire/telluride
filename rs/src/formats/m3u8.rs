//! HLS (`.m3u8`) playlists.
//!
//! [`parse_master`] ports yt-dlp's `_parse_m3u8_formats_and_subtitles`: it
//! turns a master playlist into [`ManifestFormat`]s with the same
//! `format_id`, bitrate, resolution and codec fields. Media playlists are
//! handled by [`parse_media`] (segments, keys, init sections).
//!
//! Both functions take the playlist text and the URL it was fetched from
//! (relative URIs resolve against it), return typed errors and never panic,
//! whatever bytes the server sent.

use super::codecs::parse_codecs;
use super::{FormatExtra, ManifestFormat};
use crate::error::{Error, Result};
use crate::model::{Format, NO_CODEC};
use crate::url::Url;
use regex::Regex;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

/// The attributes of one tag line, `KEY=value` pairs (quotes removed).
pub type Attributes<'a> = BTreeMap<&'a str, &'a str>;

/// How the master playlist is turned into formats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3u8Options {
    /// Prefix of every `format_id` (`hls-720`). yt-dlp extractors pass `hls`.
    pub m3u8_id: Option<String>,
    /// Live streams keep the bare id (`hls`) because their bandwidth moves.
    pub live: bool,
}

impl Default for M3u8Options {
    fn default() -> Self {
        M3u8Options {
            m3u8_id: Some("hls".into()),
            live: false,
        }
    }
}

/// A subtitle rendition (`EXT-X-MEDIA:TYPE=SUBTITLES`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleTrack {
    /// Language tag, `und` when the playlist gives none.
    pub lang: String,
    /// Absolute URL of the subtitle (or its WebVTT playlist).
    pub url: String,
    /// `vtt` for playlists, else the URL's extension.
    pub ext: String,
}

/// What a master playlist offers.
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

/// True when the text has the tag only media playlists carry.
pub fn is_media_playlist(text: &str) -> bool {
    text.contains("#EXT-X-TARGETDURATION")
}

/// Parses `KEY=value,KEY="quoted value"` the way yt-dlp's
/// `parse_m3u8_attributes` does: a regex scan over the whole line, so junk
/// before, between or after pairs is skipped. Later keys win.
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

fn non_empty<'a>(s: Option<&&'a str>) -> Option<&'a str> {
    s.copied().filter(|v| !v.is_empty())
}

fn join_nonempty(parts: &[Option<&str>]) -> String {
    parts
        .iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("-")
}

fn resolve(base: &Url, reference: &str) -> Option<String> {
    let r = reference.trim();
    let lower = r.get(..8).unwrap_or(r).to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(r.to_string());
    }
    base.join(r).ok().map(|u| u.to_string())
}

fn resolution_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\d+)[xX](\d+)").expect("constant regex is valid"))
}

fn usp_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"audio.*?(?:%3D|=)(\d+)(?:-video.*?(?:%3D|=)(\d+))?")
            .expect("constant regex is valid")
    })
}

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
/// # Errors
/// [`Error::Parse`] when the text does not start with `#EXTM3U`.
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
    fn push(&mut self, f: ManifestFormat, audio_group: Option<String>) {
        self.formats.push(f);
        self.audio_group_of.push(audio_group);
    }

    fn base_extra(&self) -> FormatExtra {
        FormatExtra {
            has_drm: self.drm,
            manifest_url: Some(self.base.to_string()),
            ..FormatExtra::default()
        }
    }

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
pub fn extension_of(url: &str) -> String {
    let path = url.split('?').next().unwrap_or(url);
    match path.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            ext.to_ascii_lowercase()
        }
        _ => "unknown_video".into(),
    }
}
