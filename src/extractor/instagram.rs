//! The social media website posts and reels, read from the post page's embedded JSON.
//!
//! Ported from yt-dlp's `instagram.py` (`InstagramIE`); see `docs/PORTED.tsv`. The media-object
//! helpers ([`media_formats`], [`media_thumbnail`], [`page_blobs`], [`find_video_media`]) are
//! shared with [`threads`](super::threads), which is a sibling site from the same company with the same page shape.
//!
//! # URLs handled
//!
//! `https://www.instagram.com/p/CODE/`, `/tv/CODE`, `/reel/CODE`, `/reels/CODE`, each
//! optionally behind a user segment (`/USER/p/CODE`, where `USER` is not `share`). The audio
//! pages (`/reels/audio/...`), profiles, stories and `share` redirects are not handled.
//!
//! # How it extracts
//!
//! yt-dlp has three ways in: the logged-in `media/ID/info` API (needs the `sessionid`
//! cookie), a logged-out GraphQL call (needs a CSRF/LSD session from the home page *and* TLS
//! impersonation of Chrome, which yt-dlp itself refuses to attempt without it), and a plain
//! fetch of the post page whose embedded `data-sjs` JSON carries the media. Telluride has no
//! login and does not impersonate a browser, so **only the last route is ported**.
//!
//! 1. GET `https://www.instagram.com/p/CODE` with the standard browser headers
//!    ([`Request::page`](crate::http::Request::page)); a bare `Accept: */*` request gets
//!    the social media website's empty app shell.
//! 2. [`product_from_page`] finds the `xig_polaris_media.if_not_gated_logged_out` object in the
//!    page's `data-sjs` blobs.
//! 3. [`extract_product`] turns it into an [`Info`](crate::model::Info): [`media_formats`] lists
//!    the `video_versions` files plus the DASH manifest's representations (`dash-*`).
//!
//! A carousel is a playlist in yt-dlp; here the first item that has a video is returned (title
//! `Post by USER`), because items have no page of their own to resolve.
//!
//! # Limits and failure modes
//!
//! It works for public posts and reels, for as long as the social media website serves the data to
//! anonymous browsers. Otherwise:
//!
//! * redirected to the login page: `The webpage request was redirected to the login page. You
//!   have exceeded the rate-limit for accessing posts anonymously, or this post needs an
//!   account`;
//! * a page without the media object: `Instagram sent an empty media response...` (or `This
//!   content is only available for registered users who follow this account` for long
//!   private-post codes);
//! * a post with no video: `There is no video in this post`.
//!
//! # What `Info` contains
//!
//! `id` (the shortcode derived from the numeric media id), `title` (the social media website's title, else
//! `Video by USER`), `description` (caption), `uploader` (full name), `duration`, `view_count`,
//! `upload_date`, `thumbnail`, formats, and a `Referer` of `https://www.instagram.com/` the CDN
//! expects. The page walk is capped at two million JSON nodes (`MAX_SEARCH_NODES`).
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::instagram::{pk_to_shortcode, shortcode, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let reel = Url::parse("https://www.instagram.com/reel/Cabc123/?igsh=xyz").unwrap();
//! assert_eq!(shortcode(&reel).as_deref(), Some("Cabc123"));
//! assert!(EXTRACTOR.suitable(&reel));
//!
//! let with_user = Url::parse("https://www.instagram.com/someone/p/Cabc123/").unwrap();
//! assert_eq!(shortcode(&with_user).as_deref(), Some("Cabc123"));
//!
//! let profile = Url::parse("https://www.instagram.com/someone/").unwrap();
//! assert!(!EXTRACTOR.suitable(&profile));
//!
//! // Media ids are base-64 numbers in Instagram's own alphabet.
//! assert_eq!(pk_to_shortcode(0), "A");
//! assert_eq!(pk_to_shortcode(64), "BA");
//! ```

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

/// The extractor for the social media website post and reel URLs.
pub struct Instagram;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Instagram = Instagram;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "Instagram";
/// The `extractor` name reported in the output.
const NAME: &str = "instagram";
/// The social media website's shortcode alphabet (URL-safe base 64), digit values 0 to 63.
const ENCODING_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
/// The most JSON nodes visited while looking for the media object.
const MAX_SEARCH_NODES: usize = 2_000_000;

/// The shortcode of a post URL, per yt-dlp's `_VALID_URL`
/// `instagram.com(/USER)?/(p|tv|reel|reels(not /audio/))/CODE` (`USER` is not `share`).
/// `None` for any other URL.
///
/// # Examples
///
/// ```
/// use telluride::extractor::instagram::shortcode;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://instagram.com/tv/Bxyz_-9").unwrap();
/// assert_eq!(shortcode(&u).as_deref(), Some("Bxyz_-9"));
/// let audio = Url::parse("https://www.instagram.com/reels/audio/123/").unwrap();
/// assert_eq!(shortcode(&audio), None);
/// ```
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

/// yt-dlp's `_pk_to_id`: the numeric media id as a social media website shortcode (base 64 over
/// `ENCODING_CHARS`). The extractor reports this as the video `id`, so it matches what
/// the URL's code spells.
///
/// # Examples
///
/// ```
/// use telluride::extractor::instagram::pk_to_shortcode;
///
/// assert_eq!(pk_to_shortcode(1), "B");
/// assert_eq!(pk_to_shortcode(63), "_");
/// assert_eq!(pk_to_shortcode(64), "BA");
/// ```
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

/// The numeric media id (`pk`), which may be a number or a `"<pk>_<owner>"` string.
fn pk_of(media: &Value) -> Option<u64> {
    match media.get("pk")? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.split('_').next()?.parse().ok(),
        _ => None,
    }
}

/// The social media website's own "log in" redirect (`/accounts/login...`, or the home page).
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
/// same lookup without hard-coding the social media website's nesting). Iterative and bounded by
/// [`MAX_SEARCH_NODES`] so a hostile page cannot exhaust the stack or the clock.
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

/// The product (post) object inside the page's `data-sjs` script blobs, or `None` when the page
/// does not carry one (login shell, empty app shell, gated post).
///
/// # Examples
///
/// ```
/// use telluride::extractor::instagram::product_from_page;
///
/// let page = r#"<script type="application/json" data-sjs>{"x":{"xig_polaris_media":{"if_not_gated_logged_out":{"pk":"1"}}}}</script>"#;
/// assert!(product_from_page(page).is_some());
/// assert!(product_from_page("<html></html>").is_none());
/// ```
pub fn product_from_page(page: &str) -> Option<Value> {
    page_blobs(page)
        .iter()
        .find_map(|blob| find_product(blob).cloned())
}

/// The first object (document order) holding a non-empty `video_versions`
/// list, anywhere in `root`: the social media website's post objects and the social media website's ones share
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

/// Every `data-sjs` script's JSON in a page; blocks that are not valid JSON are skipped.
///
/// # Examples
///
/// ```
/// use telluride::extractor::instagram::page_blobs;
///
/// let blobs = page_blobs(r#"<script data-sjs>{"a":1}</script><script data-sjs>{broken</script>"#);
/// assert_eq!(blobs.len(), 1);
/// ```
pub fn page_blobs(page: &str) -> Vec<Value> {
    let re = crate::re!(r#"(?s)<script\b[^>]+\bdata-sjs>(\{.+?\})</script>"#);
    re.captures_iter(page)
        .filter_map(|c| serde_json::from_str::<Value>(&c[1]).ok())
        .collect()
}

/// Formats of one media object (yt-dlp `_extract_product_media`): every `video_versions` file,
/// plus the representations of its DASH manifest (`dash-*`). The video codec from the media
/// object is applied to the files, and a media object that says `has_audio: false` marks them
/// audio-less. Empty when the media has no video.
///
/// # Examples
///
/// ```
/// use telluride::extractor::instagram::media_formats;
///
/// let media = serde_json::json!({
///     "video_versions": [{"id": "hd", "url": "https://cdn.example/v.mp4", "width": 720, "height": 1280}],
///     "has_audio": false
/// });
/// let formats = media_formats(&media);
/// assert_eq!(formats.len(), 1);
/// assert_eq!(formats[0].height, Some(1280));
/// assert!(!formats[0].has_audio());
/// ```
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
///
/// # Examples
///
/// ```
/// use telluride::extractor::instagram::media_thumbnail;
///
/// let media = serde_json::json!({"image_versions2": {"candidates": [{"url": "https://cdn.example/t.jpg"}]}});
/// assert_eq!(media_thumbnail(&media).as_deref(), Some("https://cdn.example/t.jpg"));
/// ```
pub fn media_thumbnail(media: &Value) -> Option<String> {
    media
        .get("image_versions2")?
        .get("candidates")?
        .as_array()?
        .iter()
        .find_map(|c| str_at(c, &["url"]).and_then(|u| url_or_none(&u)))
}

/// Builds the answer from a product object (yt-dlp `_extract_product`). `shortcode` is the
/// fallback id and `page_url` becomes `webpage_url`.
///
/// A carousel is a playlist in yt-dlp; here its first item that has video is
/// returned (`Post by USER`), since items have no page of their own to resolve.
///
/// # Errors
/// [`Error::Extractor`] when the post holds no video.
///
/// # Examples
///
/// ```
/// use telluride::extractor::instagram::extract_product;
/// use telluride::model::Extracted;
///
/// let product = serde_json::json!({
///     "pk": "1",
///     "user": {"username": "someone"},
///     "video_versions": [{"id": "hd", "url": "https://cdn.example/v.mp4"}]
/// });
/// match extract_product(&product, "Cabc123", "https://www.instagram.com/p/Cabc123").unwrap() {
///     Extracted::Video(info) => {
///         assert_eq!(info.title, "Video by someone");
///         assert_eq!(info.id, "B");
///     }
///     Extracted::Playlist(_) => unreachable!(),
/// }
///
/// // No video in the post: an error, not a panic.
/// let photo = serde_json::json!({"pk": "1"});
/// assert!(extract_product(&photo, "Cabc123", "https://www.instagram.com/p/Cabc123").is_err());
/// ```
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
