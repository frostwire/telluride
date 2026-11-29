//! Vimeo videos (`vimeo.com/ID`, `player.vimeo.com/video/ID`), ported from
//! yt-dlp's `vimeo.py` (`_parse_config` and the player-config path of
//! `VimeoIE`). The public player config is fetched for any embeddable video;
//! yt-dlp's own `vimeo.com/ID` route needs a login today, so this one is more
//! permissive. Progressive files are direct formats; the HLS and DASH CDN
//! manifests are listed as single manifest formats. Password-protected,
//! rented and live-event videos, channels, albums and users are not ported.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Request};
use crate::model::Extracted;
use crate::scrape::{
    f64_at, finish_ordered, format_from_url, get_json, json_get, json_with_status, new_info,
    str_at, u32_at, u64_at, url_or_none,
};
use crate::url::Url;
use serde_json::Value;

/// Vimeo video URLs.
pub struct Vimeo;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Vimeo = Vimeo;

const KEY: &str = "Vimeo";

/// `(video id, unlisted hash)` per yt-dlp's `_VALID_URL` (the `user…` and
/// `moogaloop` branches excepted).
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
    for kind in ["hls", "dash"] {
        let Some(cdns) = json_get(files, &[kind, "cdns"]).and_then(Value::as_object) else {
            continue;
        };
        for (cdn, data) in cdns {
            let Some(manifest) = str_at(data, &["url"]) else { continue };
            for (suffix, m) in separated_manifests(&manifest) {
                let id = format!("{kind}-{cdn}{suffix}");
                let m = if kind == "dash" { resolve_dash(fetcher, &m) } else { m };
                out.push(format_from_url(&id, &m.replace("/master.json", "/master.mpd")));
            }
        }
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
        // Progressive files first (worst to best by height), manifests last
        // are not comparable, so keep progressive in order and manifests after.
        let (mut prog, manifests): (Vec<_>, Vec<_>) =
            info.formats.drain(..).partition(|f| f.format_id.starts_with("http-"));
        prog.sort_by_key(|f| (f.height.unwrap_or(0), f.tbr.unwrap_or(0.0) as u64));
        info.formats = manifests;
        info.formats.extend(prog);
        finish_ordered(KEY, info)
    }
}
