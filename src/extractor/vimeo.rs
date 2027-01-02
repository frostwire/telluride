//! The video website videos, through the public player configuration.
//!
//! Ported from yt-dlp's `vimeo.py` (`_parse_config` and the player-config path of `VimeoIE`);
//! see `docs/PORTED.tsv`.
//!
//! # URLs handled
//!
//! * `https://vimeo.com/76979871` and `https://www.vimeo.com/76979871`;
//! * unlisted videos with a hash: `https://vimeo.com/76979871/8272103f6e`;
//! * `https://player.vimeo.com/video/76979871` (the embed URL).
//!
//! Not handled (`suitable` is false): `event/`, `ondemand/`, `.../review/...` pages, and
//! channel, album and showcase listings.
//!
//! # How it extracts
//!
//! One GET of `https://player.vimeo.com/video/ID/config` (with `?h=HASH` for unlisted videos and
//! a `Referer` of `vimeo.com`). Its `video` object has the title, owner, duration and
//! thumbnails; its `files` object lists the formats:
//!
//! * **progressive** MP4 files become direct HTTP formats (`http-<quality>`);
//! * **HLS** and **DASH** CDN manifests are expanded into their variant streams, one set per
//!   CDN (`hls-<cdn>`, `dash-<cdn>`); a manifest under `/sep/video/` is listed both muxed and
//!   with separate tracks (`_sep`).
//!
//! yt-dlp's own `vimeo.com/ID` route needs a login today; this port always uses the player
//! config, so it is more permissive and works for any embeddable video.
//!
//! # Failure modes
//!
//! Password-protected, rented, members-only and domain-restricted videos answer the config with
//! a JSON `message`, which is returned as `[Vimeo] <message>`. A video without files gives
//! `No video formats found`. Live events are not ported.
//!
//! # What `Info` contains
//!
//! `id`, `title`, `uploader` (owner name), `duration`, `thumbnail` (the largest listed),
//! `webpage_url` `https://vimeo.com/ID`, and the formats above sorted worst to best.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::vimeo::{video_id, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let plain = Url::parse("https://vimeo.com/76979871").unwrap();
//! assert_eq!(video_id(&plain), Some(("76979871".into(), None)));
//!
//! let unlisted = Url::parse("https://vimeo.com/76979871/8272103f6e").unwrap();
//! assert_eq!(video_id(&unlisted), Some(("76979871".into(), Some("8272103f6e".into()))));
//!
//! let embed = Url::parse("https://player.vimeo.com/video/76979871").unwrap();
//! assert!(EXTRACTOR.suitable(&embed));
//!
//! let album = Url::parse("https://vimeo.com/album/123").unwrap();
//! assert!(!EXTRACTOR.suitable(&album));
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Request};
use crate::model::Extracted;
use crate::scrape::{
    f64_at, finish, format_from_url, get_json, json_get, json_with_status, new_info,
    str_at, u32_at, u64_at, url_or_none,
};
use crate::url::Url;
use serde_json::Value;

/// The extractor for the video website video and player URLs.
pub struct Vimeo;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Vimeo = Vimeo;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "Vimeo";

/// Returns `(video id, unlisted hash)` for a video website video URL, per yt-dlp's `_VALID_URL` (the
/// `user...` and `moogaloop` branches excepted), or `None` for any other URL, including events,
/// on-demand pages, review links and channel/album/showcase listings.
///
/// # Examples
///
/// ```
/// use telluride::extractor::vimeo::video_id;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://vimeo.com/channels/staffpicks/76979871").unwrap();
/// assert_eq!(video_id(&u), Some(("76979871".into(), None)));
/// let not_vimeo = Url::parse("https://example.com/76979871").unwrap();
/// assert_eq!(video_id(&not_vimeo), None);
/// ```
pub fn video_id(url: &Url) -> Option<(String, Option<String>)> {
    if !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    if !matches!(url.host.as_str(), "vimeo.com" | "www.vimeo.com" | "player.vimeo.com") {
        return None;
    }
    let path = url.path.strip_prefix('/')?;
    let excluded = path.starts_with("event/")
        || path.starts_with("ondemand/")
        || crate::re!(r"^[^/]+/review/").is_match(path)
        || crate::re!(r"^(?:channels|album|showcase)/[^/]+/?$").is_match(path);
    if excluded {
        return None;
    }
    let c = crate::re!(r"^(?:.*?/)??(?:videos?/)?([0-9]+)(?:/([\da-f]{10}))?/?$").captures(path)?;
    Some((c[1].to_string(), c.get(2).map(|m| m.as_str().to_string())))
}

/// Builds the format list from the config's `files` object: progressive MP4s plus every HLS and
/// DASH manifest of every CDN. A failed fetch keeps the manifest as a single format.
fn config_formats(fetcher: &dyn Fetcher, files: &Value) -> Vec<crate::model::Format> {
    let mut out = Vec::new();
    for f in files.get("progressive").and_then(Value::as_array).into_iter().flatten() {
        let Some(url) = str_at(f, &["url"]) else { continue };
        let quality = str_at(f, &["quality"]).unwrap_or_default();
        let mut fmt = format_from_url(&format!("http-{quality}"), &url);
        fmt.ext = "mp4".into();
        fmt.width = u32_at(f, &["width"]);
        fmt.height = u32_at(f, &["height"]);
        fmt.fps = f64_at(f, &["fps"]).map(f64::floor);
        fmt.tbr = u64_at(f, &["bitrate"]).map(|b| b as f64);
        out.push(fmt);
    }
    let mut manifests = Vec::new();
    for kind in ["hls", "dash"] {
        let Some(cdns) = json_get(files, &[kind, "cdns"]).and_then(Value::as_object) else {
            continue;
        };
        for (cdn, data) in cdns {
            let Some(manifest) = str_at(data, &["url"]) else { continue };
            for (suffix, m) in separated_manifests(&manifest) {
                let id = format!("{kind}-{cdn}{suffix}");
                manifests.push((kind, m, id));
            }
        }
    }
    for formats in crate::util::par_map(&manifests, |(kind, m, id)| {
        if *kind == "hls" {
            crate::scrape::hls_formats(fetcher, m, id, false)
        } else {
            let url = resolve_dash(fetcher, m).replace("/master.json", "/master.mpd");
            crate::scrape::dash_formats(fetcher, &url, id)
        }
    }) {
        out.extend(formats);
    }
    out
}

/// yt-dlp lists both the muxed and the `/sep/video/` (separate tracks) variant
/// of a manifest when the URL contains `/sep/video/`.
fn separated_manifests(manifest: &str) -> Vec<(&'static str, String)> {
    if manifest.contains("/sep/video/") {
        vec![
            ("", manifest.replace("/sep/video/", "/video/")),
            ("_sep", manifest.to_string()),
        ]
    } else {
        vec![("", manifest.to_string())]
    }
}

/// Some DASH manifests are announced as a JSON document (`json=1`) whose `url` is the real
/// manifest; follows it once and falls back to the announced URL.
fn resolve_dash(fetcher: &dyn Fetcher, url: &str) -> String {
    if !url.contains("json=1") {
        return url.to_string();
    }
    get_json(fetcher, &Request::get(url))
        .ok()
        .and_then(|j| str_at(&j, &["url"]))
        .unwrap_or_else(|| url.to_string())
}

impl Extractor for Vimeo {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let (id, hash) = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let mut config_url = format!("https://player.vimeo.com/video/{id}/config");
        if let Some(h) = &hash {
            config_url.push_str(&format!("?h={h}"));
        }
        let req = Request::get(&config_url).header("Referer", "https://vimeo.com/");
        let (status, body) = json_with_status(ctx.fetcher, &req)?;
        let config = match (status, body) {
            (200..=299, Some(c)) => c,
            (200..=299, None) => return Err(Error::Parse("Unable to parse JSON response".into())),
            (_, Some(c)) if str_at(&c, &["message"]).is_some() => {
                return Err(Error::extractor(KEY, str_at(&c, &["message"]).unwrap_or_default()))
            }
            _ => return Err(Error::Http { status, url: config_url }),
        };
        let video = config
            .get("video")
            .filter(|v| v.is_object())
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract the video data from the player config"))?;
        let files = video
            .get("files")
            .filter(|f| f.is_object())
            .or_else(|| json_get(&config, &["request", "files"]))
            .cloned()
            .unwrap_or(Value::Null);
        let title = str_at(video, &["title"])
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let vid = match video.get("id") {
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => id.clone(),
        };
        let mut info = new_info("vimeo", KEY, &vid, &title, &format!("https://vimeo.com/{vid}"));
        info.formats = config_formats(ctx.fetcher, &files);
        if let Some(src) = json_get(video, &["live_event", "archive", "source_url"])
            .and_then(Value::as_str)
            .and_then(url_or_none)
            .filter(|_| str_at(video, &["live_event", "archive", "status"]).as_deref() == Some("done"))
        {
            info.formats.push(format_from_url("live-archive-source", &src));
        }
        info.uploader = str_at(video, &["owner", "name"]);
        info.duration = u64_at(video, &["duration"]);
        info.thumbnail = str_at(video, &["thumbnail_url"])
            .or_else(|| json_get(video, &["thumbs"]).and_then(Value::as_object).and_then(|t| {
                t.iter().max_by_key(|(k, _)| k.parse::<u32>().unwrap_or(0)).and_then(|(_, v)| v.as_str().map(str::to_string))
            }))
            .and_then(|t| url_or_none(&t));
        finish(KEY, info)
    }
}
