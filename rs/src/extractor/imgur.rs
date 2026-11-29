//! Imgur (`imgur.com`, `i.imgur.com`), ported from yt-dlp's `imgur.py`
//! (single videos and animated images; galleries and albums are not ported).
//! Formats come from three places, as in yt-dlp: the post API's media entry,
//! the `<source>` list of the `.gifv` player page (plus its original GIF), and
//! the `twitter:player:stream` meta tag.

use super::generic::ext_from_mime;
use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{Fetcher, Request};
use crate::model::{Extracted, Format, NO_CODEC};
use crate::scrape::{
    f64_at, finish_ordered, format_from_url, get_json, json_get, new_info, str_at,
    u32_at, u64_at, url_or_none,
};
use crate::url::Url;
use crate::util::{clean_text, unified_date};
use serde_json::Value;

/// `https://imgur.com/ID`, `https://imgur.com/slug-ID`, `https://i.imgur.com/ID.gifv`.
pub struct Imgur;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Imgur = Imgur;

const KEY: &str = "Imgur";
const CLIENT_ID: &str = "546c25a59c58ad7";
const DEFAULT_DESCRIPTION: &str = "Discover the magic of the internet at Imgur";

/// The post id, as yt-dlp's `_VALID_URL` captures it (the negative lookahead
/// for `a/`, `gallery/`, `t/`, `topic/`, `r/` is spelled out).
pub fn video_id(url: &Url) -> Option<String> {
    if !matches!(url.scheme.as_str(), "http" | "https")
        || !(url.host == "imgur.com" || url.host == "i.imgur.com")
    {
        return None;
    }
    let path = url.path.strip_prefix('/')?;
    if crate::re!(r"^(?:a|gallery|t|topic|r)/").is_match(path) {
        return None;
    }
    crate::re!(r"^(?:[^/?#]+-)?([a-zA-Z0-9]+)")
        .captures(path)
        .map(|c| c[1].to_string())
}

fn is_video(media: &Value) -> bool {
    str_at(media, &["type"]).as_deref() == Some("video")
        || json_get(media, &["metadata", "is_animated"]).and_then(Value::as_bool) == Some(true)
}

fn api_format(media: &Value) -> Option<Format> {
    let url = url_or_none(&str_at(media, &["url"])?)?;
    let mut f = format_from_url("0", &url);
    if let Some(ext) = str_at(media, &["ext"])
        .or_else(|| str_at(media, &["mime_type"]).and_then(|m| ext_from_mime(&m).map(String::from)))
    {
        f.ext = ext;
    }
    f.width = u32_at(media, &["width"]);
    f.height = u32_at(media, &["height"]);
    f.filesize = u64_at(media, &["size"]);
    let has_sound = json_get(media, &["metadata", "has_sound"]).and_then(Value::as_bool);
    if has_sound == Some(false) || str_at(media, &["type"]).as_deref() == Some("image") {
        f.acodec = NO_CODEC.into();
    }
    Some(f)
}

fn og_size(page: &str, kind: &str) -> (Option<u32>, Option<u32>) {
    let n = |p: &str| {
        html::meta_content(page, &[&format!("og:{kind}:{p}")]).and_then(|v| v.trim().parse().ok())
    };
    (n("width"), n("height"))
}

fn page_formats(page: &str) -> Vec<Format> {
    let Some(elements) = crate::re!(r#"(?s)<div class="video-elements">(.*?)</div>"#).captures(page)
    else {
        return Vec::new();
    };
    let mut size = og_size(page, "video");
    if size == (None, None) {
        size = og_size(page, "image");
    }
    let mut out = Vec::new();
    for c in crate::re!(r#"<source\s+src="([^"]+)"\s+type="([^"]+)""#).captures_iter(&elements[1]) {
        let Some(url) = url_or_none(&c[1]) else { continue };
        let mut f = format_from_url(c[2].rsplit('/').next().unwrap_or("video"), &url);
        if let Some(ext) = ext_from_mime(&c[2]) {
            f.ext = ext.to_string();
        }
        (f.width, f.height) = size;
        out.push(f);
    }
    if let Some(gif) = gif_format(page, size) {
        out.insert(0, gif);
    }
    out
}

/// The original GIF, from `var videoItem = { gifUrl: '...', size: N }`
/// (a JS object literal, so regexes rather than JSON).
fn gif_format(page: &str, size: (Option<u32>, Option<u32>)) -> Option<Format> {
    let start = crate::re!(r"var\s+videoItem\s*=").find(page)?;
    let tail = &page[start.end()..];
    let gif = crate::re!(r#"gifUrl\s*:\s*['"]([^'"]+)['"]"#).captures(tail)?;
    let mut f = format_from_url("gif", &url_or_none(&gif[1])?);
    f.ext = "gif".into();
    f.acodec = NO_CODEC.into();
    f.vcodec = "gif".into();
    f.filesize = crate::re!(r"\bsize\s*:\s*(\d+)")
        .captures(tail)
        .and_then(|c| c[1].parse().ok());
    (f.width, f.height) = size;
    Some(f)
}

fn twitter_format(page: &str) -> Option<Format> {
    let url = url_or_none(&html::meta_content(page, &["twitter:player:stream"])?)?;
    let mut f = format_from_url("twitter", &url);
    if let Some(ext) = html::meta_content(page, &["twitter:player:stream:content_type"])
        .and_then(|m| ext_from_mime(&m).map(String::from))
    {
        f.ext = ext;
    }
    let n = |k: &str| html::meta_content(page, &[k]).and_then(|v| v.trim().parse().ok());
    f.width = n("twitter:width");
    f.height = n("twitter:height");
    Some(f)
}

fn fetch_page(fetcher: &dyn Fetcher, id: &str) -> String {
    let req = Request::get(format!("https://i.imgur.com/{id}.gifv")).header("Accept", "*/*");
    fetcher
        .fetch(&req)
        .ok()
        .filter(|r| (200..300).contains(&r.status))
        .map(|r| r.text())
        .unwrap_or_default()
}

impl Extractor for Imgur {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let api = format!(
            "https://api.imgur.com/post/v1/media/{id}?client_id={CLIENT_ID}&include=media,account"
        );
        let data = get_json(ctx.fetcher, &Request::get(api))?;
        let media = json_get(&data, &["media", "0"]).cloned().unwrap_or(Value::Null);
        if !is_video(&media) {
            return Err(Error::extractor(KEY, format!("{id} is not a video or animated image")));
        }
        let page = fetch_page(ctx.fetcher, &id);
        let mut formats: Vec<Format> = api_format(&media).into_iter().collect();
        let from_page = page_formats(&page);
        if !from_page.is_empty() {
            formats = from_page;
        }
        formats.extend(twitter_format(&page));
        // `_remove_duplicate_formats`: first occurrence of a URL wins.
        let mut seen = Vec::new();
        formats.retain(|f| {
            let fresh = !seen.contains(&f.url);
            seen.push(f.url.clone());
            fresh
        });
        let meta = |k: &str| str_at(&media, &["metadata", k]).map(|s| clean_text(&s));
        let og = |k: &str| html::meta_content(&page, &[k]);
        let title = meta("title")
            .or_else(|| og("og:title"))
            .unwrap_or_else(|| id.clone());
        let mut info = new_info("Imgur", KEY, &id, &title, &format!("https://imgur.com/{id}"));
        info.description = meta("description")
            .or_else(|| og("og:description"))
            .filter(|d| !d.contains(DEFAULT_DESCRIPTION));
        info.duration = f64_at(&media, &["metadata", "duration"])
            .filter(|d| *d > 0.0)
            .map(|d| d as u64);
        info.upload_date = str_at(&data, &["updated_at"])
            .or_else(|| str_at(&data, &["created_at"]))
            .and_then(|d| unified_date(&d));
        info.uploader = str_at(&data, &["account", "username"]).map(|u| clean_text(&u));
        info.thumbnail = html::meta_content(&page, &["thumbnailUrl", "twitter:image", "og:image"])
            .and_then(|t| url_or_none(&t));
        info.view_count = u64_at(&data, &["view_count"]);
        info.http_headers.insert("Accept".into(), "*/*".into());
        info.ext = formats
            .iter()
            .rfind(|f| f.has_video() && f.ext != "gif")
            .or_else(|| formats.last())
            .map(|f| f.ext.clone())
            .unwrap_or_default();
        info.formats = formats;
        finish_ordered(KEY, info)
    }
}
