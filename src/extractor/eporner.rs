//! The adult video website videos (`eporner.com`).
//!
//! Ported from yt-dlp's `eporner.py` (`EpornerIE`; see `docs/PORTED.tsv`).
//!
//! # URLs handled
//!
//! [`video_id`] accepts `http`/`https` URLs on `eporner.com` or
//! `www.eporner.com` whose path is one of:
//!
//! - `/video-ID/slug/` (the current form),
//! - `/hd-porn/ID/slug/` (the older form; a purely numeric id redirects to
//!   the page of the real id, which the extractor follows),
//! - `/embed/ID`.
//!
//! The id is the leading run of letters, digits and `_`.
//!
//! # How extraction works
//!
//! 1. Fetch the page with yt-dlp's standard browser headers. It must contain a
//!    32 hex digit player hash (`hash: "..."`); the title comes from the
//!    `VideoObject` JSON-LD, falling back to `og:title` and `<title>`.
//! 2. The site's player script turns that hash into the value its API
//!    expects: each group of 8 hex digits is rewritten as a base 36 number
//!    and the groups are concatenated ([`calc_hash`], reverse engineered by
//!    yt-dlp). `GET https://www.eporner.com/xhr/video/ID?hash=...` (straight
//!    to https: http answers a redirect) returns `sources`, grouped by kind.
//! 3. `sources.mp4.*` entries become progressive formats (height and fps read
//!    from ids such as `720p60fps`); when the page has `download-av1` links
//!    each also gets an `av1-...` sibling pointing at the `-av1.mp4` file;
//!    `sources.hls.*` entries are expanded into renditions.
//!
//! The AV1 siblings are guesses and some plain links answer 4xx to
//! non-browsers; this extractor lists them all and the core's central probe
//! (`probe::check_info`, see `AGENTS.md`) drops the dead ones.
//!
//! # What you get
//!
//! Formats as above, `ext: mp4`, description, `upload_date`, thumbnail,
//! `duration` and `view_count` from the JSON-LD and meta tags. `age_limit`
//! is not modelled.
//!
//! # Failures
//!
//! `Unable to extract hash` or `Unable to extract title` (page layout
//! changed), `Eporner said: MESSAGE` when the API reports `available: false`
//! or the page itself says the video was deleted (removed or private video), `Unable to extract sources`, and yt-dlp's
//! `No video formats found` when every source is dropped. If the site changes
//! its hash algorithm, [`calc_hash`] is where to look (yt-dlp tracks it).

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Request};
use crate::model::{Extracted, Format};
use crate::scrape::{
    finish, format_from_url, hls_formats_with, new_info, parse_json, url_or_none,
};
use crate::url::Url;
use crate::util::{parse_duration, str_to_int, unified_date};
use serde_json::Value;

/// The adult video website extractor. See the [module documentation](self).
pub struct Eporner;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Eporner = Eporner;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Eporner";

/// The video id, per yt-dlp's `_VALID_URL`
/// `(?:(?:hd-porn|embed)/|video-)(?P<id>\w+)` on `eporner.com` /
/// `www.eporner.com`; `None` for other hosts, schemes and paths.
///
/// # Examples
///
/// ```
/// use telluride::extractor::eporner::video_id;
/// use telluride::url::Url;
///
/// let page = Url::parse("https://www.eporner.com/video-9sUAH3Ps3nU/some-title/").unwrap();
/// assert_eq!(video_id(&page).as_deref(), Some("9sUAH3Ps3nU"));
///
/// let embed = Url::parse("https://www.eporner.com/embed/9sUAH3Ps3nU").unwrap();
/// assert_eq!(video_id(&embed).as_deref(), Some("9sUAH3Ps3nU"));
///
/// assert_eq!(video_id(&Url::parse("https://www.eporner.com/cat/teen/").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<String> {
    if !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    if url.host != "eporner.com" && url.host != "www.eporner.com" {
        return None;
    }
    let word = |s: &str| -> Option<String> {
        let id: String = s
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        (!id.is_empty()).then_some(id)
    };
    let path = url.path.trim_start_matches('/');
    if let Some(rest) = path.strip_prefix("video-") {
        return word(rest);
    }
    let rest = path
        .strip_prefix("hd-porn/")
        .or_else(|| path.strip_prefix("embed/"))?;
    word(rest)
}

/// The site player's hash calculation (reverse engineered from its `vjs.js` by yt-dlp): every
/// 8 hex digits of the page hash as a base 36 number, concatenated. Empty for a hash that is
/// not 32 hex digits, so a malformed page yields a request the API rejects rather than a panic.
///
/// # Examples
///
/// ```
/// use telluride::extractor::eporner::calc_hash;
///
/// // 0x0000000a = "a", 0x24 = "10", 0 = "0", 0xffffffff = "1z141z3" in base 36.
/// assert_eq!(calc_hash("0000000a0000002400000000ffffffff"), "a1001z141z3");
/// assert_eq!(calc_hash("too short"), "");
/// ```
pub fn calc_hash(hash: &str) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let bytes = hash.as_bytes();
    if bytes.len() != 32 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return String::new();
    }
    let mut out = String::new();
    for chunk in hash.as_bytes().chunks(8) {
        let Some(mut n) = std::str::from_utf8(chunk)
            .ok()
            .and_then(|c| u64::from_str_radix(c, 16).ok())
        else {
            return String::new();
        };
        if n == 0 {
            out.push('0');
            continue;
        }
        let mut digits = Vec::new();
        while n > 0 {
            digits.push(DIGITS[(n % 36) as usize]);
            n /= 36;
        }
        out.extend(digits.iter().rev().map(|d| *d as char));
    }
    out
}

/// A GET carrying the standard browser headers (the site answers differently to a bare client).
fn page_request(url: &str) -> Request {
    let mut req = Request::get(url);
    for (k, v) in crate::http::std_headers() {
        req.headers.entry(k).or_insert(v);
    }
    req
}

/// The page's `VideoObject` JSON-LD block, which carries the best metadata.
fn ld_video_object(page: &str) -> Option<Value> {
    html::json_ld(page)
        .into_iter()
        .find(|v| v.get("@type").and_then(Value::as_str) == Some("VideoObject"))
}

/// The whole page + xhr flow for one video id (see the module documentation).
fn extract_video(ctx: &Context<'_>, url: &Url, page_id: &str) -> Result<Extracted> {
    let resp = get_ok(ctx.fetcher, &page_request(&url.to_string()))?;
    // an old numeric `hd-porn` URL redirects to the page of the real id
    let id = Url::parse(&resp.final_url)
        .ok()
        .and_then(|u| video_id(&u))
        .unwrap_or_else(|| page_id.to_string());
    let page = resp.text();

    // A removed video still answers 200: its page has the notice instead of the player.
    if page.contains("id=\"deletedfile\"") {
        return Err(Error::extractor(KEY, format!("{KEY} said: Video has been deleted")));
    }

    let hash = crate::re!(r#"hash\s*[:=]\s*["']([\da-f]{32})"#)
        .captures(&page)
        .map(|c| c[1].to_string())
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract hash"))?;

    let ld = ld_video_object(&page);
    let ld_str = |key: &str| {
        ld.as_ref()
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let title = ld_str("name")
        .or_else(|| html::meta_content(&page, &["og:title"]))
        .or_else(|| {
            crate::re!(r"(?is)<title>(.+?) - EPORNER")
                .captures(&page)
                .map(|c| c[1].to_string())
        })
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;

    let xhr = format!(
        "https://www.eporner.com/xhr/video/{id}?hash={}&device=generic&domain=www.eporner.com&fallback=false",
        calc_hash(&hash)
    );
    let video = parse_json(&get_ok(ctx.fetcher, &page_request(&xhr))?.text())?;
    if video.get("available").and_then(Value::as_bool) == Some(false) {
        let message = video
            .get("message")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
            .unwrap_or("Video unavailable");
        return Err(Error::extractor(KEY, format!("{KEY} said: {message}")));
    }
    let sources = video
        .get("sources")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract sources"))?;

    let has_av1 = crate::re!(r#"class\s*=\s*["'][^"']*\bdownload-av1\b"#).is_match(&page);
    let mut plain: Vec<Format> = Vec::new();
    let mut hls: Vec<Format> = Vec::new();
    for (kind, by_id) in sources {
        let Some(by_id) = by_id.as_object() else {
            continue;
        };
        for (format_id, def) in by_id {
            let Some(src) = def
                .get("src")
                .and_then(Value::as_str)
                .and_then(url_or_none)
                .filter(|s| s.starts_with("http"))
            else {
                continue;
            };
            if kind == "hls" {
                hls.extend(hls_formats_with(ctx.fetcher, &src, Some("hls"), false));
                continue;
            }
            let height = crate::re!(r"(\d+)[pP]")
                .captures(format_id)
                .and_then(|c| c[1].parse::<u32>().ok());
            let fps = crate::re!(r"(\d+)fps")
                .captures(format_id)
                .and_then(|c| c[1].parse::<f64>().ok());
            let mut f = format_from_url(format_id, &src);
            f.height = height;
            f.fps = fps;
            plain.push(f);
            if has_av1 {
                let mut av1 = format_from_url(&format!("av1-{format_id}"), &src.replace(".mp4", "-av1.mp4"));
                av1.height = height;
                av1.fps = fps;
                av1.vcodec = "av1".to_string();
                plain.push(av1);
            }
        }
    }
    // The AV1 siblings are guesses and some links die: the core probes every direct link and
    // drops the dead ones.

    let mut info = new_info(KEY, KEY, &id, &title, &url.to_string());
    info.formats = [plain, hls].concat();
    info.ext = "mp4".into();
    info.description = ld_str("description");
    info.upload_date = ld_str("uploadDate").and_then(|d| unified_date(&d));
    info.thumbnail = ld
        .as_ref()
        .and_then(|v| v.get("thumbnailUrl").or_else(|| v.get("image")))
        .and_then(|t| match t {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => a.iter().rev().find_map(|x| x.as_str().map(str::to_string)),
            _ => None,
        });
    info.duration = html::meta_content(&page, &["duration", "og:duration"])
        .and_then(|d| parse_duration(&d))
        .or_else(|| ld_str("duration").and_then(|d| parse_duration(&d)));
    info.view_count = ld
        .as_ref()
        .and_then(|v| v.get("interactionStatistic"))
        .and_then(|s| s.get("userInteractionCount"))
        .and_then(Value::as_u64)
        .or_else(|| {
            crate::re!(r#"id=["']cinemaviews1["'][^>]*>\s*([0-9,]+)"#)
                .captures(&page)
                .and_then(|c| str_to_int(&c[1]))
        });
    finish(KEY, info)
}

impl Extractor for Eporner {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        extract_video(ctx, url, &id)
    }
}
