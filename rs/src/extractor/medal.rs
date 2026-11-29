//! Medal.tv clips (`medal.tv/games/GAME/clips/ID`), ported from yt-dlp's
//! `medaltv.py`. The content API answers the source MP4 and an HLS master
//! (kept as a single manifest format). When the API withholds both (clips of
//! private games), the unauthenticated social-video redirect is used.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Method, Request};
use crate::model::Extracted;
use crate::scrape::{
    finish, format_from_url, json_get, json_with_status, new_info, str_at, u64_at, url_or_none,
};
use crate::url::Url;
use serde_json::Value;

/// Medal.tv clip URLs.
pub struct Medal;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Medal = Medal;

const KEY: &str = "MedalTV";

/// The clip id, per yt-dlp's `_VALID_URL`.
pub fn clip_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:www\.)?medal\.tv/games/[^/?#&]+/clips/([^/?#&]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

fn social_video_url(fetcher: &dyn Fetcher, id: &str) -> Option<String> {
    let mut req = Request::get(format!("https://medal.tv/api/content/{id}/socialVideoUrl"));
    req.method = Method::Head;
    let resp = fetcher.fetch(&req).ok().filter(|r| r.status < 400)?;
    url_or_none(&resp.final_url)
}

impl Extractor for Medal {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        clip_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = clip_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let api = format!("https://medal.tv/api/content/{id}");
        let req = Request::get(&api).header("Accept", "application/json");
        let (status, body) = json_with_status(ctx.fetcher, &req)?;
        let content = match body {
            Some(c) if (200..300).contains(&status) => c,
            Some(c) => {
                let msg = str_at(&c, &["errorMessage"]).unwrap_or_default();
                let extra = json_get(&c, &["additionalInfo", "0"]).and_then(Value::as_str).unwrap_or("");
                return Err(if msg.is_empty() {
                    Error::Http { status, url: api }
                } else {
                    Error::extractor(KEY, format!("{msg} ({extra})"))
                });
            }
            None if (200..300).contains(&status) => {
                return Err(Error::Parse("Unable to parse JSON response".into()))
            }
            None => return Err(Error::Http { status, url: api }),
        };
        let mut formats = Vec::new();
        if let Some(hls) = str_at(&content, &["contentUrlHls"]).and_then(|u| url_or_none(&u)) {
            formats.extend(crate::scrape::hls_formats(ctx.fetcher, &hls, "hls", false));
        }
        if let Some(http) = str_at(&content, &["contentUrl"]).and_then(|u| url_or_none(&u)) {
            let mut f = format_from_url("http-source", &http);
            f.ext = "mp4".into();
            formats.push(f);
        }
        formats.retain(|f| !f.url.contains("video/privacy-protected-guest"));
        if formats.is_empty() {
            if let Some(u) = social_video_url(ctx.fetcher, &id) {
                let mut f = format_from_url("social-video", &u);
                f.ext = "mp4".into();
                formats.push(f);
            }
        }
        let title = str_at(&content, &["contentTitle"]).unwrap_or_else(|| id.clone());
        let mut info = new_info("MedalTV", KEY, &id, &title, &url.to_string());
        info.formats = formats;
        info.description = str_at(&content, &["contentDescription"]);
        info.duration = u64_at(&content, &["videoLengthSeconds"]);
        info.view_count = u64_at(&content, &["views"]);
        info.uploader = str_at(&content, &["poster", "displayName"]);
        info.thumbnail = str_at(&content, &["thumbnailUrl"]).and_then(|u| url_or_none(&u));
        info.upload_date = u64_at(&content, &["created"])
            .map(|ms| crate::scrape::date_from_timestamp((ms / 1000) as i64));
        finish(KEY, info)
    }
}
