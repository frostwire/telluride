//! The video website videos: `rumble.com/embed/ID` and `rumble.com/vID-title.html`.
//!
//! Ported from yt-dlp's `rumble.py` (`RumbleEmbedIE`, `RumbleIE`; see
//! `docs/PORTED.tsv`). Channels and playlists are not ported.
//!
//! # URLs handled
//!
//! [`classify`] returns a [`RumbleId`]:
//!
//! - `https://rumble.com/embed/ID` and `https://rumble.com/embed/ufe9n.ID`
//!   (an optional `prefix.` is dropped): [`RumbleId::Embed`];
//! - `https://rumble.com/vdmum1-some-title.html`: [`RumbleId::Page`]. Paths
//!   starting with `videos` (listings) are refused.
//!
//! # How extraction works
//!
//! For a page URL the page is fetched first and [`embed_id_from_page`] finds
//! the embed id (an `embedUrl`, iframe or script URL, or the
//! `Rumble("play", {video: ...})` bootstrap). Either way the data comes from
//! `https://rumble.com/embedJS/u3/?request=video&ver=2&v=EMBEDID`. That API
//! answers 403 to browser User-Agents without a browser TLS fingerprint, so it
//! is called with the plain client name `Telluride/49`.
//!
//! The `ua` object groups formats by kind (`mp4`, `webm`, `audio`, `hls`,
//! `timeline`, `tar`) and, for objects, by height. `hls` is expanded into
//! renditions, `tar` is skipped, `timeline` is a video-only preview, `audio`
//! is audio-only; `meta` supplies width, height, size and bitrate.
//!
//! # What you get
//!
//! Id (the embed id), title, thumbnail, `upload_date` (`pubDate`),
//! `uploader`, `duration` (omitted for live streams, `live == 2`), and for
//! page URLs also `view_count` and the `og:description`.
//!
//! # Failures
//!
//! A page without any embed id is [`Error::Unsupported`]; `Unable to extract
//! title` when the API has no title (removed video); API HTTP errors surface
//! as [`Error::Http`]; no format ends with `No video formats found`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Fetcher, Request};
use crate::model::{Extracted, Format, NO_CODEC};
use crate::scrape::{
    f64_at, finish, format_from_url, get_json, json_get, new_info, str_at, u32_at, u64_at,
    url_or_none,
};
use crate::url::Url;
use crate::util::{html_unescape, unified_date};
use serde_json::Value;

/// The video website extractor. See the [module documentation](self).
pub struct Rumble;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Rumble = Rumble;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Rumble";

/// Which kind of the video website URL this is, as decided by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum RumbleId {
    /// An embed URL (`/embed/[prefix.]ID`): the id goes to the API as is.
    Embed(String),
    /// A video page (`/vID-title.html`): the embed id must be scraped from it.
    Page(String),
}

/// Classifies `url`, applying yt-dlp's two `_VALID_URL`s; `None` for other
/// URLs and for `/videos...` listings.
///
/// # Examples
///
/// ```
/// use telluride::extractor::rumble::{classify, RumbleId};
/// use telluride::url::Url;
///
/// let embed = Url::parse("https://rumble.com/embed/ufe9n.v5pv5f/").unwrap();
/// assert_eq!(classify(&embed), Some(RumbleId::Embed("v5pv5f".into())));
///
/// let page = Url::parse("https://rumble.com/vdmum1-moose-the-dog.html").unwrap();
/// assert!(matches!(classify(&page), Some(RumbleId::Page(_))));
///
/// assert_eq!(classify(&Url::parse("https://rumble.com/videos?q=x").unwrap()), None);
/// ```
pub fn classify(url: &Url) -> Option<RumbleId> {
    let s = url.to_string();
    if let Some(c) = crate::re!(r"^https?://(?:www\.)?rumble\.com/embed/(?:[0-9a-z]+\.)?([0-9a-z]+)").captures(&s) {
        return Some(RumbleId::Embed(c[1].to_string()));
    }
    let c = crate::re!(r"^https?://(?:www\.)?rumble\.com/(v[\w.-]+)[^/]*$").captures(&s)?;
    (!c[1].starts_with("videos")).then(|| RumbleId::Page(c[1].to_string()))
}

/// The embed id a video page points at: an `embedUrl`/iframe/script URL, or
/// the `Rumble("play", {video: "id"})` bootstrap. `None` when the page has
/// neither (the caller reports the URL as unsupported).
///
/// # Examples
///
/// ```
/// use telluride::extractor::rumble::embed_id_from_page;
///
/// let page = r#"<iframe src="https://rumble.com/embed/v5pv5f/?pub=4"></iframe>"#;
/// assert_eq!(embed_id_from_page(page).as_deref(), Some("v5pv5f"));
/// assert_eq!(embed_id_from_page("<html></html>"), None);
/// ```
pub fn embed_id_from_page(page: &str) -> Option<String> {
    let embed = crate::re!(r#"(?:<(?:script|iframe)[^>]+\bsrc=|["']embedUrl["']\s*:\s*)["']https?://(?:www\.)?rumble\.com/embed/(?:[0-9a-z]+\.)?([0-9a-z]+)"#);
    if let Some(c) = embed.captures(page) {
        return Some(c[1].to_string());
    }
    let play = crate::re!(r#"<script>[^<]*\bRumble\(\s*"play"\s*,\s*\{[^}]*['"]?video['"]?\s*:\s*['"]([0-9a-z]+)['"]"#);
    play.captures(page).map(|c| c[1].to_string())
}

/// Adds one `ua` entry as a format: `hls` is expanded, `tar` skipped, `timeline`/`audio` flagged video-less or audio-only.
fn push_format(
    fetcher: &dyn Fetcher,
    out: &mut Vec<Format>,
    kind: &str,
    info: &Value,
    height_hint: Option<&str>,
    fps: Option<f64>,
    live: bool,
) {
    let Some(url) = str_at(info, &["url"]).and_then(|u| url_or_none(&u)) else {
        return;
    };
    if kind == "tar" {
        return;
    }
    let meta = info.get("meta").cloned().unwrap_or(Value::Null);
    let height = u32_at(&meta, &["h"]).or_else(|| height_hint.and_then(|h| h.parse().ok()));
    if kind == "hls" {
        out.extend(crate::scrape::hls_formats(fetcher, &url, "hls", live));
        return;
    }
    let id = match height {
        Some(h) => format!("{kind}-{h}p"),
        None => kind.to_string(),
    };
    let mut f = format_from_url(&id, &url);
    if kind == "timeline" {
        f.acodec = NO_CODEC.into();
        f.format_note = Some("Timeline".into());
    }
    if kind == "audio" {
        f.vcodec = NO_CODEC.into();
    }
    if kind != "timeline" && kind != "audio" {
        f.fps = fps;
    }
    f.tbr = u64_at(&meta, &["bitrate"]).map(|b| b as f64);
    f.filesize = u64_at(&meta, &["size"]);
    f.width = u32_at(&meta, &["w"]);
    f.height = height;
    out.push(f);
}

/// Every format of the API record's `ua` object (grouped by kind, then by height or as a list).
fn formats_of(fetcher: &dyn Fetcher, video: &Value) -> Vec<Format> {
    let fps = f64_at(video, &["fps"]);
    let live = u64_at(video, &["live"]) == Some(2);
    let mut out = Vec::new();
    let Some(ua) = video.get("ua").and_then(Value::as_object) else {
        return out;
    };
    for (kind, group) in ua {
        match group {
            Value::Object(by_height) => by_height
                .iter()
                .for_each(|(h, info)| push_format(fetcher, &mut out, kind, info, Some(h), fps, live)),
            Value::Array(items) => items
                .iter()
                .for_each(|info| push_format(fetcher, &mut out, kind, info, None, fps, live)),
            _ => {}
        }
    }
    out
}

impl Extractor for Rumble {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let (embed_id, page) = match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            RumbleId::Embed(id) => (id, None),
            RumbleId::Page(_) => {
                let page = get_ok(ctx.fetcher, &Request::get(url.to_string()))?.text();
                let id = embed_id_from_page(&page).ok_or_else(|| Error::Unsupported(url.to_string()))?;
                (id, Some(page))
            }
        };
        let api = format!("https://rumble.com/embedJS/u3/?request=video&ver=2&v={embed_id}");
        // The API answers 403 to browser User-Agents that lack a browser TLS
        // fingerprint, so it is called with a plain client name.
        let video = get_json(ctx.fetcher, &Request::get(api).header("User-Agent", "Telluride/49"))?;
        let title = str_at(&video, &["title"])
            .map(|t| html_unescape(&t).into_owned())
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut info = new_info("Rumble", KEY, &embed_id, &title, &url.to_string());
        info.formats = formats_of(ctx.fetcher, &video);
        info.thumbnail = json_get(&video, &["t", "0"])
            .and_then(|t| str_at(t, &["i"]))
            .or_else(|| str_at(&video, &["i"]))
            .and_then(|t| url_or_none(&t));
        info.upload_date = str_at(&video, &["pubDate"]).and_then(|d| unified_date(&d));
        info.uploader = str_at(&video, &["author", "name"]);
        let live = u64_at(&video, &["live"]).unwrap_or(0);
        info.duration = (live != 2).then(|| u64_at(&video, &["duration"])).flatten();
        if let Some(page) = page {
            info.view_count = crate::re!(r#""userInteractionCount"\s*:\s*(\d+)"#)
                .captures(&page)
                .and_then(|c| c[1].parse().ok());
            info.description = html::meta_content(&page, &["og:description"]);
        }
        finish(KEY, info)
    }
}
