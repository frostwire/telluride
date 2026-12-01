//! Vidyard players (`play.vidyard.com/ID`, `share.vidyard.com/watch/ID`,
//! `*.hubs.vidyard.com/watch/ID`), ported from yt-dlp's `vidyard.py`
//! (`VidyardIE`). The player JSON lists MP4 files and HLS playlists; the CDN
//! wants a `Referer` of `https://play.vidyard.com/`. Videos with several
//! chapters yield their first chapter.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Extracted, Format};
use crate::scrape::{
    finish, format_from_url, get_json, hls_formats_headers, json_get, new_info, str_at, u64_at, url_or_none,
};
use crate::url::Url;
use serde_json::Value;

/// Vidyard watch, share and player URLs.
pub struct Vidyard;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Vidyard = Vidyard;

const KEY: &str = "Vidyard";
const REFERER: &str = "https://play.vidyard.com/";

/// The video's uuid, per yt-dlp's three `_VALID_URL`s.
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
