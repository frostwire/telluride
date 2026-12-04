//! The adult video website videos (`xnxx.com`, `xnxx3.com`).
//!
//! Ported from yt-dlp's `xnxx.py` (`XNXXIE`; see `docs/PORTED.tsv`). The site
//! runs the same player as [`xvideos`](super::xvideos), so the page is parsed
//! the same way (`scrape::js_call_arg` for the title and thumbnail calls).
//!
//! # URLs handled
//!
//! `http`/`https` URLs on `www.xnxx.com`, `video.xnxx.com`, `www.xnxx3.com` or
//! `video.xnxx3.com` whose path starts with `/video-ID/` or `/videoID/`
//! (letters and digits), for example `https://www.xnxx.com/video-1l5j5ls2/slug`.
//! [`Xnxx::suitable`](super::Extractor::suitable) is the only entry point;
//! the id parser is private.
//!
//! # How extraction works
//!
//! One page request. The player script calls `setVideoUrlLow('...')`,
//! `setVideoUrlHigh('...')` and `setVideoHLS('...')`: the first two give
//! progressive MP4s (ids `low`, `high`), the HLS master is expanded into
//! renditions (`hls-...`). Protocol-relative URLs get `https:`. Formats are
//! sorted, then `high` is ranked above `low` (yt-dlp's quality -1/0 and the
//! HLS ladder at 1). HLS renditions are not probed, as in yt-dlp; the core's
//! central probe (`probe::check_info`) drops dead direct links.
//!
//! # What you get
//!
//! Title (`og:title`, falling back to `setVideoTitle`), thumbnail (`og:image`
//! or `setThumbUrl`/`setThumbUrl169`), `duration` (`og:duration`) and
//! `view_count`. `age_limit` is not modelled.
//!
//! # Failures
//!
//! `Unable to extract VideoTitle` (removed video or layout change) and
//! `No video formats found`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::model::Extracted;
use crate::scrape::{
    finish_ordered, format_from_url, get_text, hls_formats, js_call_arg, new_info, rank_above,
};
use crate::url::Url;
use crate::util::str_to_int;

/// The adult video website extractor. See the [module documentation](self).
///
/// # Examples
///
/// ```
/// use telluride::extractor::{xnxx::EXTRACTOR, Extractor};
/// use telluride::url::Url;
///
/// let video = Url::parse("https://www.xnxx.com/video-1l5j5ls2/some_title").unwrap();
/// assert!(EXTRACTOR.suitable(&video));
///
/// let listing = Url::parse("https://www.xnxx.com/tags/teen").unwrap();
/// assert!(!EXTRACTOR.suitable(&listing));
/// ```
pub struct Xnxx;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Xnxx = Xnxx;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "XNXX";

/// The id after `/video-` or `/video`; hosts are `www.`/`video.` of `xnxx.com`/`xnxx3.com`.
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
