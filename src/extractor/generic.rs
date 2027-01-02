//! The fallback extractor: direct media links and pages that embed a video in a standard way.
//!
//! # URLs handled
//!
//! Every URL ([`Generic::suitable`](super::Extractor::suitable) is always `true`). It is
//! registered last, so it only sees what no site extractor claimed: a direct file link such as
//! `https://host.example/clip.mp4`, or any page such as `https://blog.example/post/42`.
//!
//! # How it extracts
//!
//! 1. **Extension shortcut.** When the URL path ends in a known media extension (`mp4`, `webm`,
//!    `mp3`, `m3u8`, `mpd`, ...) no request is made: the URL itself is the one format
//!    (`format_id` `direct`). The title is the file stem.
//! 2. **Content type.** Otherwise the page is fetched; if the server answers with a media MIME
//!    type (see [`ext_from_mime`]), the final URL after redirects is the one format.
//!    For binary downloads, check the final URL, filename header and file signature in order.
//! 3. **Page scraping** ([`scrape_page`]): a KVS player (`crate::kvs`) first, then `og:video`
//!    and player-card meta tags, `<video>`/`<audio>`/`<source>` elements and JSON-LD
//!    `contentUrl`. If none yield a known format, try each JSON-LD object's `video`
//!    before untyped media tags. Relative links are resolved against the page. Title, thumbnail,
//!    description and upload date come from Open Graph / JSON-LD metadata.
//!
//! # Limits and failure modes
//!
//! It cannot run JavaScript, so players that build their source in script are invisible to it.
//! When a page has no media reference the user sees [`Error::Unsupported`] ("Unsupported URL").
//! HTTP errors and Cloudflare bot checks surface as the errors [`crate::http::get_ok`] produces.
//!
//! # What `Info` contains
//!
//! `extractor` is `generic`, `extractor_key` is `Generic`, `id` is the last path segment
//! without extension, `formats` are the media links in page order (`generic-0`, `generic-1`,
//! ...), with codecs left `unknown` (audio-only extensions get `vcodec` `none`). Plaintext
//! `http://` duplicates of an `https://` link are dropped.
//!
//! Not a port of yt-dlp's `generic.py` as a whole; only the KVS helpers are (see
//! `docs/PORTED.tsv`).
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::generic::{scrape_page, Generic};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! assert!(Generic.suitable(&Url::parse("https://anything.example/x").unwrap()));
//!
//! let page_url = Url::parse("https://blog.example/post/42").unwrap();
//! let page = r#"<meta property="og:title" content="Hello">
//!               <video><source src="/media/hello.mp4" type="video/mp4"></video>"#;
//! let info = scrape_page(&page_url, page).unwrap();
//! assert_eq!(info.title, "Hello");
//! assert_eq!(info.formats[0].url, "https://blog.example/media/hello.mp4");
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_page_ok, is_binary_type, media_kind, MediaKind, Request};
use crate::model::{Extracted, Format, Info, NO_CODEC};
use crate::probe::{classify, Served};
use crate::url::Url;
use crate::util::{clean_text, unified_date};

/// Accepts every URL; registered last, so it is the fallback when no site extractor matches.
pub struct Generic;

/// Extensions treated as audio-only (their `vcodec` is `none`).
const AUDIO_EXTS: &[&str] = &[
    "mp3", "m4a", "aac", "ogg", "oga", "opus", "flac", "wav", "weba",
];
/// Extensions treated as video containers.
const VIDEO_EXTS: &[&str] = &[
    "mp4", "webm", "mkv", "mov", "m4v", "avi", "flv", "ogv", "ts", "3gp",
];

/// Lower-cased extension of the URL path, without the dot.
///
/// Returns `None` when the last path segment has no dot, or the suffix is empty, longer than
/// five characters or not alphanumeric (so a segment like `v1.2-final-release` is not mistaken for
/// a file extension).
///
/// # Examples
///
/// ```
/// use telluride::extractor::generic::path_extension;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://h.example/dir/Clip.MP4?x=1").unwrap();
/// assert_eq!(path_extension(&u).as_deref(), Some("mp4"));
/// let none = Url::parse("https://h.example/dir/watch").unwrap();
/// assert_eq!(path_extension(&none), None);
/// ```
pub fn path_extension(url: &Url) -> Option<String> {
    file_extension(&url.path)
}

fn file_extension(seg: &str) -> Option<String> {
    let (_, ext) = seg.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| ext.to_ascii_lowercase())
}

/// Returns only a known media extension from a Content-Disposition filename.
/// The server's choice of name never supplies a path, title or id.
///
/// ```
/// use telluride::extractor::generic::disposition_extension;
/// let ext = disposition_extension("attachment; filename=\"clip.MP4\"");
/// assert_eq!(ext.as_deref(), Some("mp4"));
/// assert_eq!(disposition_extension("attachment; filename=setup.zip"), None);
/// ```
pub fn disposition_extension(header: &str) -> Option<String> {
    let mut quoted = false;
    let mut escaped = false;
    let fields = header.split(|c| {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        }
        c == ';' && !quoted
    });
    let media_ext = |name: &str| file_extension(name).filter(|e| is_media_ext(e));
    let mut fallback = None;
    for field in fields.skip(1) {
        let Some((key, value)) = field.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if key.trim().eq_ignore_ascii_case("filename*") {
            let Some(encoded) = value.splitn(3, '\'').nth(2) else {
                continue;
            };
            return media_ext(&crate::url::percent_decode(encoded));
        } else if key.trim().eq_ignore_ascii_case("filename") {
            fallback = value
                .strip_prefix('"')
                .map_or(Some(value), |v| v.strip_suffix('"'));
        }
    }
    fallback.and_then(media_ext)
}

fn sniff_extension(served: Served, body: &[u8]) -> Option<String> {
    use crate::container::{sniff, Family};
    let ext = match served {
        Served::Playlist => "m3u8",
        Served::Dash => "mpd",
        Served::Media => match sniff(body)? {
            Family::Mp4 => "mp4",
            Family::Matroska => "mkv",
        },
        Served::Page => return None,
    };
    Some(ext.into())
}

/// Maps a media MIME type to a container extension (`m3u8`/`mpd` for streaming manifests).
///
/// Parameters after `;` and case are ignored. Unknown or non-media types give `None`.
///
/// # Examples
///
/// ```
/// use telluride::extractor::generic::ext_from_mime;
///
/// assert_eq!(ext_from_mime("video/mp4; codecs=\"avc1\""), Some("mp4"));
/// assert_eq!(ext_from_mime("Application/Vnd.Apple.MPEGURL"), Some("m3u8"));
/// assert_eq!(ext_from_mime("text/html"), None);
/// ```
pub fn ext_from_mime(mime: &str) -> Option<&'static str> {
    let m = mime.split(';').next()?.trim().to_ascii_lowercase();
    Some(match m.as_str() {
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "video/x-matroska" => "mkv",
        "video/ogg" => "ogv",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" => "flac",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/webm" => "weba",
        "application/vnd.apple.mpegurl"
        | "application/x-mpegurl"
        | "audio/mpegurl"
        | "audio/x-mpegurl" => "m3u8",
        "application/dash+xml" => "mpd",
        _ => return None,
    })
}

fn is_media_ext(ext: &str) -> bool {
    AUDIO_EXTS.contains(&ext) || VIDEO_EXTS.contains(&ext) || matches!(ext, "m3u8" | "mpd")
}

/// The extension for audio or video of a type that [`ext_from_mime`] does not list: its subtype
/// when files may be saved with it (`video/x-flv`), otherwise a common one of that kind.
fn unlisted_ext(mime: &str, kind: &MediaKind) -> String {
    let essence = mime.split(';').next().unwrap_or(mime).trim();
    let subtype = essence
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = subtype.strip_prefix("x-").unwrap_or(&subtype);
    if crate::scrape::is_media_ext(ext) {
        return ext.to_string();
    }
    match kind {
        MediaKind::Audio => "m4a".to_string(),
        MediaKind::Video => "mp4".to_string(),
    }
}

/// One direct-link [`Format`]; codecs are `unknown` because nothing was probed.
fn format_for(id: String, url: &Url, ext: &str) -> Format {
    let mut f = Format::new(id, url.to_string(), ext);
    let audio_only = AUDIO_EXTS.contains(&ext);
    f.vcodec = if audio_only {
        NO_CODEC.into()
    } else {
        "unknown".into()
    };
    f.acodec = "unknown".into();
    f.protocol = Some(match ext {
        "m3u8" => "m3u8_native".to_string(),
        "mpd" => "http_dash_segments".to_string(),
        _ => url.scheme.clone(),
    });
    f
}

fn id_from_url(url: &Url) -> String {
    let seg = url.last_segment().unwrap_or_else(|| url.host.clone());
    seg.rsplit_once('.')
        .map_or(seg.clone(), |(stem, _)| stem.to_string())
}

/// An [`Info`] for a single direct link; the title falls back to the id (file stem).
fn direct(url: &Url, ext: &str, title: Option<String>) -> Info {
    let id = id_from_url(url);
    Info {
        title: title.unwrap_or_else(|| id.clone()),
        id,
        ext: ext.to_string(),
        extractor: "generic".into(),
        extractor_key: "Generic".into(),
        webpage_url: url.to_string(),
        formats: vec![format_for("direct".into(), url, ext)],
        ..Info::default()
    }
}

impl Extractor for Generic {
    fn key(&self) -> &'static str {
        "Generic"
    }

    fn suitable(&self, _url: &Url) -> bool {
        true
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        if let Some(ext) = path_extension(url).filter(|e| is_media_ext(e)) {
            return Ok(Extracted::Video(Box::new(direct(url, &ext, None))));
        }
        let resp = get_page_ok(ctx.fetcher, &Request::get(url.to_string()))?;
        let final_url = Url::parse(&resp.final_url).unwrap_or_else(|_| url.clone());
        let content_type = resp.header("content-type").unwrap_or("");
        if let Some(ext) = ext_from_mime(content_type) {
            return Ok(Extracted::Video(Box::new(direct(&final_url, ext, None))));
        }
        if let Some(kind) = media_kind(content_type) {
            let mut info = direct(&final_url, &unlisted_ext(content_type, &kind), None);
            if matches!(kind, MediaKind::Audio) {
                info.formats[0].vcodec = NO_CODEC.into();
            }
            return Ok(Extracted::Video(Box::new(info)));
        }
        if is_binary_type(content_type) {
            let served = classify(None, &resp.body);
            if served != Served::Page {
                let ext = path_extension(&final_url)
                    .filter(|e| is_media_ext(e))
                    .or_else(|| {
                        resp.header("content-disposition")
                            .and_then(disposition_extension)
                    })
                    .or_else(|| sniff_extension(served, &resp.body))
                    .ok_or_else(|| Error::Unsupported(url.to_string()))?;
                return Ok(Extracted::Video(Box::new(direct(&final_url, &ext, None))));
            }
        }
        let page = resp.text();
        scrape_page(&final_url, &page)
            .map(|i| Extracted::Video(Box::new(i)))
            .ok_or_else(|| Error::Unsupported(url.to_string()))
    }
}

/// Builds an [`Info`] from the media references in an HTML page, or `None`
/// when there are none.
///
/// Sources are tried in this order and de-duplicated by URL: the KVS player, `og:video*` /
/// player-card and `og:audio` meta tags, `<video>`/`<audio>`/`<source>` elements, JSON-LD
/// `contentUrl`. Only HTTP(S) links with a known extension or MIME type count at first.
/// If none qualify, try the first usable `contentUrl` in each JSON-LD `video` property.
/// Finally, trust media tags and let the core probe their links.
/// Other extractors reuse this for sites that follow the
/// conventions (see [`example_site`](super::example_site)).
///
/// # Examples
///
/// ```
/// use telluride::extractor::generic::scrape_page;
/// use telluride::url::Url;
///
/// let url = Url::parse("https://site.example/watch/7").unwrap();
/// assert!(scrape_page(&url, "<html><p>no video</p></html>").is_none());
///
/// let page = r#"<meta property="og:video" content="http://cdn.example/a.mp4">
///               <meta property="og:video:secure_url" content="https://cdn.example/a.mp4">"#;
/// let info = scrape_page(&url, page).unwrap();
/// // The http copy of the same file is dropped.
/// assert_eq!(info.formats.len(), 1);
/// assert_eq!(info.formats[0].url, "https://cdn.example/a.mp4");
/// ```
pub fn scrape_page(page_url: &Url, page: &str) -> Option<Info> {
    // KVS first (as yt-dlp does, before JSON-LD): its plain contentUrl is a trap
    if let Some(info) = crate::kvs::scrape(page_url, page) {
        return Some(info);
    }
    let mut candidates = Vec::new();
    for key in [
        "og:video:secure_url",
        "og:video:url",
        "og:video",
        "twitter:player:stream",
        "og:audio",
    ] {
        if let Some(v) = html::meta_content(page, &[key]) {
            candidates.push((v, None));
        }
    }
    candidates.extend(
        html::media_sources(page)
            .into_iter()
            .map(|s| (s.url, Some((s.mime, s.is_audio)))),
    );
    fn content_url(ld: &serde_json::Value) -> Option<&str> {
        ld.get("contentUrl")?.as_str()
    }
    let objects = html::json_ld(page);
    for u in objects.iter().filter_map(content_url) {
        candidates.push((u.to_string(), None));
    }
    let resolve = |raw: &str, check_scheme: bool| {
        // A colon in the first segment denotes a scheme. Joining would turn
        // opaque URLs such as DATA: into paths on the page's host.
        let u = if check_scheme
            && raw
                .split_once(':')
                .is_some_and(|(prefix, _)| !prefix.contains(['/', '?', '#']))
        {
            Url::parse(raw)
        } else {
            page_url.join(raw)
        }
        .ok()?;
        if !matches!(u.scheme.as_str(), "http" | "https") {
            return None;
        }
        let ext = path_extension(&u).filter(|e| is_media_ext(e));
        Some((u, ext))
    };
    let mut formats = Vec::new();
    let mut fallback = Vec::new();
    for (raw, tag) in candidates {
        let Some((u, ext)) = resolve(&raw, tag.is_some()) else {
            continue;
        };
        let mime = tag.as_ref().and_then(|(mime, _)| mime.as_deref());
        let ext = ext.or_else(|| mime.and_then(ext_from_mime).map(str::to_string));
        if let Some(ext) = ext {
            add_format(&mut formats, &u, &ext, false);
        } else if let Some((mime, is_audio)) = tag {
            fallback.push((u, mime, is_audio));
        }
    }
    let mut typed_fallback = false;
    if formats.is_empty() && !fallback.is_empty() {
        let mut page = page_url.clone();
        page.fragment = None;
        fallback.retain_mut(|(u, mime, _)| {
            let fragment = u.fragment.take();
            if *u == page {
                return false;
            }
            u.fragment = fragment;
            typed_fallback |= mime.as_deref().and_then(media_kind).is_some();
            true
        });
    }
    if formats.is_empty() && !typed_fallback {
        for video in objects.iter().filter_map(|ld| ld.get("video")) {
            // Array entries are separate videos, not qualities of the same clip.
            let entries = match video {
                serde_json::Value::Array(items) => items.as_slice(),
                one => std::slice::from_ref(one),
            };
            for raw in entries.iter().filter_map(content_url) {
                if let Some((u, Some(ext))) = resolve(raw, true) {
                    add_format(&mut formats, &u, &ext, false);
                    break;
                }
            }
        }
    }
    if formats.is_empty() {
        for (u, mime, is_audio) in fallback {
            let mime = mime.as_deref().unwrap_or_default();
            if mime
                .split_once('/')
                .is_some_and(|(kind, _)| kind.trim().eq_ignore_ascii_case("image"))
            {
                continue;
            }
            let kind = media_kind(mime);
            let ext = match &kind {
                Some(kind) => unlisted_ext(mime, kind),
                None if is_audio => "m4a".into(),
                None => "mp4".into(),
            };
            add_format(
                &mut formats,
                &u,
                &ext,
                is_audio || matches!(kind, Some(MediaKind::Audio)),
            );
        }
    }
    drop_insecure_duplicates(&mut formats);
    let first = formats.first()?.clone();
    let title = html::meta_content(page, &["og:title", "twitter:title"])
        .or_else(|| html::title(page))
        .map(|t| clean_text(&t));
    let mut info = direct(page_url, &first.ext, title);
    info.id = id_from_url(page_url);
    info.formats = formats;
    info.thumbnail = html::meta_content(page, &["og:image", "twitter:image"])
        .and_then(|t| page_url.join(&t).ok())
        .map(|u| u.to_string());
    info.description = html::meta_content(page, &["og:description", "description"]);
    info.upload_date = html::meta_content(page, &["uploadDate", "article:published_time"])
        .and_then(|d| unified_date(&d));
    Some(info)
}

fn add_format(formats: &mut Vec<Format>, url: &Url, ext: &str, audio_only: bool) {
    let mut format = format_for(format!("generic-{}", formats.len()), url, ext);
    if formats.iter().any(|f| f.url == format.url) {
        return;
    }
    if audio_only {
        format.vcodec = NO_CODEC.into();
    }
    formats.push(format);
}

/// Pages often list the same file twice, once as `og:video` (http) and once as
/// `og:video:secure_url` (https). Keep only the https copy so "the last format
/// is the best" never selects the plaintext one.
fn drop_insecure_duplicates(formats: &mut Vec<Format>) {
    let secure: Vec<String> = formats
        .iter()
        .filter_map(|f| f.url.strip_prefix("https://").map(str::to_string))
        .collect();
    formats.retain(|f| {
        f.url
            .strip_prefix("http://")
            .is_none_or(|rest| !secure.iter().any(|s| s == rest))
    });
    for (i, f) in formats.iter_mut().enumerate() {
        f.format_id = format!("generic-{i}");
    }
}
