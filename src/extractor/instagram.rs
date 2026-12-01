//! Instagram posts and reels (`instagram.com/p|tv|reel|reels/CODE`), ported
//! from yt-dlp's `instagram.py` (`InstagramIE`).
//!
//! **What is ported, and what is deliberately not.** yt-dlp has three ways in:
//! the logged-in `media/ID/info` API (needs the `sessionid` cookie), a logged-out
//! GraphQL call (needs a CSRF/LSD session set up from the home page *and* TLS
//! impersonation of Chrome, which yt-dlp refuses to attempt without it), and a
//! plain fetch of the post page whose embedded `data-sjs` JSON carries the
//! media. Telluride has no login and does not impersonate a browser, so only the
//! last route is ported. It works for public posts and reels as long as the page
//! request carries yt-dlp's standard headers (`Request::page`); a bare request
//! gets Instagram's empty app shell and the usual "empty media response" error.
//! The parsing of the media object is complete (formats, DASH manifest,
//! carousels).
//! See `SITES.md`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Request};
use crate::model::Extracted;
use crate::scrape::{
    determine_ext, finish, format_from_url, new_info, str_at, u32_at, u64_at,
    url_or_none,
};
use crate::url::Url;
use crate::util::unified_date;
use serde_json::Value;

/// Instagram post and reel URLs.
pub struct Instagram;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Instagram = Instagram;

const KEY: &str = "Instagram";
const NAME: &str = "instagram";
const ENCODING_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
/// The most JSON nodes visited while looking for the media object.
const MAX_SEARCH_NODES: usize = 2_000_000;

/// The shortcode of a post URL, per yt-dlp's `_VALID_URL`
/// `instagram.com(/USER)?/(p|tv|reel|reels(not /audio/))/CODE` (`USER` is not `share`).
pub fn shortcode(url: &Url) -> Option<String> {
    if !(url.host_is("instagram.com") || url.host_is("www.instagram.com")) {
        return None;
    }
    let parsed = url.to_string();
    let rest = parsed.split_once("://")?.1;
    let path = rest.split_once('/')?.1;
    let path = path.split(['?', '#']).next()?;
    let segs: Vec<&str> = path.split('/').collect();
    let kind_at = |i: usize| -> bool {
        matches!(segs.get(i), Some(&("p" | "tv" | "reel" | "reels")))
            && !(matches!(segs.get(i), Some(&"reel" | &"reels")) && segs.get(i + 1) == Some(&"audio"))
    };
    let code_at = |i: usize| -> Option<String> {
        segs.get(i + 1)
            .filter(|c| !c.is_empty() && !c.contains('&'))
            .map(|c| (*c).to_string())
    };
    if kind_at(0) {
        return code_at(0);
    }
    // `/USER/p/CODE`; the user segment may be anything but `share`.
    if segs.first().is_some_and(|u| !u.is_empty() && *u != "share") && kind_at(1) {
        return code_at(1);
    }
    None
}

/// yt-dlp's `_pk_to_id`: the numeric media id as an Instagram shortcode.
pub fn pk_to_shortcode(pk: u64) -> String {
    if pk == 0 {
        return (ENCODING_CHARS[0] as char).to_string();
    }
    let mut n = pk;
    let mut out = Vec::new();
    while n > 0 {
        out.push(ENCODING_CHARS[(n % 64) as usize]);
        n /= 64;
    }
    out.reverse();
    String::from_utf8_lossy(&out).into_owned()
}

fn pk_of(media: &Value) -> Option<u64> {
    match media.get("pk")? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.split('_').next()?.parse().ok(),
        _ => None,
    }
}

/// Instagram's own "log in" redirect (`/accounts/login...`, or the home page).
fn is_login_redirect(final_url: &str) -> bool {
    let Ok(u) = Url::parse(final_url) else {
        return false;
    };
    let s = u.to_string();
    let path = s
        .split_once("://")
        .and_then(|(_, r)| r.split_once('/'))
        .map_or("", |(_, p)| p);
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.starts_with("accounts/login") || path.is_empty()
}

/// The first `if_not_gated_logged_out` object under an `xig_polaris_media` key
/// anywhere in `root` (yt-dlp walks a fixed `__bbox` path; searching is the
/// same lookup without hard-coding Instagram's nesting).
fn find_product(root: &Value) -> Option<&Value> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(v) = stack.pop() {
        visited += 1;
        if visited > MAX_SEARCH_NODES {
            return None;
        }
        match v {
            Value::Object(m) => {
                if let Some(p) = m
                    .get("xig_polaris_media")
                    .and_then(|x| x.get("if_not_gated_logged_out"))
                    .filter(|p| p.is_object())
                {
                    return Some(p);
                }
                stack.extend(m.values());
            }
            Value::Array(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    None
}

/// The product object inside the post page's `data-sjs` script blobs.
pub fn product_from_page(page: &str) -> Option<Value> {
    page_blobs(page)
        .iter()
        .find_map(|blob| find_product(blob).cloned())
}

/// The first object (document order) holding a non-empty `video_versions`
/// list, anywhere in `root`: Instagram's post objects and Threads' ones share
/// this shape, so the lookup does not depend on where each page nests them.
pub fn find_video_media(root: &Value) -> Option<&Value> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(v) = stack.pop() {
        visited += 1;
        if visited > MAX_SEARCH_NODES {
            return None;
        }
        match v {
            Value::Object(m) => {
                if m.get("video_versions")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
                {
                    return Some(v);
                }
                stack.extend(m.values().rev());
            }
            Value::Array(a) => stack.extend(a.iter().rev()),
            _ => {}
        }
    }
    None
}

/// Every `data-sjs` script's JSON in a page.
pub fn page_blobs(page: &str) -> Vec<Value> {
    let re = crate::re!(r#"(?s)<script\b[^>]+\bdata-sjs>(\{.+?\})</script>"#);
    re.captures_iter(page)
        .filter_map(|c| serde_json::from_str::<Value>(&c[1]).ok())
        .collect()
}

/// Formats and thumbnails of one media object (yt-dlp `_extract_product_media`).
pub fn media_formats(media: &Value) -> Vec<crate::model::Format> {
    let has_audio_false = media.get("has_audio").and_then(Value::as_bool) == Some(false);
    let vcodec = str_at(media, &["video_codec"]);
    let mut formats = Vec::new();
    for v in media
        .get("video_versions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(url) = str_at(v, &["url"]).and_then(|u| url_or_none(&u)) else {
            continue;
        };
        let id = str_at(v, &["id"])
            .or_else(|| u64_at(v, &["type"]).map(|t| t.to_string()))
            .unwrap_or_else(|| format!("{}", formats.len()));
        let mut f = format_from_url(&id, &url);
        if determine_ext(&url).is_none() {
            f.ext = "mp4".into();
        }
        f.width = u32_at(v, &["width"]);
        f.height = u32_at(v, &["height"]);
        if let Some(c) = &vcodec {
            f.vcodec = c.clone();
        }
        if has_audio_false {
            f.acodec = "none".into();
        }
        formats.push(f);
    }
    if let Some(manifest) = str_at(media, &["video_dash_manifest"]) {
        use crate::formats::mpd::{parse_mpd, MpdOptions};
        if let Ok(base) = Url::parse("https://www.instagram.com/") {
            let opts = MpdOptions {
                mpd_id: Some("dash".into()),
            };
            if let Ok(m) = parse_mpd(&manifest, &base, &opts) {
                formats.extend(m.usable().map(|f| f.format.clone()));
            }
        }
    }
    formats
}

/// The best (first listed) thumbnail candidate of a media object.
pub fn media_thumbnail(media: &Value) -> Option<String> {
    media
        .get("image_versions2")?
        .get("candidates")?
        .as_array()?
        .iter()
        .find_map(|c| str_at(c, &["url"]).and_then(|u| url_or_none(&u)))
}

/// Builds the answer from a product object (yt-dlp `_extract_product`).
///
/// A carousel is a playlist in yt-dlp; here its first item that has video is
/// returned (`Post by USER`), since items have no page of their own to resolve.
///
/// # Errors
/// [`Error::Extractor`] when the post holds no video.
pub fn extract_product(product: &Value, shortcode: &str, page_url: &str) -> Result<Extracted> {
    let username = str_at(product, &["user", "username"]);
    let carousel: Vec<&Value> = product
        .get("carousel_media")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|m| m.is_object()).collect())
        .unwrap_or_default();
    let media: &Value = if carousel.is_empty() {
        product
    } else {
        carousel
            .iter()
            .copied()
            .find(|m| m.get("video_versions").is_some_and(|v| v.is_array()))
            .unwrap_or(carousel[0])
    };
    let id = pk_of(product)
        .map(pk_to_shortcode)
        .unwrap_or_else(|| shortcode.to_string());
    let title = if carousel.is_empty() {
        str_at(product, &["title"])
            .filter(|t| !t.is_empty())
            .or_else(|| username.as_ref().map(|u| format!("Video by {u}")))
    } else {
        username.as_ref().map(|u| format!("Post by {u}"))
    }
    .unwrap_or_else(|| id.clone());
    let mut info = new_info(NAME, KEY, &id, &title, page_url);
    info.formats = media_formats(media);
    info.thumbnail = media_thumbnail(media);
    info.duration = media
        .get("video_duration")
        .and_then(Value::as_f64)
        .map(|d| d as u64);
    info.description = str_at(product, &["caption", "text"]).filter(|t| !t.is_empty());
    info.uploader = str_at(product, &["user", "full_name"]).filter(|t| !t.is_empty());
    info.view_count = u64_at(product, &["view_count"]);
    info.upload_date = u64_at(product, &["taken_at"])
        .and_then(|t| i64::try_from(t).ok())
        .map(crate::scrape::date_from_timestamp)
        .or_else(|| str_at(product, &["taken_at"]).and_then(|d| unified_date(&d)));
    info.http_headers
        .insert("Referer".into(), "https://www.instagram.com/".into());
    if info.formats.is_empty() {
        return Err(Error::extractor(KEY, "There is no video in this post"));
    }
    finish(KEY, info)
}

impl Extractor for Instagram {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        shortcode(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let code = shortcode(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let post = format!("https://www.instagram.com/p/{code}");
        let resp = get_ok(ctx.fetcher, &Request::page(post.clone()))?;
        if is_login_redirect(&resp.final_url) {
            return Err(Error::extractor(
                KEY,
                "The webpage request was redirected to the login page. You have exceeded the \
                 rate-limit for accessing posts anonymously, or this post needs an account",
            ));
        }
        let Some(product) = product_from_page(&resp.text()) else {
            let long_code = code.len() > 28;
            return Err(Error::extractor(
                KEY,
                if long_code {
                    "This content is only available for registered users who follow this account"
                } else {
                    "Instagram sent an empty media response. Check if this post is accessible in \
                     your browser without being logged-in. If it is not, then an account login is \
                     required, which Telluride does not support"
                },
            ));
        };
        extract_product(&product, &code, &url.to_string())
    }
}
