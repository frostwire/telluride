//! The video website videos: `rutube.ru/video/ID`, `/live/video/ID`,
//! `/play/embed/ID` and private-link videos.
//!
//! Ported from yt-dlp's `rutube.py` (`RutubeIE`, `RutubeEmbedIE`; see
//! `docs/PORTED.tsv`). Channels, tags, persons and playlists are not ported.
//!
//! # URLs handled
//!
//! [`video_id`] returns `(id, is_numeric_embed)` for `http`/`https` URLs on
//! `rutube.ru` (no `www.`):
//!
//! - `https://rutube.ru/video/32HEXCHARS/`, `/video/private/32HEX?p=KEY`,
//!   `/live/video/32HEX`, `/embed/32HEX`, `/play/embed/32HEX`: the 32
//!   character id is the video id;
//! - `https://rutube.ru/play/embed/22234617` (or `/video/embed/NUMBER`): a
//!   numeric embed id that the API must resolve to the real one.
//!
//! # How extraction works
//!
//! Two JSON calls, both with `format=json` and any other query parameters of
//! the URL carried over (this is how the private key `p=` reaches the API):
//! `https://rutube.ru/api/play/options/ID/` and
//! `https://rutube.ru/api/video/ID/`. For a known id they are independent and
//! run together; for a numeric embed id the options come first and name the
//! `effective_video`. `video_balancer` maps format ids (typically `m3u8`,
//! `default`) to URLs; every `.m3u8` is expanded into renditions named after
//! the balancer key, other URLs are kept as is. `live_streams.hls[]` entries
//! are expanded as well.
//!
//! # What you get
//!
//! `webpage_url` is `https://rutube.ru/video/ID/`; title, description,
//! thumbnail, `duration`, `uploader` (author name), `upload_date` (from
//! `created_ts`), `view_count` (`hits`).
//!
//! # Failures
//!
//! `Unable to resolve the embedded video id`, `Unable to extract title`,
//! API HTTP errors (geo-blocked or removed videos answer 4xx with a JSON
//! body; geo-blocking is common for the video website from abroad), and `No video
//! formats found` when the balancer is empty.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::Extracted;
use crate::scrape::{finish, format_from_url, get_json, hls_formats, new_info, str_at, u64_at, url_or_none};
use crate::url::Url;
use crate::util::unified_date;
use serde_json::Value;

/// The video website extractor. See the [module documentation](self).
pub struct Rutube;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Rutube = Rutube;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Rutube";

/// `(id, is_numeric_embed)`; the numeric embed id is resolved through the
/// API before the video can be requested. `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::rutube::video_id;
/// use telluride::url::Url;
///
/// let id = "3eac3b4561676c17df9132a9a1e62e3e";
/// let page = Url::parse(&format!("https://rutube.ru/video/{id}/")).unwrap();
/// assert_eq!(video_id(&page), Some((id.to_string(), false)));
///
/// let numeric = Url::parse("https://rutube.ru/play/embed/22234617").unwrap();
/// assert_eq!(video_id(&numeric), Some(("22234617".to_string(), true)));
///
/// assert_eq!(video_id(&Url::parse("https://rutube.ru/channel/1/").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<(String, bool)> {
    let s = url.to_string();
    if let Some(c) = crate::re!(r"^https?://rutube\.ru/(?:(?:live/)?video(?:/private)?|(?:play/)?embed)/([\da-z]{32})").captures(&s) {
        return Some((c[1].to_string(), false));
    }
    crate::re!(r"^https?://rutube\.ru/(?:video|play)/embed/([0-9]+)(?:[?#/]|$)")
        .captures(&s)
        .map(|c| (c[1].to_string(), true))
}

/// `base?format=json&...` with the URL's own query parameters carried over (the private-video key `p=` among them).
/// `extra` goes right after `format=json`.
fn with_query(base: &str, url: &Url, extra: &[&str]) -> String {
    let mut parts = vec!["format=json".to_string()];
    parts.extend(extra.iter().map(|e| e.to_string()));
    if let Some(q) = &url.query {
        parts.extend(q.split('&').filter(|p| !p.is_empty() && !p.starts_with("format=")).map(str::to_string));
    }
    format!("{base}?{}", parts.join("&"))
}

/// yt-dlp's `_download_api_options` check: with `no_404=true` a blocked video answers 200 with a
/// `blocking_rule` detail whose first language title is the reason to show the user.
fn check_not_blocked(options: &Value) -> Result<()> {
    if str_at(options, &["detail", "type"]).as_deref() != Some("blocking_rule") {
        return Ok(());
    }
    let reason = options
        .pointer("/detail/languages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|l| l.get("title").and_then(Value::as_str).filter(|t| !t.is_empty()))
        .unwrap_or("Request is blocked for unknown reasons");
    Err(Error::extractor(KEY, reason))
}

impl Extractor for Rutube {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let (id, numeric) = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let options_request = Request::get(with_query(&format!("https://rutube.ru/api/play/options/{id}/"), url, &["no_404=true"]));
        let (options, video_id, video) = if numeric {
            // the embedded id must be resolved before the video can be asked for
            let options = get_json(ctx.fetcher, &options_request)?;
            check_not_blocked(&options)?;
            let video_id = str_at(&options, &["effective_video"]).ok_or_else(|| Error::extractor(KEY, "Unable to resolve the embedded video id"))?;
            let video = get_json(ctx.fetcher, &Request::get(with_query(&format!("https://rutube.ru/api/video/{video_id}/"), url, &[])))?;
            (options, video_id, video)
        } else {
            // the id is known: both calls are independent, so they go out together
            let video_request = Request::get(with_query(&format!("https://rutube.ru/api/video/{id}/"), url, &[]));
            let mut answers = crate::util::par_map(&[options_request, video_request], |r| get_json(ctx.fetcher, r));
            let video = answers.pop().ok_or_else(|| Error::extractor(KEY, "no answer"))?;
            let options = answers.pop().ok_or_else(|| Error::extractor(KEY, "no answer"))?;
            // the options error came first when the calls ran one after the other: it still does
            let options = options?;
            check_not_blocked(&options)?;
            (options, id, video?)
        };
        let title = str_at(&video, &["title"]).ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut streams = Vec::new();
        for (format_id, u) in options.get("video_balancer").and_then(Value::as_object).into_iter().flatten() {
            let Some(u) = u.as_str().and_then(url_or_none) else { continue };
            let hls = crate::scrape::determine_ext(&u).as_deref() == Some("m3u8");
            streams.push((format_id.as_str(), u, hls));
        }
        for s in options.pointer("/live_streams/hls").and_then(Value::as_array).into_iter().flatten() {
            if let Some(u) = str_at(s, &["url"]).and_then(|u| url_or_none(&u)) {
                streams.push(("hls", u, true));
            }
        }
        let vid = str_at(&video, &["id"]).unwrap_or_else(|| video_id.clone());
        let mut info = new_info("rutube", KEY, &vid, &title, &format!("https://rutube.ru/video/{vid}/"));
        info.formats = crate::util::par_map(&streams, |(id, url, hls)| {
            if *hls {
                hls_formats(ctx.fetcher, url, id, false)
            } else {
                vec![format_from_url(id, url)]
            }
        }).into_iter().flatten().collect();
        info.description = str_at(&video, &["description"]);
        info.thumbnail = str_at(&video, &["thumbnail_url"]);
        info.duration = u64_at(&video, &["duration"]);
        info.uploader = str_at(&video, &["author", "name"]);
        info.upload_date = str_at(&video, &["created_ts"]).and_then(|d| unified_date(&d));
        info.view_count = u64_at(&video, &["hits"]);
        finish(KEY, info)
    }
}
