//! The social media website posts that carry a video.
//!
//! yt-dlp has no the social media website extractor (checked at its commit `da452a5`), so this one is ours. It is
//! built on the same footing as [`instagram`](super::instagram): the site is from the same company, serves the
//! same kind of page, and its post objects carry the same `video_versions` list, so the
//! format and thumbnail helpers are shared. The ledger row in `docs/PORTED.tsv` records the
//! The social media website commit the shared logic follows.
//!
//! # URLs handled
//!
//! `https://www.threads.net/@USER/post/CODE`, the same on `threads.com`, and the short form
//! `https://www.threads.com/t/CODE`. Profiles and search are not handled.
//!
//! # How it extracts
//!
//! **No GraphQL call is needed.** the social media website puts the post's data in the page itself (`data-sjs`
//! JSON blobs) when the request carries yt-dlp's standard browser headers (`Accept:
//! text/html...`, `Accept-Language`, `Sec-Fetch-Mode`, see
//! [`Request::page`](crate::http::Request::page)); a bare `Accept: */*` request gets the same
//! markup without the post, which looks exactly like a login wall. [`video_post`] walks the
//! blobs for the object whose `code` is the requested one and returns it when it has a video
//! (its own `video_versions`, or the first video of its carousel, copied onto a clone of the
//! post so the caption and uploader stay the post's).
//!
//! A post that really has no video (text, image, a reply) is reported as such and never
//! borrows the video of a related post embedded in its page.
//!
//! # Failure modes
//!
//! * `No video could be found in this post`: text or image post, deleted post, or a page
//!   shape this extractor does not know.
//! * `Threads sent its login page instead of the post...`: Meta served the login shell
//!   (some networks and rate-limited addresses get it). Telluride does not log in.
//!
//! # What `Info` contains
//!
//! `id` (the post code), a title from the caption (72 characters at most, or `Video by USER`),
//! `description`, `uploader` (full name or username), `duration`, `upload_date`, `thumbnail`, the
//! video formats, and a `Referer` of `https://www.threads.com/` for the media host. See
//! `docs/SITES.md`.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::threads::{post_code, video_post, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let u = Url::parse("https://www.threads.com/@someone/post/DAbC-123").unwrap();
//! assert_eq!(post_code(&u).as_deref(), Some("DAbC-123"));
//! assert!(EXTRACTOR.suitable(&Url::parse("https://www.threads.net/t/DAbC123").unwrap()));
//! assert!(!EXTRACTOR.suitable(&Url::parse("https://www.threads.net/@someone").unwrap()));
//!
//! // A page without any post data has no video.
//! assert!(video_post("<html></html>", "DAbC-123").is_none());
//! ```

use super::instagram::{find_video_media, media_formats, media_thumbnail, page_blobs};
use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Request};
use crate::model::Extracted;
use crate::scrape::{date_from_timestamp, finish, new_info, str_at, truncate_string, u64_at};
use crate::url::Url;
use serde_json::Value;

/// The extractor for the social media website post URLs (`/@USER/post/CODE` and `/t/CODE`).
pub struct Threads;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Threads = Threads;

/// Extractor key, also used in error messages.
const KEY: &str = "Threads";
/// The `extractor` name reported in the output.
const NAME: &str = "threads";

/// The post code of a social media website post URL; `None` for any other URL.
///
/// # Examples
///
/// ```
/// use telluride::extractor::threads::post_code;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://www.threads.net/t/Cabc_1").unwrap();
/// assert_eq!(post_code(&u).as_deref(), Some("Cabc_1"));
/// ```
pub fn post_code(url: &Url) -> Option<String> {
    let re = crate::re!(r"^https?://(?:www\.)?threads\.(?:net|com)/(?:@[\w.]+/post|t)/([\w-]+)");
    re.captures(&url.to_string()).map(|c| c[1].to_string())
}

/// The post object a page carries for `code`, with the video it shows: the
/// post's own `video_versions`, or the first video among its `carousel_media`
/// (copied onto a clone of the post, so the caption and uploader stay the
/// post's). A page for a post that has no video gives `None` even when it
/// embeds other people's video posts (replies, related posts): they are not
/// this post. Only a page that never mentions `code` as a post falls back to
/// the first video it has, as older pages did not carry the code.
///
/// The walk is iterative and capped at two million nodes so a hostile page cannot exhaust the
/// stack or the clock.
pub fn video_post(page: &str, code: &str) -> Option<Value> {
    let blobs = page_blobs(page);
    let mut first_video = None;
    for blob in &blobs {
        let mut stack = vec![blob];
        let mut visited = 0usize;
        while let Some(v) = stack.pop() {
            visited += 1;
            if visited > 2_000_000 {
                break;
            }
            match v {
                Value::Object(m) => {
                    if str_at(v, &["code"]).as_deref() == Some(code) && is_post(m) {
                        return own_video(v);
                    }
                    if has_videos(m.get("video_versions")) {
                        first_video.get_or_insert(v);
                    } else {
                        stack.extend(m.values().rev());
                    }
                }
                Value::Array(a) => stack.extend(a.iter().rev()),
                _ => {}
            }
        }
    }
    first_video
        .cloned()
        .or_else(|| blobs.iter().find_map(|b| find_video_media(b).cloned()))
}

/// Whether a `video_versions` value is a non-empty array.
fn has_videos(v: Option<&Value>) -> bool {
    v.and_then(Value::as_array).is_some_and(|a| !a.is_empty())
}

/// An object that is a post, not a mention of its code (a link, a share).
fn is_post(m: &serde_json::Map<String, Value>) -> bool {
    ["pk", "caption", "video_versions", "carousel_media"]
        .iter()
        .any(|k| m.contains_key(*k))
}

/// The post itself when it has a video, else a clone carrying its first
/// carousel video, else `None`.
fn own_video(post: &Value) -> Option<Value> {
    if has_videos(post.get("video_versions")) {
        return Some(post.clone());
    }
    let child = post
        .get("carousel_media")?
        .as_array()?
        .iter()
        .find(|c| has_videos(c.get("video_versions")))?;
    let mut merged = post.clone();
    let m = merged.as_object_mut()?;
    for key in ["video_versions", "video_dash_manifest", "video_duration", "has_audio", "video_codec"] {
        if let Some(v) = child.get(key) {
            m.insert(key.to_string(), v.clone());
        }
    }
    if let Some(img) = child.get("image_versions2") {
        m.insert("image_versions2".to_string(), img.clone());
    }
    Some(merged)
}

/// The social media website's logged-out answer: the login page.
fn is_login_shell(page: &str) -> bool {
    page.contains("og:title\" content=\"Threads &#x2022; Log in")
        || page.contains("og:title\" content=\"Threads • Log in")
}

impl Extractor for Threads {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        post_code(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let code = post_code(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let page_url = url.to_string();
        let page = get_ok(ctx.fetcher, &Request::page(page_url.clone()))?.text();
        let Some(post) = video_post(&page, &code) else {
            return Err(Error::extractor(
                KEY,
                if is_login_shell(&page) {
                    "Threads sent its login page instead of the post. Threads only shows posts to \
                     logged-in browsers, and Telluride does not support logging in"
                } else {
                    "No video could be found in this post"
                },
            ));
        };
        let text = str_at(&post, &["caption", "text"]).unwrap_or_default();
        let username = str_at(&post, &["user", "username"]);
        let title = if text.trim().is_empty() {
            username
                .as_ref()
                .map_or_else(|| code.clone(), |u| format!("Video by {u}"))
        } else {
            truncate_string(&text.replace('\n', " "), 72)
        };
        let id = str_at(&post, &["code"]).unwrap_or_else(|| code.clone());
        let mut info = new_info(NAME, KEY, &id, &title, &page_url);
        info.formats = media_formats(&post);
        info.thumbnail = media_thumbnail(&post);
        info.description = Some(text).filter(|t| !t.is_empty());
        info.uploader = str_at(&post, &["user", "full_name"])
            .filter(|n| !n.is_empty())
            .or(username);
        info.duration = post
            .get("video_duration")
            .and_then(Value::as_f64)
            .map(|d| d as u64);
        info.upload_date = u64_at(&post, &["taken_at"])
            .and_then(|t| i64::try_from(t).ok())
            .map(date_from_timestamp);
        info.http_headers
            .insert("Referer".into(), "https://www.threads.com/".into());
        finish(KEY, info)
    }
}
