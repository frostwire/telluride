//! The adult video website videos: `redtube.com`, `redtube.com.br`, one-label regional
//! subdomains (`es.redtube.com`) and `embed.redtube.com/?id=ID`.
//!
//! Ported from yt-dlp's `redtube.py` (`RedTubeIE`; see `docs/PORTED.tsv`).
//!
//! # URLs handled
//!
//! [`video_id`] returns the numeric id of `https://www.redtube.com/ID`,
//! `https://es.redtube.com/ID` (any `\w+.` label), `https://redtube.com.br/ID`
//! and `https://embed.redtube.com/?id=ID`.
//!
//! # How extraction works
//!
//! Whatever URL came in, the canonical page `https://www.redtube.com/ID` is
//! fetched. Pages that are removed or private are detected by their markers
//! and refused. Then, in order:
//!
//! 1. an old `sources: {height: url}` object, one format per entry;
//! 2. `mediaDefinition: [...]` entries. The HLS entries and the MP4 entry
//!    without a quality are endpoints that answer a second JSON list (fetched
//!    here); HLS items are expanded into renditions (in parallel), plain items
//!    become MP4 formats with the quality as id and height;
//! 3. only if nothing was found, the page's `<source type="video/mp4">`.
//!
//! The JSON-LD `VideoObject` wins over scraped fields for title,
//! description, thumbnail, date and duration, as in yt-dlp.
//!
//! The MP4 links often answer 4xx to non-browser clients; they are listed and
//! the core's central probe (`probe::check_info`) drops the dead ones.
//!
//! # What you get
//!
//! `ext: mp4`, title, description, thumbnail, `upload_date`, `duration`,
//! `view_count`, and the formats above. `age_limit` is not modelled.
//!
//! # Failures
//!
//! `Video ID has been removed`, `Video ID is private`, `Unable to extract
//! title`, `Unable to extract video URL` (nothing at all found), and yt-dlp's
//! `No video formats found`. When the site changes, check the
//! `mediaDefinition` list and its endpoints first.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Request};
use crate::model::{Extracted, Info};
use crate::scrape::{
    area_wall, clean_html, determine_ext, finish, format_from_url, hls_formats_with, json_array, new_info,
    search_json, text_date, url_or_none,
};
use crate::url::Url;
use crate::util::{html_unescape, parse_duration, str_to_int};
use serde_json::Value;

/// The adult video website extractor. See the [module documentation](self).
pub struct RedTube;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: RedTube = RedTube;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "RedTube";
/// Canonical origin every video is fetched from, whatever host the URL had.
const SITE: &str = "https://www.redtube.com";

/// The numeric video id of a watch or embed URL, or `None` for other URLs
/// (other hosts, listing pages, a non-numeric first path segment).
///
/// # Examples
///
/// ```
/// use telluride::extractor::redtube::video_id;
/// use telluride::url::Url;
///
/// let watch = Url::parse("https://www.redtube.com/66418").unwrap();
/// assert_eq!(video_id(&watch).as_deref(), Some("66418"));
///
/// let regional = Url::parse("https://es.redtube.com/66418").unwrap();
/// assert_eq!(video_id(&regional).as_deref(), Some("66418"));
///
/// let embed = Url::parse("https://embed.redtube.com/?id=1234").unwrap();
/// assert_eq!(video_id(&embed).as_deref(), Some("1234"));
///
/// assert_eq!(video_id(&Url::parse("https://www.redtube.com/hot").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<String> {
    let digits = |s: &str| {
        let d: String = s.chars().take_while(char::is_ascii_digit).collect();
        (!d.is_empty()).then_some(d)
    };
    if url.host == "embed.redtube.com" {
        return url.query_param("id").and_then(|v| digits(&v));
    }
    // `redtube.com`, or one `\w+.` label in front of it; `.com.br` too
    let stem = url
        .host
        .strip_suffix(".com.br")
        .or_else(|| url.host.strip_suffix(".com"))?;
    let known = stem == "redtube"
        || stem.strip_suffix(".redtube").is_some_and(|label| {
            !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    if !known {
        return None;
    }
    digits(url.path.trim_start_matches('/'))
}

/// View count from any of the three layouts the site has used (`.` is a thousands separator in some).
fn view_count(page: &str) -> Option<u64> {
    let patterns = [
        crate::re!(r"<div[^>]*>Views</div>\s*<div[^>]*>\s*([\d,.]+)"),
        crate::re!(r"<span[^>]*>VIEWS</span>\s*</td>\s*<td>\s*([\d,.]+)"),
        crate::re!(r#"<span[^>]+\bclass=["']video_view_count[^>]*>\s*([\d,.]+)"#),
    ];
    patterns
        .iter()
        .find_map(|re| re.captures(page))
        .and_then(|c| str_to_int(&c[1].replace('.', "")))
}

/// Title from the heading, the inline script or `og:title`, in that order.
fn page_title(page: &str) -> Option<String> {
    let heading = crate::re!(
        r#"(?s)<h[1-6][^>]+class="(?:video_title_text|videoTitle|video_title)[^"]*">([^<]+)</h[1-6]>"#
    );
    let script = crate::re!(r#"(?:videoTitle|title)\s*:\s*(?:"([^"]+)"|'([^']+)')"#);
    if let Some(c) = heading.captures(page) {
        return Some(clean_html(&c[1]));
    }
    if let Some(c) = script.captures(page) {
        let m = c.get(1).or_else(|| c.get(2))?;
        return Some(html_unescape(m.as_str()).into_owned());
    }
    html::meta_content(page, &["og:title"])
}

impl Extractor for RedTube {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let page = get_ok(ctx.fetcher, &Request::get(format!("{SITE}/{id}")))?.text();

        for (markers, message) in [
            (
                &["video-deleted-info", ">This video has been removed"][..],
                "has been removed",
            ),
            (
                &[
                    "private_video_text",
                    ">This video is private",
                    ">Send a friend request to its owner to be able to view it",
                ][..],
                "is private",
            ),
        ] {
            if markers.iter().any(|m| page.contains(m)) {
                return Err(Error::extractor(KEY, format!("Video {id} {message}")));
            }
        }

        let ld = html::json_ld(&page)
            .into_iter()
            .find(|v| v.get("@type").and_then(Value::as_str) == Some("VideoObject"));
        let ld_str = |key: &str| {
            ld.as_ref()
                .and_then(|v| v.get(key))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let title = ld_str("name")
            .or_else(|| page_title(&page))
            .ok_or_else(|| {
                area_wall(&page, KEY, &id)
                    .unwrap_or_else(|| Error::extractor(KEY, "Unable to extract title"))
            })?;

        let mut formats = Vec::new();
        if let Some(Value::Object(sources)) =
            search_json(&page, crate::re!(r"sources\s*:\s*"))
        {
            for (format_id, value) in &sources {
                let Some(u) = value.as_str().filter(|u| !u.is_empty()) else {
                    continue;
                };
                let mut f = format_from_url(format_id, u);
                f.height = format_id.parse().ok();
                formats.push(f);
            }
        }
        let site = Url::parse(SITE)?;
        let definitions = search_json(&page, crate::re!(r#"mediaDefinition["']?\s*:\s*"#));
        for media in definitions.as_ref().and_then(Value::as_array).into_iter().flatten() {
            let Some(media_url) = media
                .get("videoUrl")
                .and_then(Value::as_str)
                .filter(|u| !u.is_empty())
                .and_then(|u| site.join(u).ok().map(|x| x.to_string()))
            else {
                continue;
            };
            let kind = media.get("format").and_then(Value::as_str).unwrap_or("");
            let no_quality = media.get("quality").is_none_or(|q| {
                q.is_null() || q.as_str() == Some("") || q.as_array().is_some_and(Vec::is_empty)
            });
            let list = if kind == "hls" || (kind == "mp4" && no_quality) {
                json_array(ctx.fetcher, &Request::get(media_url))
            } else {
                vec![media.clone()]
            };
            // every playlist is fetched at the same time, not one after another
            let hls_urls: Vec<(usize, String, String)> = list
                .iter()
                .enumerate()
                .filter_map(|(i, item)| {
                    let u = item
                        .get("videoUrl")
                        .and_then(Value::as_str)
                        .and_then(url_or_none)?;
                    let kind = item.get("format").and_then(Value::as_str);
                    (kind == Some("hls") || determine_ext(&u).as_deref() == Some("m3u8"))
                        .then(|| (i, u, kind.unwrap_or("hls").to_string()))
                })
                .collect();
            let mut expanded: std::collections::BTreeMap<usize, Vec<_>> = hls_urls
                .iter()
                .map(|(i, _, _)| *i)
                .zip(crate::util::par_map(&hls_urls, |(_, u, kind)| {
                    hls_formats_with(ctx.fetcher, u, Some(kind), false)
                }))
                .collect();
            for (i, item) in list.iter().enumerate() {
                let Some(u) = item
                    .get("videoUrl")
                    .and_then(Value::as_str)
                    .and_then(url_or_none)
                else {
                    continue;
                };
                if let Some(found) = expanded.remove(&i) {
                    formats.extend(found);
                    continue;
                }
                let quality = item.get("quality").and_then(|q| match q {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                });
                let mut f = format_from_url(quality.as_deref().unwrap_or("mp4"), &u);
                f.ext = "mp4".into();
                f.height = quality.as_deref().and_then(|q| q.parse().ok());
                formats.push(f);
            }
        }
        if formats.is_empty() {
            let source = crate::re!(r#"<source src="(.+?)" type="video/mp4">"#)
                .captures(&page)
                .map(|c| html_unescape(&c[1]).into_owned())
                .ok_or_else(|| Error::extractor(KEY, "Unable to extract video URL"))?;
            let mut f = format_from_url("mp4", &source);
            f.ext = "mp4".into();
            formats.push(f);
        }

        let mut info: Info = new_info("RedTube", KEY, &id, &title, &url.to_string());
        info.description = ld_str("description");
        info.thumbnail = ld_str("thumbnailUrl")
            .or_else(|| html::meta_content(&page, &["og:image"]));
        info.upload_date = ld_str("uploadDate")
            .and_then(|d| crate::util::unified_date(&d))
            .or_else(|| {
                crate::re!(r"<span[^>]+>(?:ADDED|Published on) ([^<]+)<")
                    .captures(&page)
                    .and_then(|c| text_date(&c[1]))
            });
        info.duration = ld_str("duration")
            .and_then(|d| parse_duration(&d))
            .or_else(|| {
                html::meta_content(&page, &["video:duration"])
                    .and_then(|d| d.trim().parse().ok())
            })
            .or_else(|| {
                crate::re!(r"videoDuration\s*:\s*(\d+)")
                    .captures(&page)
                    .and_then(|c| c[1].parse().ok())
            });
        info.view_count = view_count(&page);
        info.formats = formats;
        info.ext = "mp4".into();
        finish(KEY, info)
    }
}
