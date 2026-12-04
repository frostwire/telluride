//! The video website players: `play.vidyard.com/ID`, `share.vidyard.com/watch/ID`,
//! `embed.vidyard.com/share/ID` and `*.hubs.vidyard.com/watch/ID`.
//!
//! Ported from yt-dlp's `vidyard.py` (`VidyardIE`; see `docs/PORTED.tsv`).
//! Multi-chapter videos (which yt-dlp returns as a playlist) give only their
//! first chapter.
//!
//! # URLs handled
//!
//! [`video_id`] takes the id (letters, digits, `_`, `-`) from
//! `https://SUB[.hubs].vidyard.com/watch/ID`,
//! `https://embed.vidyard.com/share/ID` or `https://share.vidyard.com/share/ID`,
//! and `https://play.vidyard.com/ID` (also `/player/ID`).
//!
//! # How extraction works
//!
//! 1. `GET https://play.vidyard.com/player/ID.json`; the first of
//!    `payload.chapters` is the video. Its `facadeUuid` is the id reported.
//! 2. `GET https://play.vidyard.com/video/FACADE` gives a better name,
//!    duration and thumbnail; if it fails the chapter's own fields are used.
//! 3. `sources.hls` (the `auto` profile master, or every listed playlist) is
//!    expanded into renditions; other source kinds (`mp4`, `webm`, ...) become
//!    `http-KIND-PROFILE` formats whose height comes from the profile
//!    (`720p`). Duplicate URLs are dropped (the first wins).
//!
//! The CDN refuses requests without `Referer: https://play.vidyard.com/`, so
//! it is sent for the playlists and recorded in every format's
//! `http_headers` for the downloader.
//!
//! # What you get
//!
//! Title, HTML-unescaped description, `duration`, thumbnail and the formats
//! above. No uploader or date.
//!
//! # Failures
//!
//! `Unable to find the video in the player data` (unknown or private id: the
//! player JSON has no chapters) and `No video formats found`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Extracted, Format};
use crate::scrape::{
    finish, format_from_url, get_json, hls_formats_headers, json_get, new_info, str_at, u64_at, url_or_none,
};
use crate::url::Url;
use serde_json::Value;

/// The video website extractor. See the [module documentation](self).
pub struct Vidyard;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Vidyard = Vidyard;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Vidyard";
/// The `Referer` the CDN insists on, for playlists and for the downloader.
const REFERER: &str = "https://play.vidyard.com/";

/// The video's uuid, per yt-dlp's three `_VALID_URL`s; `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::vidyard::video_id;
/// use telluride::url::Url;
///
/// let watch = Url::parse("https://share.vidyard.com/watch/PYqVdCiYwXdwEo3MEvVuo6?").unwrap();
/// assert_eq!(video_id(&watch).as_deref(), Some("PYqVdCiYwXdwEo3MEvVuo6"));
///
/// let player = Url::parse("https://play.vidyard.com/PYqVdCiYwXdwEo3MEvVuo6.html").unwrap();
/// assert_eq!(video_id(&player).as_deref(), Some("PYqVdCiYwXdwEo3MEvVuo6"));
///
/// assert_eq!(video_id(&Url::parse("https://www.vidyard.com/").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    for re in [
        crate::re!(r"^https?://[\w-]+(?:\.hubs)?\.vidyard\.com/watch/([\w-]+)"),
        crate::re!(r"^https?://(?:embed|share)\.vidyard\.com/share/([\w-]+)"),
        crate::re!(r"^https?://play\.vidyard\.com/(?:player/)?([\w-]+)"),
    ] {
        if let Some(c) = re.captures(&s) {
            return Some(c[1].to_string());
        }
    }
    None
}

/// HLS renditions plus the plain sources of one chapter, deduplicated by URL, each carrying the `Referer`.
fn formats_of(ctx: &Context<'_>, sources: &Value) -> Vec<Format> {
    let mut out = Vec::new();
    let hls = sources.get("hls").and_then(Value::as_array).cloned().unwrap_or_default();
    let headers = [("Referer", REFERER)];
    let master = hls
        .iter()
        .find(|v| str_at(v, &["profile"]).as_deref() == Some("auto"))
        .and_then(|v| str_at(v, &["url"]))
        .and_then(|u| url_or_none(&u));
    if let Some(m) = master {
        out.extend(hls_formats_headers(ctx.fetcher, &m, Some("hls"), false, &headers));
    } else {
        for v in &hls {
            if let Some(u) = str_at(v, &["url"]).and_then(|u| url_or_none(&u)) {
                out.extend(hls_formats_headers(ctx.fetcher, &u, Some("hls"), false, &headers));
            }
        }
    }
    for (kind, list) in sources.as_object().into_iter().flatten().filter(|(k, _)| *k != "hls") {
        for s in list.as_array().into_iter().flatten() {
            let Some(u) = str_at(s, &["url"]).and_then(|u| url_or_none(&u)) else { continue };
            let profile = str_at(s, &["profile"]);
            let id = match &profile {
                Some(p) => format!("http-{kind}-{p}"),
                None => format!("http-{kind}"),
            };
            let mut f = format_from_url(&id, &u);
            if let Some(ext) = str_at(s, &["mimeType"]).and_then(|m| super::generic::ext_from_mime(&m).map(String::from)) {
                f.ext = ext;
            }
            f.height = profile.as_deref().and_then(|p| p.trim_end_matches('p').parse().ok());
            out.push(f);
        }
    }
    // `_remove_duplicate_formats`: the first of equal URLs wins.
    let mut seen: Vec<String> = Vec::new();
    out.retain(|f| {
        let fresh = !seen.contains(&f.url);
        seen.push(f.url.clone());
        fresh
    });
    for f in &mut out {
        f.http_headers.insert("Referer".into(), REFERER.into());
    }
    out
}

impl Extractor for Vidyard {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let answer = get_json(ctx.fetcher, &Request::get(format!("https://play.vidyard.com/player/{id}.json")))?;
        let chapter = json_get(&answer, &["payload", "chapters", "0"])
            .filter(|c| c.is_object())
            .ok_or_else(|| Error::extractor(KEY, "Unable to find the video in the player data"))?;
        let facade = str_at(chapter, &["facadeUuid"]).unwrap_or_else(|| id.clone());
        let extra = get_json(ctx.fetcher, &Request::get(format!("https://play.vidyard.com/video/{facade}"))).ok();
        let title = extra
            .as_ref()
            .and_then(|e| str_at(e, &["name"]))
            .or_else(|| str_at(chapter, &["name"]))
            .unwrap_or_else(|| facade.clone());
        let mut info = new_info("Vidyard", KEY, &facade, &title, &url.to_string());
        info.formats = formats_of(ctx, chapter.get("sources").unwrap_or(&Value::Null));
        info.description = str_at(chapter, &["description"]).map(|d| crate::util::html_unescape(&d).into_owned());
        info.duration = extra
            .as_ref()
            .and_then(|e| u64_at(e, &["seconds"]))
            .or_else(|| crate::scrape::f64_at(chapter, &["milliseconds"]).map(|m| (m / 1000.0) as u64))
            .or_else(|| u64_at(chapter, &["seconds"]));
        info.thumbnail = extra
            .as_ref()
            .and_then(|e| str_at(e, &["thumbnailUrl"]))
            .or_else(|| str_at(chapter, &["thumbnailUrls", "normal"]))
            .and_then(|t| url_or_none(&t));
        finish(KEY, info)
    }
}
