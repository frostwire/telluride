//! Video website videos: `vidlii.com/watch?v=ID` and `vidlii.com/embed?v=ID`.
//!
//! Ported from yt-dlp's `vidlii.py` (`VidLiiIE`; see `docs/PORTED.tsv`).
//!
//! # URLs handled
//!
//! [`video_id`] accepts `http`/`https` URLs on `vidlii.com` (also `www.`) with
//! path `/watch` or `/embed` and a `v=` parameter holding an 11 character id
//! of letters, digits, `_` and `-`. The page is always fetched as
//! `https://www.vidlii.com/watch?v=ID`.
//!
//! # How extraction works
//!
//! The watch page's player bootstrap names the video files as
//! `src: "..."` (or single-quoted) entries ([`page_sources`]); relative ones
//! are resolved against the page. The pattern also catches `hdsrc`, exactly as
//! yt-dlp's regex does. The height comes from the file name (`NNN.mp4`,
//! default 360). Each source is probed with a HEAD request and only reachable
//! ones are offered; this mirrors yt-dlp's own `_check_formats` here, and
//! it is the one place this extractor makes extra requests.
//!
//! # What you get
//!
//! `NNNp` MP4 formats, title (`<h1>`, falling back to `<title>`), description,
//! thumbnail, `uploader`, `upload_date`, `duration` and `view_count`, each
//! from the first of several page patterns that matches.
//!
//! # Failures
//!
//! `Unable to extract title` (page layout changed or video removed) and
//! yt-dlp's `No video formats found` when no source answers the probe.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Fetcher, Method, Request};
use crate::model::Extracted;
use crate::scrape::{finish, format_from_url, new_info, text_date, url_or_none};
use crate::url::Url;
use crate::util::{clean_text, html_unescape, str_to_int};

/// The video website extractor. See the [module documentation](self).
pub struct VidLii;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: VidLii = VidLii;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "VidLii";

/// The 11-character video id, per yt-dlp's `_VALID_URL`; `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::vidlii::video_id;
/// use telluride::url::Url;
///
/// let watch = Url::parse("https://www.vidlii.com/watch?v=tJluaH4BJ3v").unwrap();
/// assert_eq!(video_id(&watch).as_deref(), Some("tJluaH4BJ3v"));
///
/// let embed = Url::parse("https://vidlii.com/embed?v=tJluaH4BJ3v").unwrap();
/// assert_eq!(video_id(&embed).as_deref(), Some("tJluaH4BJ3v"));
///
/// assert_eq!(video_id(&Url::parse("https://www.vidlii.com/user/x").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:www\.)?vidlii\.com/(?:watch|embed)\?.*?\bv=([0-9A-Za-z_-]{11})")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// HEAD `url`: true when the answer is below 400.
fn reachable(fetcher: &dyn Fetcher, url: &str) -> bool {
    let mut req = Request::get(url);
    req.method = Method::Head;
    fetcher.fetch(&req).is_ok_and(|r| r.status < 400)
}

/// Every `src: "..."` / `src: '...'` of the page, in page order (the pattern
/// also matches inside `hdsrc`, exactly as yt-dlp's does; unreachable ones are
/// dropped later by the caller).
///
/// # Examples
///
/// ```
/// use telluride::extractor::vidlii::page_sources;
///
/// let page = r#"src: "https://cdn.example/a/360.mp4", hdsrc: '/hd/720.mp4'"#;
/// assert_eq!(page_sources(page), ["https://cdn.example/a/360.mp4", "/hd/720.mp4"]);
/// ```
pub fn page_sources(page: &str) -> Vec<String> {
    let double = crate::re!(r#"src\s*:\s*"((?:https?://)?[^"]+)""#);
    let single = crate::re!(r"src\s*:\s*'((?:https?://)?[^']+)'");
    let mut found: Vec<(usize, String)> = double
        .captures_iter(page)
        .chain(single.captures_iter(page))
        .filter_map(|c| Some((c.get(0)?.start(), c[1].to_string())))
        .collect();
    found.sort();
    found.into_iter().map(|(_, s)| s).collect()
}

/// First non-empty trimmed capture of the first pattern that matches.
fn first<'a>(patterns: &[&regex::Regex], page: &'a str) -> Option<&'a str> {
    crate::util::search_regex(patterns, page).map(str::trim).filter(|s| !s.is_empty())
}

impl Extractor for VidLii {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let watch = format!("https://www.vidlii.com/watch?v={id}");
        let page = get_ok(ctx.fetcher, &Request::get(&watch))?.text();
        let base = Url::parse(&watch)?;
        let mut formats = Vec::new();
        for source in page_sources(&page) {
            let Ok(abs) = base.join(&source) else { continue };
            let abs = abs.to_string();
            let height: u32 = crate::re!(r"(\d+).mp4")
                .captures(&abs)
                .and_then(|c| c[1].parse().ok())
                .unwrap_or(360);
            if url_or_none(&abs).is_some() && reachable(ctx.fetcher, &abs) {
                let mut f = format_from_url(&format!("{height}p"), &abs);
                f.ext = "mp4".into();
                f.height = Some(height);
                formats.push(f);
            }
        }
        let title = first(&[crate::re!(r"<h1>([^<]+)</h1>"), crate::re!(r"<title>([^<]+) - VidLii<")], &page)
            .map(|t| clean_text(&html_unescape(t)))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut info = new_info("VidLii", KEY, &id, &title, &watch);
        info.formats = formats;
        info.description = html::meta_content(&page, &["description", "twitter:description"]).or_else(|| {
            crate::re!(r#"(?s)<div id="des_text"[^>]*>(.*?)</div>"#)
                .captures(&page)
                .map(|c| crate::scrape::clean_html(&c[1]))
                .filter(|d| !d.is_empty())
        });
        info.thumbnail = html::meta_content(&page, &["twitter:image"]).or_else(|| {
            let img = crate::re!(r#"img\s*:\s*"([^"]+)""#).captures(&page)?;
            base.join(&img[1]).ok().map(|u| u.to_string())
        });
        info.uploader = crate::re!(r#"(?s)<div[^>]+class=["']wt_person[^>]+>\s*<a[^>]+\bhref=["']/user/[^>]+>([^<]+)"#)
            .captures(&page)
            .map(|c| clean_text(&c[1]));
        info.upload_date = html::meta_content(&page, &["datePublished"])
            .or_else(|| crate::re!(r"<date>([^<]+)").captures(&page).map(|c| c[1].to_string()))
            .and_then(|d| text_date(&d));
        info.duration = html::meta_content(&page, &["video:duration"])
            .and_then(|d| d.trim().parse().ok())
            .or_else(|| crate::re!(r"duration\s*:\s*(\d+)").captures(&page).and_then(|c| c[1].parse().ok()));
        info.view_count = crate::re!(r"<strong>([,0-9]+)</strong> views")
            .captures(&page)
            .and_then(|c| str_to_int(&c[1]));
        finish(KEY, info)
    }
}
