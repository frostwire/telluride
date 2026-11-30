//! Threads posts (`threads.net|threads.com/@USER/post/CODE`, `/t/CODE`).
//!
//! yt-dlp has no Threads extractor (checked at its commit da452a5), so this
//! one is ours, built on the same footing as [`super::instagram`]: Threads is
//! Meta's, serves the same kind of page, and its post objects carry the same
//! `video_versions` list. Only an ordinary request is made. A logged-out
//! client currently gets Threads' "Log in" shell with no post data, and the
//! only ways past it (browser impersonation, a replayed web session, private
//! GraphQL document ids) are not something Telluride does, so the usual
//! outcome is a clear login message. A page that does carry the video is
//! extracted. See `SITES.md`.

use super::instagram::{find_video_media, media_formats, media_thumbnail, page_blobs};
use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Request};
use crate::model::Extracted;
use crate::scrape::{date_from_timestamp, finish, new_info, str_at, truncate_string, u64_at};
use crate::url::Url;
use serde_json::Value;

/// Threads post URLs.
pub struct Threads;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Threads = Threads;

const KEY: &str = "Threads";
const NAME: &str = "threads";

/// The post code of a Threads URL.
pub fn post_code(url: &Url) -> Option<String> {
    let re = crate::re!(r"^https?://(?:www\.)?threads\.(?:net|com)/(?:@[\w.]+/post|t)/([\w-]+)");
    re.captures(&url.to_string()).map(|c| c[1].to_string())
}

/// The post object a page carries: the one whose `code` is `code` if there is
/// one, else the first video post.
pub fn video_post(page: &str, code: &str) -> Option<Value> {
    let blobs = page_blobs(page);
    let mut first = None;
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
                    let has_video = m
                        .get("video_versions")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty());
                    if has_video {
                        if str_at(v, &["code"]).as_deref() == Some(code) {
                            return Some(v.clone());
                        }
                        first.get_or_insert(v);
                    } else {
                        stack.extend(m.values().rev());
                    }
                }
                Value::Array(a) => stack.extend(a.iter().rev()),
                _ => {}
            }
        }
    }
    first.cloned().or_else(|| blobs.iter().find_map(|b| find_video_media(b).cloned()))
}

/// Threads' logged-out answer: the login page.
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
        let page = get_ok(ctx.fetcher, &Request::get(page_url.clone()))?.text();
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
