//! XNXX (`xnxx.com`, `xnxx3.com`), ported from yt-dlp's `xnxx.py`. Same player
//! as XVideos: the page's script lists the low/high MP4s and the HLS ladder.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::model::Extracted;
use crate::scrape::{
    finish_ordered, format_from_url, get_text, hls_formats, js_call_arg, new_info, rank_above,
};
use crate::url::Url;
use crate::util::str_to_int;

/// `https://www.xnxx.com/video-ID/slug`, `https://video.xnxx.com/videoNNN/slug`.
pub struct Xnxx;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Xnxx = Xnxx;

const KEY: &str = "XNXX";

fn video_id(url: &Url) -> Option<String> {
    if !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    if !crate::re!(r"^(?:video|www)\.xnxx3?\.com$").is_match(&url.host) {
        return None;
    }
    crate::re!(r"^/video-?([0-9a-z]+)/")
        .captures(&url.path)
        .map(|c| c[1].to_string())
}

impl Extractor for Xnxx {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let page = get_text(ctx.fetcher, &url.to_string())?;
        let title = crate::html::meta_content(&page, &["og:title"])
            .or_else(|| js_call_arg(&page, "setVideoTitle"))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract VideoTitle"))?;
        let mut info = new_info(KEY, KEY, &id, &title, &url.to_string());
        for c in crate::re!(
            r#"setVideo(?:Url(Low|High)|HLS)\s*\(\s*(?:"((?:https?:)?//[^"]+?)"|'((?:https?:)?//[^']+?)')"#
        )
        .captures_iter(&page)
        {
            let Some(raw) = c.get(2).or_else(|| c.get(3)).map(|m| m.as_str()) else {
                continue;
            };
            let format_url = raw
                .strip_prefix("//")
                .map_or_else(|| raw.to_string(), |rest| format!("https://{rest}"));
            if crate::scrape::determine_ext(&format_url).as_deref() == Some("m3u8") {
                info.formats
                    .extend(hls_formats(ctx.fetcher, &format_url, "hls", false));
            } else if let Some(quality) = c.get(1) {
                let id = quality.as_str().to_lowercase();
                info.formats.push(format_from_url(&id, &format_url));
            }
        }
        info.thumbnail = crate::html::meta_content(&page, &["og:image"])
            .or_else(|| js_call_arg(&page, "setThumbUrl"))
            .or_else(|| js_call_arg(&page, "setThumbUrl169"));
        info.duration = crate::html::meta_content(&page, &["og:duration"])
            .and_then(|d| d.trim().parse().ok());
        info.view_count = crate::re!(r#"id=["']nb-views-number[^>]+>([\d,.]+)"#)
            .captures(&page)
            .and_then(|c| str_to_int(&c[1]));
        crate::formats::sort::sort_formats(&mut info.formats);
        // yt-dlp: low has quality -1, high 0, and the HLS ladder 1.
        rank_above(&mut info.formats, "high", "low");
        finish_ordered(KEY, info)
    }
}
