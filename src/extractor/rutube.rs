//! Rutube videos (`rutube.ru/video/ID`, `/play/embed/ID`), ported from
//! yt-dlp's `rutube.py` (`RutubeIE`, `RutubeEmbedIE`). The `play/options`
//! API lists the HLS balancers; each is a master playlist expanded into
//! renditions. Channels, tags, persons and playlists are not ported.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::Extracted;
use crate::scrape::{finish, format_from_url, get_json, hls_formats, new_info, str_at, u64_at, url_or_none};
use crate::url::Url;
use crate::util::unified_date;
use serde_json::Value;

/// Rutube video and embed URLs.
pub struct Rutube;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Rutube = Rutube;

const KEY: &str = "Rutube";

/// `(id, is_numeric_embed)`; the numeric embed id is resolved through the API.
pub fn video_id(url: &Url) -> Option<(String, bool)> {
    let s = url.to_string();
    if let Some(c) = crate::re!(r"^https?://rutube\.ru/(?:(?:live/)?video(?:/private)?|(?:play/)?embed)/([\da-z]{32})").captures(&s) {
        return Some((c[1].to_string(), false));
    }
    crate::re!(r"^https?://rutube\.ru/(?:video|play)/embed/([0-9]+)(?:[?#/]|$)")
        .captures(&s)
        .map(|c| (c[1].to_string(), true))
}

fn with_query(base: &str, url: &Url) -> String {
    let mut parts = vec!["format=json".to_string()];
    if let Some(q) = &url.query {
        parts.extend(q.split('&').filter(|p| !p.is_empty() && !p.starts_with("format=")).map(str::to_string));
    }
    format!("{base}?{}", parts.join("&"))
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
        let options_request = Request::get(with_query(&format!("https://rutube.ru/api/play/options/{id}/"), url));
        let (options, video_id, video) = if numeric {
            // the embedded id must be resolved before the video can be asked for
            let options = get_json(ctx.fetcher, &options_request)?;
            let video_id = str_at(&options, &["effective_video"]).ok_or_else(|| Error::extractor(KEY, "Unable to resolve the embedded video id"))?;
            let video = get_json(ctx.fetcher, &Request::get(with_query(&format!("https://rutube.ru/api/video/{video_id}/"), url)))?;
            (options, video_id, video)
        } else {
            // the id is known: both calls are independent, so they go out together
            let video_request = Request::get(with_query(&format!("https://rutube.ru/api/video/{id}/"), url));
            let mut answers = crate::util::par_map(&[options_request, video_request], |r| get_json(ctx.fetcher, r));
            let video = answers.pop().ok_or_else(|| Error::extractor(KEY, "no answer"))?;
            let options = answers.pop().ok_or_else(|| Error::extractor(KEY, "no answer"))?;
            // the options error came first when the calls ran one after the other: it still does
            (options?, id, video?)
        };
        let title = str_at(&video, &["title"]).ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut formats = Vec::new();
        for (format_id, u) in options.get("video_balancer").and_then(Value::as_object).into_iter().flatten() {
            let Some(u) = u.as_str().and_then(url_or_none) else { continue };
            if crate::scrape::determine_ext(&u).as_deref() == Some("m3u8") {
                formats.extend(hls_formats(ctx.fetcher, &u, format_id, false));
            } else {
                formats.push(format_from_url(format_id, &u));
            }
        }
        for s in options.pointer("/live_streams/hls").and_then(Value::as_array).into_iter().flatten() {
            if let Some(u) = str_at(s, &["url"]).and_then(|u| url_or_none(&u)) {
                formats.extend(hls_formats(ctx.fetcher, &u, "hls", false));
            }
        }
        let vid = str_at(&video, &["id"]).unwrap_or_else(|| video_id.clone());
        let mut info = new_info("rutube", KEY, &vid, &title, &format!("https://rutube.ru/video/{vid}/"));
        info.formats = formats;
        info.description = str_at(&video, &["description"]);
        info.thumbnail = str_at(&video, &["thumbnail_url"]);
        info.duration = u64_at(&video, &["duration"]);
        info.uploader = str_at(&video, &["author", "name"]);
        info.upload_date = str_at(&video, &["created_ts"]).and_then(|d| unified_date(&d));
        info.view_count = u64_at(&video, &["hits"]);
        finish(KEY, info)
    }
}
