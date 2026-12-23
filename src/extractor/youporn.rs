//! The adult video website videos and listings (`youporn.com`).
//!
//! Ported from yt-dlp's `youporn.py` (`YouPornIE` and the category, channel,
//! collection, tag and performer list extractors; see `docs/PORTED.tsv`). The
//! site-wide listings (`YouPornVideosIE`: `/browse/...`, `/recommended`, the
//! home page) are not ported.
//!
//! # URLs handled
//!
//! [`classify`] accepts `youporn.com` and `www.youporn.com` and returns a
//! [`Kind`]:
//!
//! - `/watch/ID[/slug]` and `/embed/ID[/slug]`: [`Kind::Video`];
//! - `/category/SLUG[/SORT]`, `/channel/SLUG[/SORT]`,
//!   `/collections/videos/ID[/SORT]`, `/porntags/SLUG[/SORT]`,
//!   `/pornstar/SLUG[/SORT]`: [`Kind::List`], with the sort segment limited to
//!   the values each listing accepts (for example `popular`, `views`,
//!   `rating`, `time`, `duration`).
//!
//! # How extraction works
//!
//! **Video.** The canonical page `https://www.youporn.com/watch/ID` is
//! fetched with the standard browser headers and an `age_verified=1` cookie.
//! A page without `watch-container` is unavailable and the text of
//! `#mainContent` becomes the error. The player data is
//! `playervars: {mediaDefinitions: [...]}`, whose `hls` and `mp4` entries
//! are endpoints that answer the real per-quality lists; both are requested
//! in parallel. The real HLS master playlists (those without a boolean
//! `defaultQuality`; all of them if none qualifies) are expanded into
//! renditions; MP4 entries become formats with height and bitrate taken from
//! the quality and from paths like `/720p_1500k_505835/`. The plain MP4 links
//! often answer 410 Gone while HLS works: they are listed and the core's
//! central probe (`probe::check_info`) drops the dead ones.
//! The JSON-LD `VideoObject` supplies the metadata, with page scraping as
//! fallback.
//!
//! **Listing.** Pages are walked through the `#next` link, collecting the
//! links whose class is `video-title` (yt-dlp's name) or `video-title-text`
//! (what current pages use: upstream's pattern matches nothing now, so
//! yt-dlp's `-p` paginates forever on an empty list). An empty page, a repeated
//! page, a `?page=N` URL (which asks for that page only) or
//! `Context::max_entries` ends the walk; duplicate ids are removed. The title
//! is built like yt-dlp's (`Category foo videos by rating (page=2)`).
//!
//! # What you get
//!
//! Video: `ext: mp4`, title, description (SEO boilerplate is dropped),
//! thumbnail, `duration`, `uploader`, `upload_date`, `view_count` (read from
//! `data-value`, or from the `feature-actionViews` block current pages use,
//! including `181K` style counts). Listing: a playlist of entries (id, title,
//! page URL).
//!
//! # Failures
//!
//! `YouPorn says: MESSAGE` or `Video unavailable`, a geo-restriction error (the
//! "not available in your area" wall), `Unable to extract player
//! vars`, `Unable to extract title`, `No video formats found`; the first
//! listing page failing is an HTTP error, a later one just ends the listing.
//! When the site changes check `playervars` and the link class first.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Request};
use crate::model::{Entry, Extracted, Info, Playlist};
use crate::scrape::{
    area_wall, clean_html, finish, format_from_url, hls_formats_with, json_array, new_info, search_json,
    text_date, url_or_none,
};
use crate::url::Url;
use crate::util::{html_unescape, parse_duration, str_to_int};
use serde_json::Value;
use std::collections::HashSet;

/// The adult video website extractor. See the [module documentation](self).
pub struct YouPorn;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: YouPorn = YouPorn;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "YouPorn";

/// What an adult video website URL asks for, as decided by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// One video; carries the numeric id.
    Video(String),
    /// A paginated listing (category, channel, collection, tag or performer).
    List {
        /// yt-dlp's `type` group: `category`, `channel`, `collection`, `tag`, `pornstar`.
        page_type: &'static str,
        /// The slug (or numeric collection id).
        id: String,
        /// The sort segment, when the URL has one.
        sort: Option<String>,
    },
}

/// Applies yt-dlp's seven `_VALID_URL`s (the site-wide listing is not
/// ported). `None` for other hosts, unknown paths and sort segments a listing
/// does not accept.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youporn::{classify, Kind};
/// use telluride::url::Url;
///
/// let video = Url::parse("https://www.youporn.com/watch/16290308/some-title/").unwrap();
/// assert_eq!(classify(&video), Some(Kind::Video("16290308".into())));
///
/// let list = Url::parse("https://www.youporn.com/category/teen/rating/").unwrap();
/// assert_eq!(
///     classify(&list),
///     Some(Kind::List { page_type: "category", id: "teen".into(), sort: Some("rating".into()) })
/// );
///
/// // `bogus` is not a sort order of category listings.
/// let bad = Url::parse("https://www.youporn.com/category/teen/bogus/").unwrap();
/// assert_eq!(classify(&bad), None);
/// ```
pub fn classify(url: &Url) -> Option<Kind> {
    if url.host != "youporn.com" && url.host != "www.youporn.com" {
        return None;
    }
    let mut segs: Vec<&str> = url.path.trim_start_matches('/').split('/').collect();
    if segs.last() == Some(&"") {
        segs.pop();
    }
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let sorted = |id: &str, page_type: &'static str, sort: Option<&&str>, allowed: &[&str]| {
        if id.is_empty() {
            return None;
        }
        match sort {
            None => Some(Kind::List {
                page_type,
                id: id.to_string(),
                sort: None,
            }),
            Some(s) if allowed.contains(s) => Some(Kind::List {
                page_type,
                id: id.to_string(),
                sort: Some((*s).to_string()),
            }),
            Some(_) => None,
        }
    };
    match segs.as_slice() {
        [first, id, rest @ ..] if matches!(*first, "watch" | "embed") && all_digits(id) => {
            (rest.len() <= 1 && rest.iter().all(|s| !s.is_empty()))
                .then(|| Kind::Video((*id).to_string()))
        }
        ["category", id, rest @ ..] if rest.len() <= 1 => sorted(
            id,
            "category",
            rest.first(),
            &["popular", "views", "rating", "time", "duration"],
        ),
        ["channel", id, rest @ ..] if rest.len() <= 1 => {
            sorted(id, "channel", rest.first(), &["rating", "views", "duration"])
        }
        ["collections", "videos", id, rest @ ..] if rest.len() <= 1 && all_digits(id) => sorted(
            id,
            "collection",
            rest.first(),
            &["rating", "views", "time", "duration"],
        ),
        ["porntags", id, rest @ ..] if rest.len() <= 1 => sorted(
            id,
            "tag",
            rest.first(),
            &["views", "rating", "time", "duration"],
        ),
        ["pornstar", id, rest @ ..] if rest.len() <= 1 => {
            sorted(id, "pornstar", rest.first(), &["rating", "views", "duration"])
        }
        _ => None,
    }
}

/// A GET with the standard browser headers and the age-gate cookie the site expects.
fn page_request(url: &str) -> Request {
    let mut req = Request::get(url).header("Cookie", "age_verified=1");
    for (k, v) in crate::http::std_headers() {
        req.headers.entry(k).or_insert(v);
    }
    req
}

/// First capture group (of either quote style) of the first pattern that matches.
fn first_capture(page: &str, patterns: &[&regex::Regex]) -> Option<String> {
    patterns.iter().find_map(|re| {
        re.captures(page)
            .and_then(|c| c.get(1).or_else(|| c.get(2)))
            .map(|m| m.as_str().to_string())
    })
}

/// The page + endpoints flow for one video id (see the module documentation).
fn extract_video(ctx: &Context<'_>, url: &Url, id: &str) -> Result<Extracted> {
    let page = get_ok(
        ctx.fetcher,
        &page_request(&format!("https://www.youporn.com/watch/{id}")),
    )?
    .text();

    let watchable = crate::re!(r#"<div\s[^>]*\bid\s*=\s*['"]?watch-container\b"#);
    if !watchable.is_match(&page) {
        let main = crate::re!(r#"(?s)<div[^>]+\bid=["']mainContent["'][^>]*>(.*?)</div>"#)
            .captures(&page)
            .map(|c| clean_html(&c[1]))
            .unwrap_or_default();
        let msg = main.split("  ").next().unwrap_or("").trim().to_string();
        return Err(Error::extractor(
            KEY,
            if msg.is_empty() {
                "Video unavailable".to_string()
            } else {
                format!("{KEY} says: {msg}")
            },
        ));
    }

    let player = search_json(&page, crate::re!(r"\bplayervars\s*:\s*"))
        .ok_or_else(|| {
            area_wall(&page, KEY, id)
                .unwrap_or_else(|| Error::extractor(KEY, "Unable to extract player vars"))
        })?;
    let definitions: Vec<Value> = player
        .get("mediaDefinitions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let stream_list = |stream_type: &str| -> Vec<Value> {
        let info_url = definitions
            .iter()
            .filter(|d| d.get("format").and_then(Value::as_str) == Some(stream_type))
            .find_map(|d| d.get("videoUrl").and_then(Value::as_str).and_then(url_or_none));
        let Some(info_url) = info_url else {
            return Vec::new();
        };
        json_array(ctx.fetcher, &page_request(&info_url))
            .into_iter()
            .filter(|v| {
                v.get("format").and_then(Value::as_str) == Some(stream_type)
                    && v.get("videoUrl").and_then(Value::as_str).and_then(url_or_none).is_some()
            })
            .collect()
    };

    let mut formats = Vec::new();
    // the real master playlists first, avoiding the duplicate single-resolution ones
    // both lists are asked for at once, and every master playlist is fetched at the same time
    let mut lists = crate::util::par_map(&["hls", "mp4"], |kind| stream_list(kind));
    let mp4 = lists.pop().unwrap_or_default();
    let hls = lists.pop().unwrap_or_default();
    let masters: Vec<&Value> = hls
        .iter()
        .filter(|v| !v.get("defaultQuality").is_some_and(Value::is_boolean))
        .collect();
    let masters = if masters.is_empty() {
        hls.iter().collect()
    } else {
        masters
    };
    let master_urls: Vec<String> = masters
        .iter()
        .filter_map(|m| m.get("videoUrl").and_then(Value::as_str).and_then(url_or_none))
        .collect();
    for expanded in crate::util::par_map(&master_urls, |u| {
        hls_formats_with(ctx.fetcher, u, Some("hls"), false)
    }) {
        formats.extend(expanded);
    }
    // The plain MP4 links are often dead (410 Gone) while the HLS renditions work; the core
    // probes them, so they are listed as they come.
    for def in mp4 {
        let Some(u) = def.get("videoUrl").and_then(Value::as_str).and_then(url_or_none) else {
            continue;
        };
        let mut height = def.get("quality").and_then(|q| match q {
            Value::String(s) => s.trim().parse::<u32>().ok(),
            Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
            _ => None,
        });
        // paths look like /201012/17/505835/720p_1500k_505835/Name.mp4
        let mut bitrate = None;
        if let Some(c) = crate::re!(r"(\d{3,4})[pP]_(\d+)[kK]_\d+").captures(&u) {
            height = height.or_else(|| c[1].parse().ok());
            bitrate = c[2].parse::<u32>().ok();
        }
        let format_id = match (height, bitrate) {
            (Some(h), Some(b)) => format!("{h}p-{b}k"),
            _ => formats.len().to_string(),
        };
        let mut f = format_from_url(&format_id, &u);
        f.height = height;
        f.tbr = bitrate.map(f64::from);
        f.filesize = def.get("videoSize").and_then(|s| match s {
            Value::String(s) => s.trim().parse().ok(),
            Value::Number(n) => n.as_u64(),
            _ => None,
        });
        formats.push(f);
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
        .or_else(|| {
            crate::re!(r#"(?s)<div[^>]+class=["']watchVideoTitle[^>]+>(.+?)</div>"#)
                .captures(&page)
                .map(|c| clean_html(&c[1]))
                .filter(|t| !t.is_empty())
        })
        .or_else(|| html::meta_content(&page, &["og:title", "title"]))
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;

    let description = ld_str("description")
        .or_else(|| {
            crate::re!(r#"(?s)<div[^>]+\bid=["']description["'][^>]*>(.+?)</div>"#)
                .captures(&page)
                .map(|c| clean_html(&c[1]))
                .filter(|d| !d.is_empty())
        })
        .or_else(|| html::meta_content(&page, &["og:description"]))
        // SEO spam, not a description
        .filter(|d| !d.starts_with(&format!("Watch {title} online")));

    let thumbnail = ld_str("thumbnailUrl").or_else(|| {
        first_capture(
            &page,
            &[crate::re!(r#"(?:imageurl\s*=|poster\s*:)\s*(?:"([^"]+)"|'([^']+)')"#)],
        )
    });
    let duration = ld_str("duration")
        .and_then(|d| parse_duration(&d))
        .or_else(|| {
            player.get("duration").and_then(|d| match d {
                Value::Number(n) => n.as_u64(),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            })
        })
        .or_else(|| {
            html::meta_content(&page, &["video:duration"]).and_then(|d| d.trim().parse().ok())
        });
    let uploader = crate::re!(r#"(?s)<div[^>]+class=["']submitByLink["'][^>]*>(.+?)</div>"#)
        .captures(&page)
        .map(|c| clean_html(&c[1]))
        .filter(|u| !u.is_empty());
    let upload_date = ld_str("uploadDate")
        .and_then(|d| crate::util::unified_date(&d))
        .or_else(|| {
            let simple = [
                crate::re!(r"UPLOADED:\s*<span>([^<]+)"),
                crate::re!(r"Date\s+[Aa]dded:\s*<span>([^<]+)"),
            ];
            let blocks = [
                crate::re!(r#"(?s)<div[^>]+class=["']videoInfo(?:Date|Time)\b[^>]*>(.+?)</div>"#),
                crate::re!(r#"(?s)<label\b[^>]*>Uploaded[^<]*</label>\s*<span\b[^>]*>(.+?)</span>"#),
            ];
            simple
                .iter()
                .chain(blocks.iter())
                .find_map(|re| re.captures(&page))
                .and_then(|c| text_date(&clean_html(&c[1])))
        });
    // yt-dlp reads `data-value` of the Views box; current pages show the count in
    // a `feature-actionViews` block instead (`181K`)
    let view_count = crate::re!(r#"(<div [^>]*\bdata-value\s*=[^>]+>)\s*<label>Views:</label>"#)
        .captures(&page)
        .and_then(|c| html::attr(&c[1], "data-value"))
        .or_else(|| {
            crate::re!(
                r#"(?s)feature-actionViews[^>]*>.*?<span[^>]*\binfoValue\b[^>]*>\s*([\d.,]+[KkMm]?)\s*</span>"#
            )
            .captures(&page)
            .map(|c| c[1].to_string())
        })
        .and_then(|v| str_to_int(&v));

    let mut info: Info = new_info("YouPorn", KEY, id, &title, &url.to_string());
    info.description = description;
    info.thumbnail = thumbnail;
    info.duration = duration;
    info.uploader = uploader;
    info.upload_date = upload_date;
    info.view_count = view_count;
    info.formats = formats;
    info.ext = "mp4".into();
    finish(KEY, info)
}

/// The inner HTML of the first element with `id="<id>"`, tags balanced.
fn element_by_id(page: &str, id: &str) -> Option<String> {
    let open = regex::Regex::new(&format!(
        r#"<(\w+)\b[^>]*\bid\s*=\s*["']?{}["']?[^>]*>"#,
        regex::escape(id)
    ))
    .ok()?;
    let m = open.captures(page)?;
    let tag = m.get(1)?.as_str().to_string();
    let start = m.get(0)?.end();
    let any = regex::Regex::new(&format!(r"(?i)<(/?){}\b", regex::escape(&tag))).ok()?;
    let mut depth = 1usize;
    for c in any.captures_iter(&page[start..]) {
        if c[1].is_empty() {
            depth += 1;
        } else {
            depth -= 1;
            if depth == 0 {
                return Some(page[start..start + c.get(0)?.start()].to_string());
            }
        }
    }
    Some(page[start..].to_string())
}

/// Every `video-title` / `video-title-text` link of a listing page, as flat entries.
fn page_entries(page: &str, base: &Url) -> Vec<Entry> {
    let anchor = crate::re!(r"(?s)<a\b([^>]*)>(.*?)</a>");
    anchor
        .captures_iter(page)
        .filter_map(|c| {
            let tag = format!("<a{}>", &c[1]);
            let class = html::attr(&tag, "class")?;
            // `video-title` is yt-dlp's; current pages say `video-title-text`
            if !class
                .split_whitespace()
                .any(|t| t == "video-title" || t == "video-title-text")
            {
                return None;
            }
            let link = base.join(&html::attr(&tag, "href")?).ok()?.to_string();
            let id = crate::re!(r"/watch/(\d+)").captures(&link)?[1].to_string();
            Some(Entry {
                id,
                title: clean_html(&c[2]),
                webpage_url: link.clone(),
                url: link,
                ..Entry::default()
            })
        })
        .collect()
}

/// Walks a listing through its `#next` links; see the module documentation for the stop conditions.
fn extract_list(
    ctx: &Context<'_>,
    url: &Url,
    page_type: &str,
    id: &str,
    sort: Option<&str>,
) -> Result<Extracted> {
    let slug_title = |s: &str| s.replace(['_', '-'], " ");
    let mut title = slug_title(id);
    title = format!("{} {title}", capitalize(page_type));
    let mut base_id = vec![id.to_lowercase()];
    match sort {
        None => title.push_str(" videos"),
        Some(s) => {
            title = format!("{title} videos by {}", slug_title(s));
            base_id.push(s.to_string());
        }
    }
    let mut query: Vec<(String, String)> = Vec::new();
    for (k, v) in url.query_pairs() {
        // like parse_qs()[-1]: the last value of a repeated key wins
        match query.iter_mut().find(|(ek, _)| *ek == k) {
            Some(slot) => slot.1 = v,
            None => query.push((k, v)),
        }
    }
    query.retain(|(_, v)| !v.is_empty());
    query.sort();
    let page_num: Option<u64> = query
        .iter()
        .find(|(k, _)| k == "page")
        .and_then(|(_, v)| v.parse().ok());
    if !query.is_empty() {
        let filters: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
        title = format!("{title} ({})", filters.join(","));
        base_id.extend(filters);
    }

    let mut entries: Vec<Entry> = Vec::new();
    let mut current = url.clone();
    let mut seen_pages = HashSet::new();
    let mut first = true;
    loop {
        if !seen_pages.insert(current.to_string()) {
            break;
        }
        let resp = match get_ok(ctx.fetcher, &page_request(&current.to_string())) {
            Ok(r) => r,
            Err(e) if first => return Err(e),
            Err(_) => break,
        };
        first = false;
        let text = resp.text();
        let found = page_entries(&text, &current);
        let empty = found.is_empty();
        entries.extend(found);
        // an empty page ends the list (yt-dlp would follow `next` links forever)
        if empty || page_num.is_some() || entries.len() >= ctx.max_entries {
            break;
        }
        let next = element_by_id(&text, "next")
            .and_then(|inner| {
                crate::re!(r#"<a [^>]*?\bhref\s*=\s*(?:"([^"]+)"|'([^']+)')"#)
                    .captures(&inner)
                    .and_then(|c| c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().to_string()))
            })
            .and_then(|href| current.join(&html_unescape(&href)).ok());
        match next {
            Some(n) if n.to_string() != current.to_string() => current = n,
            _ => break,
        }
    }
    let mut seen = HashSet::new();
    entries.retain(|e| seen.insert(e.id.clone()));
    entries.truncate(ctx.max_entries);
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title,
        extractor: KEY.into(),
        entries,
    }))
}

/// Uppercases the first character (for listing titles).
fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

impl Extractor for YouPorn {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Kind::Video(id) => extract_video(ctx, url, &id),
            Kind::List {
                page_type,
                id,
                sort,
            } => extract_list(ctx, url, page_type, &id, sort.as_deref()),
        }
    }
}
