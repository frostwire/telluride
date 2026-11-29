//! TED talks (`ted.com/talks/...`, `embed.ted.com/...`), ported from yt-dlp's
//! `ted.py` (`TedTalkIE`, `TedEmbedIE`). The page carries a `__NEXT_DATA__`
//! blob with the progressive MP4 URLs and the HLS manifest. Series and
//! playlists are not ported; RTMP resources are skipped.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::model::{Extracted, Format, NO_CODEC};
use crate::scrape::{
    finish, format_from_url, get_text, json_get, new_info, parse_json, str_at, u64_at, url_or_none,
};
use crate::url::Url;
use crate::util::{parse_duration, unified_date};
use serde_json::Value;

/// `https://www.ted.com/talks/slug` and the `embed.ted.com` twin.
pub struct Ted;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Ted = Ted;

const KEY: &str = "TedTalk";

/// The talk slug (`display_id`) for talk URLs; embed URLs have none.
pub fn talk_slug(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://www\.ted\.com/talks(?:/lang/[^/#?]+)?/([\w-]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// True for `embed.ted.com` and `embed-ssl.ted.com` URLs.
pub fn is_embed(url: &Url) -> bool {
    crate::re!(r"^https?://embed(?:-ssl)?\.ted\.com/").is_match(&url.to_string())
}

/// The `__NEXT_DATA__` JSON of a Next.js page.
pub fn next_data(page: &str) -> Option<Value> {
    let c = crate::re!(r#"<script[^>]+id=['"]__NEXT_DATA__['"][^>]*>([^<]+)</script>"#).captures(page)?;
    parse_json(&c[1]).ok()
}

fn formats_of(player: &Value) -> Vec<Format> {
    let mut out = Vec::new();
    let Some(resources) = player.get("resources").and_then(Value::as_object) else {
        return out;
    };
    if let Some(stream) = str_at(&Value::Object(resources.clone()), &["hls", "stream"]).and_then(|u| url_or_none(&u)) {
        out.push(format_from_url("hls", &stream));
    }
    for r in resources.get("h264").and_then(Value::as_array).into_iter().flatten() {
        let Some(url) = str_at(r, &["file"]) else { continue };
        let bitrate = u64_at(r, &["bitrate"]);
        let id = bitrate.map_or_else(|| "h264-nonek".to_string(), |b| format!("h264-{b}k"));
        let mut f = format_from_url(&id, &url);
        f.tbr = bitrate.map(|b| b as f64);
        out.push(f);
    }
    out
}

fn extract_talk(ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
    let page = get_text(ctx.fetcher, &url.to_string())?;
    let data = next_data(&page)
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract next.js data"))?;
    let talk = json_get(&data, &["props", "pageProps", "videoData"])
        .filter(|t| t.is_object())
        .ok_or_else(|| Error::extractor(KEY, "Unable to find the talk data in the page"))?;
    let id = match json_get(talk, &["id"]) {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err(Error::extractor(KEY, "Unable to extract the talk id")),
    };
    let player = talk.get("videoPlayerData").cloned().unwrap_or(Value::Null);
    let mut formats = formats_of(&player);
    if let Some(audio) = str_at(talk, &["audioDownload"]) {
        let mut f = format_from_url("audio", &audio);
        f.vcodec = NO_CODEC.into();
        formats.push(f);
    }
    if formats.is_empty() {
        let ext = player.get("external").cloned().unwrap_or(Value::Null);
        let is_youtube = str_at(&ext, &["service"]).is_some_and(|s| s.eq_ignore_ascii_case("youtube"));
        let target = if is_youtube {
            str_at(&ext, &["code"]).map(|c| format!("https://www.youtube.com/watch?v={c}"))
        } else {
            None
        }
        .or_else(|| str_at(&ext, &["uri"]));
        return match target {
            Some(t) => crate::scrape::delegate(ctx, KEY, &t),
            None => Err(Error::extractor(KEY, "No video formats found")),
        };
    }
    let og = |k: &str| html::meta_content(&page, &[k]);
    let title = str_at(talk, &["title"])
        .or_else(|| og("og:title"))
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
    let mut info = new_info("TedTalk", KEY, &id, &title, &url.to_string());
    info.formats = formats;
    info.uploader = str_at(talk, &["presenterDisplayName"]);
    info.thumbnail = str_at(&player, &["thumb"])
        .or_else(|| og("og:image"))
        .map(|t| t.split('?').next().unwrap_or("").to_string());
    info.description = str_at(talk, &["description"]).or_else(|| og("og:description"));
    info.duration = u64_at(talk, &["duration"])
        .or_else(|| og("video:duration").and_then(|d| parse_duration(&d)));
    info.view_count = u64_at(talk, &["viewedCount"]);
    info.upload_date = str_at(talk, &["publishedAt"]).and_then(|d| unified_date(&d));
    finish(KEY, info)
}

impl Extractor for Ted {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        talk_slug(url).is_some() || is_embed(url)
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        if is_embed(url) {
            let www = crate::re!(r"://embed(?:-ssl)?").replace(&url.to_string(), "://www").into_owned();
            let u = Url::parse(&www)?;
            return extract_talk(ctx, &u);
        }
        talk_slug(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        extract_talk(ctx, url)
    }
}
