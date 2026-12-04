//! The adult video website videos (`xvideos.com`, `xvideos2.com`, `xvideos.es`), embed frames
//! and `#quickies` links.
//!
//! Ported from yt-dlp's `xvideos.py` (`XVideosIE`, `XVideosQuickiesIE`; see
//! `docs/PORTED.tsv`). `age_limit` is not modelled.
//!
//! # URLs handled
//!
//! [`XVideos::suitable`](super::Extractor::suitable) accepts `http`/`https`
//! URLs shaped like (the id is lowercase letters and digits):
//!
//! - `https://www.xvideos.com/video.ID/slug` and `/videoNNN/slug` (also any
//!   subdomain of `xvideos.com`/`xvideos2.com`, and `xvideos.es`);
//! - `https://www.xvideos.com/embedframe/ID` (also `flashservice.`) and the
//!   old `static-hw.xvideos.com/swf/xv-player.swf?id_video=ID`;
//! - quickies: any `xvideos.com` profile/channel/simple page URL with the
//!   fragment `#quickies/a/ID`.
//!
//! A quickie is rewritten to `https://DOMAIN/videoID/_` (a made-up slug, as
//! yt-dlp does; a `.` follows `video` when the id is not purely numeric) and
//! extracted as a normal video page.
//!
//! # How extraction works
//!
//! One page request. The player script carries `setVideoUrlLow('...')`,
//! `setVideoUrlHigh('...')` (progressive MP4s, ids `mp4-low` / `mp4-high`) and
//! `setVideoHLS('...')` (the quality ladder, expanded into `hls-...`
//! renditions). A legacy `flv_url=` is also honoured. The HLS renditions are
//! checked with `scrape::check_formats` before being offered, as yt-dlp's
//! `_check_formats` does, because some playlists list broken ones. The
//! progressive links are listed as they come: they are often the same URL
//! and some answer 4xx to non-browsers, so the core's central probe
//! (`probe::check_info`) drops the dead ones. `mp4-high` is ranked above
//! `mp4-low`.
//!
//! # What you get
//!
//! Title (`<title>`, `setVideoTitle` or `og:title`), thumbnail (the 16:9 one;
//! AVIF is skipped because FrostWire's clients cannot draw it, falling back to
//! `og:image`), `duration` and the formats above.
//!
//! # Failures
//!
//! `XVideos said: MESSAGE` for the site's own error box (removed, private or
//! restricted video), `Unable to extract title`, and `No video formats found`.
//! When the site changes, look at the `setVideo*` calls first.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::model::{Extracted, Format};
use crate::scrape::{
    check_formats, clean_html, finish_ordered, format_from_url, get_text, hls_formats, js_call_arg,
    new_info, rank_above,
};
use crate::url::{percent_decode, Url};
use crate::util::{html_unescape, parse_duration};

/// The adult video website extractor. See the [module documentation](self).
///
/// # Examples
///
/// ```
/// use telluride::extractor::{xvideos::EXTRACTOR, Extractor};
/// use telluride::url::Url;
///
/// let video = Url::parse("https://www.xvideos.com/video.ucuvbkfda4e/some_title").unwrap();
/// assert!(EXTRACTOR.suitable(&video));
///
/// let quickie = Url::parse("https://www.xvideos.com/profiles/someone#quickies/a/12345").unwrap();
/// assert!(EXTRACTOR.suitable(&quickie));
///
/// let other = Url::parse("https://www.xvideos.com/tags/teen").unwrap();
/// assert!(!EXTRACTOR.suitable(&other));
/// ```
pub struct XVideos;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: XVideos = XVideos;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "XVideos";

/// What an adult video website URL names.
enum Target {
    /// A video page (or embed): the video id.
    Video(String),
    /// A `#quickies/a/ID` link on `domain`.
    Quickie { domain: String, id: String },
}

/// Classifies `url` as a video/embed page or a quickies link; `None` for other URLs.
fn target(url: &Url) -> Option<Target> {
    if !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    let mut hostpath = format!("{}{}", url.host, url.path);
    if let Some(q) = &url.query {
        hostpath.push('?');
        hostpath.push_str(q);
    }
    if let Some(c) = crate::re!(
        r"^(?:(?:[^/]+\.)?xvideos2?\.com/video\.?|(?:www\.)?xvideos\.es/video\.?|(?:www|flashservice)\.xvideos\.com/embedframe/|static-hw\.xvideos\.com/swf/xv-player\.swf\?.*?\bid_video=)([0-9a-z]+)"
    )
    .captures(&hostpath)
    {
        return Some(Target::Video(c[1].to_string()));
    }
    let fragment = url.fragment.as_deref()?;
    let id = fragment.strip_prefix("quickies/a/")?;
    let ok_id = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let domain_ok = crate::re!(r"^(?:[^/?#]+\.)?xvideos2?\.com$").is_match(&url.host);
    let path_ok = crate::re!(r"^/(?:(?:profiles|amateur-channels)/)?[^/?#]+$").is_match(&url.path);
    (ok_id && domain_ok && path_ok).then(|| Target::Quickie {
        domain: url.host.clone(),
        id: id.to_string(),
    })
}

/// Title from `<title>`, the `setVideoTitle` call or `og:title`.
fn title_of(page: &str) -> Option<String> {
    crate::re!(r"<title>(.+?)\s+-\s+XVID")
        .captures(page)
        .map(|c| html_unescape(&c[1]).into_owned())
        .or_else(|| js_call_arg(page, "setVideoTitle").map(|t| html_unescape(&t).into_owned()))
        .or_else(|| crate::html::meta_content(page, &["og:title"]))
}

/// yt-dlp prefers the 16:9 thumbnail; AVIF is skipped because FrostWire's
/// clients cannot draw it, falling back to `og:image`.
fn thumbnail_of(page: &str) -> Option<String> {
    [js_call_arg(page, "setThumbUrl169"), js_call_arg(page, "setThumbUrl")]
        .into_iter()
        .flatten()
        .find(|t| !t.split('?').next().unwrap_or("").ends_with(".avif"))
        .or_else(|| crate::html::meta_content(page, &["og:image"]))
}

/// Duration from `og:duration`, else from the page's duration badge.
fn duration_of(page: &str) -> Option<u64> {
    crate::html::meta_content(page, &["og:duration"])
        .and_then(|d| d.trim().parse::<u64>().ok())
        .filter(|d| *d > 0)
        .or_else(|| {
            crate::re!(r#"<span[^>]+class=["']duration["'][^>]*>.*?(\d[^<]+)"#)
                .captures(page)
                .and_then(|c| parse_duration(&c[1]))
        })
}

/// Every `setVideoKind('http...')` call as (kind, url).
fn video_calls(page: &str) -> Vec<(String, String)> {
    crate::re!(r#"setVideo([^(]+)\((?:"(http[^"]+)"|'(http[^']+)')\)"#)
        .captures_iter(page)
        .filter_map(|c| {
            let url = c.get(2).or_else(|| c.get(3))?.as_str().to_string();
            Some((c[1].to_string(), url))
        })
        .collect()
}

/// The legacy flv link, the progressive MP4s and the (checked) HLS renditions.
fn formats_of(ctx: &Context<'_>, page: &str) -> Vec<Format> {
    let mut formats = Vec::new();
    if let Some(c) = crate::re!(r"flv_url=(.+?)&").captures(page) {
        let url = percent_decode(&c[1]);
        if !url.is_empty() {
            formats.push(format_from_url("flv", &url));
        }
    }
    for (kind, url) in video_calls(page) {
        match kind.to_lowercase().as_str() {
            "hls" => {
                let mut hls = hls_formats(ctx.fetcher, &url, "hls", false);
                check_formats(ctx.fetcher, &mut hls);
                formats.extend(hls);
            }
            quality @ ("urllow" | "urlhigh") => {
                let ext = crate::scrape::determine_ext(&url).unwrap_or_else(|| "mp4".into());
                formats.push(format_from_url(&format!("{ext}-{}", &quality[3..]), &url));
            }
            _ => {}
        }
    }
    formats
}

impl Extractor for XVideos {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        target(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let (id, page_url) = match target(url) {
            Some(Target::Video(id)) => (id, url.to_string()),
            // yt-dlp hands a quickie to the video extractor under a made-up slug.
            Some(Target::Quickie { domain, id }) => {
                let dot = if id.bytes().all(|b| b.is_ascii_digit()) { "" } else { "." };
                let page = format!("https://{domain}/video{dot}{id}/_");
                (id, page)
            }
            None => return Err(Error::Unsupported(url.to_string())),
        };
        let page = get_text(ctx.fetcher, &page_url)?;
        if let Some(c) = crate::re!(r#"<h1 class="inlineError">(.+?)</h1>"#).captures(&page) {
            return Err(Error::extractor(
                KEY,
                format!("{KEY} said: {}", clean_html(&c[1])),
            ));
        }
        let title = title_of(&page)
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut info = new_info(KEY, KEY, &id, &title, &page_url);
        info.thumbnail = thumbnail_of(&page);
        info.duration = duration_of(&page);
        info.formats = formats_of(ctx, &page);
        crate::formats::sort::sort_formats(&mut info.formats);
        // yt-dlp ranks `mp4-low` (quality -2) below `mp4-high`; the better one goes last.
        rank_above(&mut info.formats, "mp4-high", "mp4-low");
        finish_ordered(KEY, info)
    }
}
