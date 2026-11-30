//! XVideos (`xvideos.com`, `xvideos2.com`, `xvideos.es`, embed frames and
//! `#quickies` links), ported from yt-dlp's `xvideos.py`.
//!
//! The page's player script carries `setVideoUrlLow/High` (progressive MP4s)
//! and `setVideoHLS` (the quality ladder). Like yt-dlp, the HLS renditions are
//! checked before being offered, because some playlists list broken ones.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::model::{Extracted, Format};
use crate::scrape::{check_formats, clean_html, finish, format_from_url, get_text, hls_formats, new_info};
use crate::url::{percent_decode, Url};
use crate::util::{html_unescape, parse_duration};

/// `https://www.xvideos.com/video.ID/slug`, `/videoNNN/slug`, `/embedframe/ID`.
pub struct XVideos;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: XVideos = XVideos;

const KEY: &str = "XVideos";

enum Target {
    /// A video page (or embed): the video id.
    Video(String),
    /// A `#quickies/a/ID` link on `domain`.
    Quickie { domain: String, id: String },
}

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

/// The first quoted argument of `html5player.setName(...)`, either quote style.
fn js_arg(page: &str, name: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(
        r#"{name}\s*\(\s*(?:"([^"]+)"|'([^']+)')"#
    ))
    .ok()?;
    re.captures(page)
        .and_then(|c| c.get(1).or_else(|| c.get(2)))
        .map(|m| m.as_str().to_string())
}

fn title_of(page: &str) -> Option<String> {
    crate::re!(r"<title>(.+?)\s+-\s+XVID")
        .captures(page)
        .map(|c| html_unescape(&c[1]).into_owned())
        .or_else(|| js_arg(page, "setVideoTitle").map(|t| html_unescape(&t).into_owned()))
        .or_else(|| crate::html::meta_content(page, &["og:title"]))
}

/// yt-dlp prefers the 16:9 thumbnail; AVIF is skipped because FrostWire's
/// clients cannot draw it, falling back to `og:image`.
fn thumbnail_of(page: &str) -> Option<String> {
    [js_arg(page, "setThumbUrl169"), js_arg(page, "setThumbUrl")]
        .into_iter()
        .flatten()
        .find(|t| !t.split('?').next().unwrap_or("").ends_with(".avif"))
        .or_else(|| crate::html::meta_content(page, &["og:image"]))
}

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
        finish(KEY, info)
    }
}
