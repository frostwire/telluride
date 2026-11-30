//! RedTube (`redtube.com`, `.com.br`, regional subdomains and
//! `embed.redtube.com/?id=`), ported from yt-dlp's `redtube.py`.
//!
//! The page lists its media in `mediaDefinition: [...]`; the HLS and the
//! quality-less MP4 entries are endpoints that answer another list. Older
//! pages use a `sources: {height: url}` object, and the last resort is a
//! `<source type="video/mp4">` tag.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Request};
use crate::model::{Extracted, Info};
use crate::scrape::{
    clean_html, determine_ext, finish, format_from_url, hls_formats_with, json_array, new_info,
    search_json, text_date, url_or_none,
};
use crate::url::Url;
use crate::util::{html_unescape, parse_duration, str_to_int};
use serde_json::Value;

/// All RedTube URLs.
pub struct RedTube;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: RedTube = RedTube;

const KEY: &str = "RedTube";
const SITE: &str = "https://www.redtube.com";

/// The numeric video id of a watch or embed URL.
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
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;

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
