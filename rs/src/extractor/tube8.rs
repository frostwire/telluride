//! Tube8 (`tube8.com`). yt-dlp marks its `tube8.py` as broken (`_WORKING = False`) because it
//! still reads the site's old flashvars, but the site works: a video page is built on the same
//! engine as YouPorn's, with `"mediaDefinitions"` whose `hls` and `mp4` entries are endpoints
//! (`/media/hls/?s=...`, `/media/mp4/?s=...`) answering the real per-quality lists.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Request};
use crate::model::{Extracted, Info};
use crate::scrape::{
    finish, format_from_url, hls_formats_with, json_array, new_info, search_json, url_or_none,
};
use crate::url::Url;
use serde_json::Value;

/// `tube8.com/<category>/<slug>/<id>/` and `tube8.com/porn-video/<id>/`.
pub struct Tube8;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Tube8 = Tube8;

const KEY: &str = "Tube8";

/// The numeric video id of a Tube8 watch URL.
pub fn video_id(url: &Url) -> Option<String> {
    if url.host != "tube8.com" && url.host != "www.tube8.com" {
        return None;
    }
    let segs: Vec<&str> = url.path.split('/').filter(|s| !s.is_empty()).collect();
    let last = segs.last()?;
    (segs.len() >= 2 && last.bytes().all(|b| b.is_ascii_digit())).then(|| (*last).to_string())
}

fn page_request(url: &str) -> Request {
    let mut req = Request::get(url).header("Cookie", "age_verified=1");
    for (k, v) in crate::http::std_headers() {
        req.headers.entry(k).or_insert(v);
    }
    req
}

fn extract_video(ctx: &Context<'_>, url: &Url, id: &str) -> Result<Extracted> {
    let page = get_ok(ctx.fetcher, &page_request(&url.to_string()))?.text();
    let definitions = search_json(&page, crate::re!(r#""mediaDefinitions"\s*:\s*"#))
        .and_then(|v| v.as_array().cloned())
        .ok_or_else(|| Error::extractor(KEY, "Video unavailable: no media on the page"))?;
    let endpoint = |kind: &str| -> Option<String> {
        definitions
            .iter()
            .filter(|d| d.get("format").and_then(Value::as_str) == Some(kind))
            .find_map(|d| d.get("videoUrl").and_then(Value::as_str).and_then(url_or_none))
    };
    // both lists are asked for at once
    let mut lists = crate::util::par_map(&["hls", "mp4"], |kind| {
        endpoint(kind)
            .map(|u| json_array(ctx.fetcher, &page_request(&u)))
            .unwrap_or_default()
    });
    let mp4 = lists.pop().unwrap_or_default();
    let hls = lists.pop().unwrap_or_default();
    let hls_urls: Vec<String> = hls
        .iter()
        .filter_map(|v| v.get("videoUrl").and_then(Value::as_str).and_then(url_or_none))
        .collect();
    let mut formats = Vec::new();
    for expanded in crate::util::par_map(&hls_urls, |u| {
        hls_formats_with(ctx.fetcher, u, Some("hls"), false)
    }) {
        formats.extend(expanded);
    }
    // The plain MP4 links are listed as they come; the core drops the dead ones.
    for def in &mp4 {
        let Some(u) = def.get("videoUrl").and_then(Value::as_str).and_then(url_or_none) else {
            continue;
        };
        let height = def.get("quality").and_then(|q| match q {
            Value::String(s) => s.trim().parse::<u32>().ok(),
            Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
            _ => None,
        });
        let id = height.map_or_else(|| formats.len().to_string(), |h| format!("{h}p"));
        let mut f = format_from_url(&id, &u);
        f.height = height;
        f.ext = "mp4".into();
        formats.push(f);
    }

    let title = html::meta_content(&page, &["og:title"])
        .map(|t| t.trim_end_matches(" - Tube8").trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| format!("tube8 {id}"));
    let mut info: Info = new_info("Tube8", KEY, id, &title, &url.to_string());
    info.description = html::meta_content(&page, &["og:description"]);
    info.thumbnail = html::meta_content(&page, &["og:image"]);
    info.formats = formats;
    info.ext = "mp4".into();
    finish(KEY, info)
}

impl Extractor for Tube8 {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        extract_video(ctx, url, &id)
    }
}
