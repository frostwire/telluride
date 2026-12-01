//! OK.ru (Odnoklassniki) videos: `ok.ru/video/ID`, `ok.ru/videoembed/ID`,
//! `ok.ru/live/ID` and the `odnoklassniki.ru` twin.
//!
//! Ported from yt-dlp's `odnoklassniki.py` (`OdnoklassnikiIE`; see
//! `docs/PORTED.tsv`). Subtitles are skipped.
//!
//! # URLs handled
//!
//! [`video_id`] returns `(id, is_embed)` for `http`/`https` URLs on `ok.ru`,
//! `odnoklassniki.ru` (with or without `www.`) shaped like `/video/ID`,
//! `/videoembed/ID`, `/live/ID`, `/web-api/video/moviePlayer/ID` or
//! `/dk?...st.mvId=ID`. Ids are digits (and `-`).
//!
//! # How extraction works
//!
//! 1. `GET https://ok.ru/video/ID` (or `/videoembed/ID` for embed URLs). The
//!    site's own error box (`vp_video_stub_txt`) and the "Access to this
//!    video is restricted" marker are turned into errors.
//! 2. The player is configured by a `data-options` JSON attribute
//!    ([`player_options`]; HTML-unescaped). An external player (`isExternalPlayer`)
//!    or a `USER_YOUTUBE` provider is handed back to the registry through
//!    `scrape::delegate`, which is how YouTube-backed posts resolve.
//! 3. The metadata is `flashvars.metadata`, or POSTed from
//!    `flashvars.metadataUrl` with the page location.
//! 4. Formats: the DASH/WebM/HLS manifests the metadata names are expanded in
//!    parallel; the `videos[]` entries are progressive MP4s whose heights are
//!    inferred from the quality names (`mobile` 144 .. `ultra` 2160) and which
//!    are ordered by their `type=` digit; an `rtmpUrl` becomes an `flv`
//!    format.
//!
//! # What you get
//!
//! Title, thumbnail (`poster`), `duration`, `uploader` (author name),
//! `upload_date` from the `ya:ovs:upload_date` meta tag, and the formats
//! above; `webpage_url` is `https://ok.ru/video/ID`.
//!
//! # Failures
//!
//! The site's own message (removed, blocked, ...), `This video is
//! restricted: account authentication is required`, `Unable to extract
//! player`, `Unable to extract the player metadata`, `Unable to extract
//! title`, and `This video is paid, subscribe to download it` when payment
//! info is present and no format is. When the page changes, check
//! `data-options` and `flashvars` first.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Fetcher, Method, Request};
use crate::model::{Extracted, Format};
use crate::scrape::{
    finish, format_from_url, get_json, json_get, new_info, parse_json, str_at, u64_at,
    url_or_none,
};
use crate::url::{percent_decode, Url};
use crate::util::{html_unescape, unified_date};
use serde_json::Value;

/// The OK.ru extractor. See the [module documentation](self).
pub struct OkRu;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: OkRu = OkRu;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Odnoklassniki";
/// yt-dlp's `qualities(...)` order of the `type=` digit, worst first.
const QUALITY_ORDER: &str = "40123567";

/// `(id, is_embed)` per yt-dlp's `_VALID_URL`; `is_embed` is true for
/// `/videoembed/` URLs, which are fetched from the embed endpoint. `None` for
/// other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::okru::video_id;
/// use telluride::url::Url;
///
/// let page = Url::parse("https://ok.ru/video/20079905452").unwrap();
/// assert_eq!(video_id(&page), Some(("20079905452".to_string(), false)));
///
/// let embed = Url::parse("https://www.ok.ru/videoembed/20079905452").unwrap();
/// assert_eq!(video_id(&embed), Some(("20079905452".to_string(), true)));
///
/// assert_eq!(video_id(&Url::parse("https://ok.ru/group/123").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<(String, bool)> {
    let s = url.to_string();
    let c = crate::re!(r"^https?://(?:www\.)?(?:odnoklassniki|ok)\.ru/(?:video(embed)?/|web-api/video/moviePlayer/|live/|dk\?.*?st\.mvId=)([\d-]+)")
        .captures(&s)?;
    Some((c[2].to_string(), c.get(1).is_some()))
}

/// The player options JSON: `data-options="{...ID...}"` (either quote style),
/// HTML-unescaped and parsed. The attribute must mention `id`, which skips the
/// other players on the page (related videos). `None` when absent or invalid.
///
/// # Examples
///
/// ```
/// use telluride::extractor::okru::player_options;
///
/// let page = r#"<div data-options="{&quot;a&quot;:&quot;123&quot;}"></div>"#;
/// assert_eq!(player_options(page, "123").unwrap()["a"], "123");
/// assert!(player_options(page, "999").is_none());
/// ```
pub fn player_options(page: &str, id: &str) -> Option<Value> {
    let id = regex::escape(id);
    let re = regex::Regex::new(&format!(
        r#"data-options=(?:"(\{{.+?{id}.+?\}})"|'(\{{.+?{id}.+?\}})')"#
    ))
    .ok()?;
    let c = re.captures(page)?;
    let raw = c.get(1).or_else(|| c.get(2))?.as_str();
    parse_json(&html_unescape(raw)).ok()
}

/// Heights yt-dlp assigns to the quality names of `videos[]`.
fn height_of(name: &str) -> Option<u32> {
    Some(match name {
        "mobile" => 144,
        "lowest" => 240,
        "low" => 360,
        "sd" => 480,
        "hd" => 720,
        "full" => 1080,
        "quad" => 1440,
        "ultra" => 2160,
        _ => return None,
    })
}

/// Position of the URL's `type=` digit in [`QUALITY_ORDER`]; higher is better.
fn quality_rank(url: &str) -> usize {
    crate::re!(r"\btype[/=](\d)")
        .captures(url)
        .and_then(|c| QUALITY_ORDER.find(&c[1]))
        .unwrap_or(0)
}

/// The progressive MP4s of `videos[]`, worst to best.
fn mp4_formats(metadata: &Value) -> Vec<Format> {
    let mut formats: Vec<Format> = metadata
        .get("videos")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let url = url_or_none(&str_at(v, &["url"])?)?;
            let name = str_at(v, &["name"]).unwrap_or_default();
            let mut f = format_from_url(&name, &url);
            f.ext = "mp4".into();
            f.height = height_of(&name);
            f.format_note = Some(name);
            Some(f)
        })
        .collect();
    formats.sort_by_key(|f| quality_rank(&f.url));
    formats
}

/// DASH, WebM-DASH and HLS manifests named by the metadata, expanded in parallel.
fn manifest_formats(fetcher: &dyn Fetcher, metadata: &Value) -> Vec<Format> {
    let url_of = |key: &str| str_at(metadata, &[key]).and_then(|u| url_or_none(&u));
    // Every manifest the page names is fetched at the same time, the answers kept in this order.
    let mut manifests: Vec<(&str, String, bool)> = Vec::new();
    for (id, key) in [("dash", "ondemandDash"), ("webm", "metadataWebmUrl")] {
        if let Some(u) = url_of(key) {
            manifests.push((id, u, true));
        }
    }
    for key in ["ondemandHls", "hlsManifestUrl", "hlsMasterPlaylistUrl"] {
        if let Some(u) = url_of(key) {
            manifests.push(("hls", u, false));
        }
    }
    crate::util::par_map(&manifests, |(id, u, dash)| {
        if *dash {
            crate::scrape::dash_formats(fetcher, u, id)
        } else {
            crate::scrape::hls_formats(fetcher, u, id, false)
        }
    })
    .into_iter()
    .flatten()
    .collect()
}

/// The site's own error text when the page is a "video unavailable" stub.
fn page_error(page: &str) -> Option<String> {
    let c = crate::re!(r#"(?s)class="[^"]*\bvp_video_stub_txt\b[^"]*"[^>]*>(.*?)</div>"#).captures(page)?;
    let text = crate::scrape::clean_html(&c[1]);
    (!text.is_empty()).then_some(text)
}

/// `flashvars.metadata`, or the JSON POSTed from `flashvars.metadataUrl`.
fn load_metadata(ctx: &Context<'_>, flashvars: &Value) -> Result<Value> {
    if let Some(m) = flashvars.get("metadata").filter(|m| m.is_object()) {
        return Ok(m.clone());
    }
    let meta_url = str_at(flashvars, &["metadataUrl"])
        .map(|u| percent_decode(&u))
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract the player metadata"))?;
    let body = str_at(flashvars, &["location"])
        .map(|l| format!("st.location={}", crate::url::percent_encode(&l)))
        .unwrap_or_default();
    let mut req = Request::get(meta_url).header("Content-Type", "application/x-www-form-urlencoded");
    req.method = Method::Post;
    req.body = body.into_bytes();
    get_json(ctx.fetcher, &req)
}

impl Extractor for OkRu {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let (id, embed) = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let mode = if embed { "videoembed" } else { "video" };
        let page = get_ok(ctx.fetcher, &Request::get(format!("https://ok.ru/{mode}/{id}")))?.text();
        if let Some(e) = page_error(&page) {
            return Err(Error::extractor(KEY, e));
        }
        if page.contains(">Access to this video is restricted</div>") {
            return Err(Error::extractor(KEY, "This video is restricted: account authentication is required"));
        }
        let player = player_options(&page, &id)
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract player"))?;
        if player.get("isExternalPlayer").and_then(Value::as_bool) == Some(true) {
            if let Some(ext) = str_at(&player, &["url"]) {
                return crate::scrape::delegate(ctx, KEY, &ext);
            }
        }
        let flashvars = player.get("flashvars").cloned().unwrap_or(Value::Null);
        let metadata = load_metadata(ctx, &flashvars)?;
        let movie = metadata.get("movie").cloned().unwrap_or(Value::Null);
        let provider = str_at(&metadata, &["provider"]);
        if provider.as_deref() == Some("USER_YOUTUBE") {
            if let Some(c) = str_at(&movie, &["contentId"]) {
                return crate::scrape::delegate(ctx, KEY, &format!("https://www.youtube.com/watch?v={c}"));
            }
        }
        let title = str_at(&movie, &["title"])
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut info = new_info("Odnoklassniki", KEY, &id, &title, &format!("https://ok.ru/video/{id}"));
        info.thumbnail = str_at(&movie, &["poster"]);
        info.duration = u64_at(&movie, &["duration"]);
        info.uploader = json_get(&metadata, &["author", "name"]).and_then(Value::as_str).map(str::to_string);
        info.upload_date = html::meta_content(&page, &["ya:ovs:upload_date"]).and_then(|d| unified_date(&d));
        let mut formats = manifest_formats(ctx.fetcher, &metadata);
        formats.extend(mp4_formats(&metadata));
        if let Some(rtmp) = str_at(&metadata, &["rtmpUrl"]) {
            let mut f = format_from_url("rtmp", &rtmp);
            f.ext = "flv".into();
            formats.insert(0, f);
        }
        if formats.is_empty() && metadata.get("paymentInfo").is_some_and(|p| !p.is_null()) {
            return Err(Error::extractor(KEY, "This video is paid, subscribe to download it"));
        }
        info.formats = formats;
        finish(KEY, info)
    }
}
