//! The image and video website videos and animated images.
//!
//! Ported from yt-dlp's `imgur.py` (single posts only); see `docs/PORTED.tsv`.
//!
//! # URLs handled
//!
//! `https://imgur.com/ID`, `https://imgur.com/some-title-ID`, `https://i.imgur.com/ID.gifv` (and
//! `.mp4`, `.gif`). Galleries, albums, tags, topics and community views
//! (`/a/`, `/gallery/`, `/t/`, `/topic/`, `/r/`) are not handled.
//!
//! # How it extracts
//!
//! Formats come from three places, as in yt-dlp:
//!
//! 1. the post API (`api.imgur.com/post/v1/media/ID`, with the image and video website's public web client id): the
//!    media entry's file, plus the title, description, uploader, dates and view count;
//! 2. the `.gifv` player page (`i.imgur.com/ID.gifv`): its `<source>` list, and the original
//!    GIF from the `videoItem` script (listed as a `gif` format with `vcodec` `gif`); when the
//!    page lists sources they replace the API's single file;
//! 3. the page's `twitter:player:stream` meta tag.
//!
//! Duplicate URLs are removed (the first wins). Formats stay in the order found (no sort), so
//! the last playable one is the preferred one.
//!
//! # Failure modes
//!
//! A post that is a still image gives `[Imgur] ID is not a video or animated image`. A deleted
//! post makes the API answer 404 ([`Error::Http`]). The player page is optional: if it cannot
//! be fetched the API's file is used alone.
//!
//! # What `Info` contains
//!
//! `id`, `title`, `description` (the image and video website's boilerplate description is dropped), `duration`,
//! `upload_date`, `uploader`, `thumbnail`, `view_count`, and an `Accept: */*` header the media
//! host wants.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::imgur::{video_id, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let u = Url::parse("https://i.imgur.com/AbC123.gifv").unwrap();
//! assert_eq!(video_id(&u).as_deref(), Some("AbC123"));
//!
//! let album = Url::parse("https://imgur.com/a/AbC123").unwrap();
//! assert!(!EXTRACTOR.suitable(&album));
//! ```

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

/// The extractor for `https://imgur.com/ID`, `https://imgur.com/slug-ID` and
/// `https://i.imgur.com/ID.gifv`.
pub struct Imgur;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Imgur = Imgur;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "Imgur";
/// The public client id the image and video website's own web app sends to its post API (the same one yt-dlp uses).
const CLIENT_ID: &str = "546c25a59c58ad7";
/// The image and video website's boilerplate `og:description`, which says nothing about the post and is dropped.
const DEFAULT_DESCRIPTION: &str = "Discover the magic of the internet at Imgur";

/// The post id of an image and video website URL, as yt-dlp's `_VALID_URL` captures it (the negative lookahead for
/// `a/`, `gallery/`, `t/`, `topic/`, `r/` is spelled out); `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::imgur::video_id;
/// use telluride::url::Url;
///
/// let slug = Url::parse("https://imgur.com/funny-cat-AbC123").unwrap();
/// assert_eq!(video_id(&slug).as_deref(), Some("AbC123"));
/// let gallery = Url::parse("https://imgur.com/gallery/AbC123").unwrap();
/// assert_eq!(video_id(&gallery), None);
/// ```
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

/// A media entry is a video when typed so or when it is an animated image.
fn is_video(media: &Value) -> bool {
    str_at(media, &["type"]).as_deref() == Some("video")
        || json_get(media, &["metadata", "is_animated"]).and_then(Value::as_bool) == Some(true)
}

/// The single format the post API describes (`format_id` `0`); no audio when the API says the
/// media has no sound or is a still image.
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

/// `og:<kind>:width` and `og:<kind>:height` of the page, when present and numeric.
fn og_size(page: &str, kind: &str) -> (Option<u32>, Option<u32>) {
    let n = |p: &str| {
        html::meta_content(page, &[&format!("og:{kind}:{p}")]).and_then(|v| v.trim().parse().ok())
    };
    (n("width"), n("height"))
}

/// Formats from the `.gifv` player page: its `<source>` elements plus the original GIF first.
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

/// The format advertised by the `twitter:player:stream` meta tags.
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

/// The `.gifv` player page, or an empty string: the page only adds formats, so any failure is
/// not an error.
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
