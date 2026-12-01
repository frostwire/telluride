//! The fallback extractor: direct media links and pages that embed a video
//! in `og:video` tags, `<video>`/`<source>` elements, JSON-LD or a KVS player (`crate::kvs`).

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Request};
use crate::model::{Extracted, Format, Info, NO_CODEC};
use crate::url::Url;
use crate::util::{clean_text, unified_date};

/// Accepts every URL; registered last.
pub struct Generic;

const AUDIO_EXTS: &[&str] = &[
    "mp3", "m4a", "aac", "ogg", "oga", "opus", "flac", "wav", "weba",
];
const VIDEO_EXTS: &[&str] = &[
    "mp4", "webm", "mkv", "mov", "m4v", "avi", "flv", "ogv", "ts", "3gp",
];

/// Lower-cased extension of the URL path, without the dot.
pub fn path_extension(url: &Url) -> Option<String> {
    let seg = url.path.rsplit('/').next()?;
    let (_, ext) = seg.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| ext.to_ascii_lowercase())
}

/// Maps a media MIME type to a container extension.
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
        "application/vnd.apple.mpegurl" | "application/x-mpegurl" => "m3u8",
        "application/dash+xml" => "mpd",
        _ => return None,
    })
}

fn is_media_ext(ext: &str) -> bool {
    AUDIO_EXTS.contains(&ext) || VIDEO_EXTS.contains(&ext) || matches!(ext, "m3u8" | "mpd")
}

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
        let resp = get_ok(ctx.fetcher, &Request::get(url.to_string()))?;
        let final_url = Url::parse(&resp.final_url).unwrap_or_else(|_| url.clone());
        let content_type = resp.header("content-type").unwrap_or("");
        if let Some(ext) = ext_from_mime(content_type) {
            return Ok(Extracted::Video(Box::new(direct(&final_url, ext, None))));
        }
        let page = resp.text();
        scrape_page(&final_url, &page)
            .map(|i| Extracted::Video(Box::new(i)))
            .ok_or_else(|| Error::Unsupported(url.to_string()))
    }
}

/// Builds an [`Info`] from the media references in an HTML page, or `None`
/// when there are none.
pub fn scrape_page(page_url: &Url, page: &str) -> Option<Info> {
    // KVS first (as yt-dlp does, before JSON-LD): its plain contentUrl is a trap
    if let Some(info) = crate::kvs::scrape(page_url, page) {
        return Some(info);
    }
    let mut candidates: Vec<(String, Option<String>)> = Vec::new();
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
            .map(|s| (s.url, s.mime)),
    );
    for ld in html::json_ld(page) {
        if let Some(u) = ld.get("contentUrl").and_then(|v| v.as_str()) {
            candidates.push((u.to_string(), None));
        }
    }
    let mut formats: Vec<Format> = Vec::new();
    for (raw, mime) in candidates {
        let Ok(u) = page_url.join(&raw) else { continue };
        if !matches!(u.scheme.as_str(), "http" | "https") {
            continue;
        }
        let ext = path_extension(&u)
            .filter(|e| is_media_ext(e))
            .or_else(|| mime.as_deref().and_then(ext_from_mime).map(str::to_string));
        let Some(ext) = ext else { continue };
        let url_string = u.to_string();
        if formats.iter().any(|f| f.url == url_string) {
            continue;
        }
        let id = format!("generic-{}", formats.len());
        formats.push(format_for(id, &u, &ext));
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
