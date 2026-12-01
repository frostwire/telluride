//! BitChute (`bitchute.com`), ported from yt-dlp's `bitchute.py` (single
//! videos; channel and playlist pages are not ported). The beta JSON API
//! answers the media URL, which is then probed with HEAD across the known
//! seed hosts, as yt-dlp does.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Method, Request};
use crate::model::Extracted;
use crate::scrape::{finish, format_from_url, json_with_status, new_info, str_at, u64_at};
use crate::url::Url;
use crate::util::{parse_duration, unified_date};
use serde_json::{json, Value};

/// `https://www.bitchute.com/video/ID` and `/embed/ID`, `/torrent/X/ID`.
pub struct BitChute;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: BitChute = BitChute;

const KEY: &str = "BitChute";
const API: &str = "https://api.bitchute.com/api/beta/";
const SEED_HOSTS: [&str; 16] = [
    "seed122", "seed125", "seed126", "seed128", "seed132", "seed150", "seed151", "seed152",
    "seed153", "seed167", "seed171", "seed177", "seed305", "seed307", "seedp29xb", "zb10-7gsop1v78",
];

/// The video id, as yt-dlp's `_VALID_URL` captures it.
pub fn video_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:(?:www|old)\.)?bitchute\.com/(?:video|embed|torrent/[^/?#]+)/([^/?#&]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

fn call_api(fetcher: &dyn Fetcher, endpoint: &str, data: &Value) -> Result<(u16, Option<Value>)> {
    let req = Request::post_json(format!("{API}{endpoint}"), &data.to_string())
        .header("Accept", "application/json");
    json_with_status(fetcher, &req)
}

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
/// same path on every other known seed (deduplicated, original first).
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
