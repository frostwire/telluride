//! The video website videos (`bitchute.com`).
//!
//! Ported from yt-dlp's `bitchute.py` (single videos only; channel and
//! playlist pages are not ported; see `docs/PORTED.tsv`).
//!
//! # URLs handled
//!
//! [`video_id`] accepts `http`/`https` URLs on `bitchute.com`, `www.` or
//! `old.`: `/video/ID`, `/embed/ID` and `/torrent/X/ID`, for example
//! `https://www.bitchute.com/video/UGlrF9o9b-Q/`.
//!
//! # How extraction works
//!
//! The video website's beta JSON API (`https://api.bitchute.com/api/beta/`, POST with
//! `{"video_id": ID}`):
//!
//! 1. `video/media` returns `media_url`. A `.m3u8` URL (live) is expanded as
//!    HLS. Otherwise the file lives on one of a set of `seedNN.bitchute.com`
//!    hosts, and the one named in the URL is often down, so
//!    [`candidate_urls`] lists the same path on every known seed host and a
//!    HEAD request picks the first that answers below 400 (its
//!    `Content-Length` becomes `filesize`). This HEAD probe is the one
//!    deliberate exception to "extractors do not probe": it chooses a host,
//!    it does not validate the final link.
//! 2. `video` supplies the title, description, thumbnail, publish date,
//!    duration and view count; `channel` the uploader name. Both are
//!    best-effort: when they fail, the id is the title.
//!
//! # What you get
//!
//! One progressive format (or HLS renditions), id, title, description,
//! thumbnail, `upload_date`, `duration`, `view_count`, `uploader`, and
//! `webpage_url` normalised to `https://www.bitchute.com/video/ID/`.
//!
//! # Failures
//!
//! A 403 whose error reason mentions a location is reported as
//! `... This video is geo-restricted`; other non-2xx answers are
//! [`Error::Http`]; no reachable seed gives `Video is unavailable. Please
//! make sure this video is playable in the browser before reporting this
//! issue.` The seed host list is the likeliest thing to go stale.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Method, Request};
use crate::model::Extracted;
use crate::scrape::{finish, format_from_url, json_with_status, new_info, str_at, u64_at};
use crate::url::Url;
use crate::util::{parse_duration, unified_date};
use serde_json::{json, Value};

/// The video website extractor. See the [module documentation](self).
pub struct BitChute;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: BitChute = BitChute;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "BitChute";
/// Base of the beta JSON API.
const API: &str = "https://api.bitchute.com/api/beta/";
/// Known `seedNN` storage hosts, copied from yt-dlp, tried when the one in the media URL is dead.
const SEED_HOSTS: [&str; 16] = [
    "seed122", "seed125", "seed126", "seed128", "seed132", "seed150", "seed151", "seed152",
    "seed153", "seed167", "seed171", "seed177", "seed305", "seed307", "seedp29xb", "zb10-7gsop1v78",
];

/// The video id, as yt-dlp's `_VALID_URL` captures it; `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::bitchute::video_id;
/// use telluride::url::Url;
///
/// let url = Url::parse("https://www.bitchute.com/video/UGlrF9o9b-Q/").unwrap();
/// assert_eq!(video_id(&url).as_deref(), Some("UGlrF9o9b-Q"));
///
/// let embed = Url::parse("https://old.bitchute.com/embed/UGlrF9o9b-Q").unwrap();
/// assert_eq!(video_id(&embed).as_deref(), Some("UGlrF9o9b-Q"));
///
/// assert_eq!(video_id(&Url::parse("https://www.bitchute.com/channel/x/").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:(?:www|old)\.)?bitchute\.com/(?:video|embed|torrent/[^/?#]+)/([^/?#&]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// POST `data` as JSON to an API endpoint, returning the status and the body when it is JSON.
fn call_api(fetcher: &dyn Fetcher, endpoint: &str, data: &Value) -> Result<(u16, Option<Value>)> {
    let req = Request::post_json(format!("{API}{endpoint}"), &data.to_string())
        .header("Accept", "application/json");
    json_with_status(fetcher, &req)
}

/// [`call_api`] that turns a geo-block (403 with a location reason) and any non-2xx into an error.
fn call_api_ok(fetcher: &dyn Fetcher, endpoint: &str, data: &Value) -> Result<Value> {
    let (status, body) = call_api(fetcher, endpoint, data)?;
    if status == 403 {
        let msg = body
            .as_ref()
            .and_then(|b| b.get("errors"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|e| str_at(e, &["context"]).as_deref() == Some("reason"))
            .filter_map(|e| str_at(e, &["message"]))
            .collect::<Vec<_>>()
            .join(". ");
        if msg.contains("location") {
            return Err(Error::extractor(KEY, format!("{msg}. This video is geo-restricted")));
        }
    }
    match (status, body) {
        (200..=299, Some(b)) => Ok(b),
        (200..=299, None) => Err(Error::Parse("Unable to parse JSON response".into())),
        _ => Err(Error::Http { status, url: format!("{API}{endpoint}") }),
    }
}

/// The URLs worth probing: the media URL itself and, for `seedNN` hosts, the
/// same path on every other known seed (deduplicated, original first). Media
/// URLs on other hosts yield just themselves.
///
/// # Examples
///
/// ```
/// use telluride::extractor::bitchute::candidate_urls;
///
/// let urls = candidate_urls("https://seed122.bitchute.com/abc/file.mp4");
/// assert_eq!(urls[0], "https://seed122.bitchute.com/abc/file.mp4");
/// assert!(urls.contains(&"https://seed125.bitchute.com/abc/file.mp4".to_string()));
///
/// assert_eq!(candidate_urls("https://cdn.example.com/a.mp4").len(), 1);
/// ```
pub fn candidate_urls(media_url: &str) -> Vec<String> {
    let re = crate::re!(r"^(https?://)(seed\d+)(\.bitchute\.com)");
    let mut out: Vec<String> = vec![media_url.to_string()];
    if let Some(c) = re.captures(media_url) {
        let tail = &media_url[c.get(0).map_or(0, |m| m.end())..];
        for host in SEED_HOSTS {
            let u = format!("{}{}{}{}", &c[1], host, &c[3], tail);
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

/// HEAD `url`: `Some(content_length)` when it answers below 400, `None` otherwise.
fn probe(fetcher: &dyn Fetcher, url: &str) -> Option<Option<u64>> {
    let mut req = Request::get(url);
    req.method = Method::Head;
    let resp = fetcher.fetch(&req).ok()?;
    (resp.status < 400).then(|| resp.header("content-length").and_then(|l| l.trim().parse().ok()))
}

impl Extractor for BitChute {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let data = json!({ "video_id": id });
        let media = call_api_ok(ctx.fetcher, "video/media", &data)?;
        let media_url = str_at(&media, &["media_url"])
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract media_url"))?;
        let mut formats = Vec::new();
        if crate::scrape::determine_ext(&media_url).as_deref() == Some("m3u8") {
            formats.extend(crate::scrape::hls_formats(ctx.fetcher, &media_url, "hls", true));
        } else if let Some((u, size)) = candidate_urls(&media_url)
            .into_iter()
            .find_map(|u| probe(ctx.fetcher, &u).map(|s| (u, s)))
        {
            let mut f = format_from_url("0", &u);
            f.filesize = size;
            formats.push(f);
        }
        if formats.is_empty() {
            return Err(Error::extractor(
                KEY,
                "Video is unavailable. Please make sure this video is playable in the browser before reporting this issue.",
            ));
        }
        let video = call_api_ok(ctx.fetcher, "video", &data).unwrap_or(Value::Null);
        let channel = str_at(&video, &["channel", "channel_id"])
            .and_then(|c| call_api_ok(ctx.fetcher, "channel", &json!({ "channel_id": c })).ok());
        let title = str_at(&video, &["video_name"]).unwrap_or_else(|| id.clone());
        let mut info = new_info("BitChute", KEY, &id, &title, &format!("https://www.bitchute.com/video/{id}/"));
        info.formats = formats;
        info.description = str_at(&video, &["description"]);
        info.thumbnail = str_at(&video, &["thumbnail_url"]).and_then(|t| crate::scrape::url_or_none(&t));
        info.upload_date = str_at(&video, &["date_published"]).and_then(|d| unified_date(&d));
        info.duration = str_at(&video, &["duration"]).and_then(|d| parse_duration(&d));
        info.view_count = u64_at(&video, &["view_count"]);
        info.uploader = channel
            .as_ref()
            .and_then(|c| str_at(c, &["profile_name"]))
            .or_else(|| str_at(&video, &["channel", "channel_name"]));
        finish(KEY, info)
    }
}
