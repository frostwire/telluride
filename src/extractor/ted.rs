//! The video website talks: `ted.com/talks/...` and the `embed.ted.com` twin.
//!
//! Ported from yt-dlp's `ted.py` (`TedTalkIE`, `TedEmbedIE`; see
//! `docs/PORTED.tsv`). Series, speakers and playlists are not ported; RTMP
//! resources are skipped.
//!
//! # URLs handled
//!
//! - [`talk_slug`]: `https://www.ted.com/talks/SLUG` and
//!   `https://www.ted.com/talks/lang/CODE/SLUG`;
//! - [`is_embed`]: `https://embed.ted.com/...` and `embed-ssl.ted.com`; the
//!   extractor rewrites them to the `www.ted.com` URL of the same path and
//!   extracts that, as yt-dlp's `TedEmbedIE` does.
//!
//! # How extraction works
//!
//! The talk page is a Next.js page; [`next_data`] reads its
//! `__NEXT_DATA__` JSON and `props.pageProps.videoData` is the record.
//! `videoPlayerData.resources` supplies the HLS manifest (`hls.stream`,
//! expanded into renditions) and the progressive MP4s (`h264[]`, id
//! `h264-NNNk`); `audioDownload` is an audio-only format. For every HLS video
//! rendition a progressive twin is derived by substituting its `NNNk` into a
//! known MP4 URL, and kept when a HEAD request says it exists (yt-dlp does the
//! same; this is URL discovery, not link validation). A talk with no formats
//! of its own but an `external` player (the video website code, or a URI) is handed to
//! the registry through `scrape::delegate`.
//!
//! # What you get
//!
//! Title, `uploader` (presenter), thumbnail (query string removed),
//! description, `duration`, `view_count`, `upload_date` (`publishedAt`) and the
//! formats above.
//!
//! # Failures
//!
//! `Unable to extract next.js data`, `Unable to find the talk data in the
//! page`, `Unable to extract the talk id`, `Unable to extract title`, and
//! `No video formats found` when the talk has neither formats nor an external
//! player. The video website's page layout (`videoData`) is what to check when it breaks.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::Fetcher;
use crate::model::{Extracted, Format, NO_CODEC};
use crate::scrape::{
    finish, format_from_url, get_text, json_get, new_info, parse_json, str_at, u64_at, url_or_none,
};
use crate::url::Url;
use crate::util::{parse_duration, unified_date};
use serde_json::Value;

/// The video website extractor. See the [module documentation](self).
pub struct Ted;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Ted = Ted;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "TedTalk";

/// The talk slug (`display_id`) for talk URLs, with the optional
/// `/lang/CODE` part skipped; embed URLs and other hosts have none.
///
/// # Examples
///
/// ```
/// use telluride::extractor::ted::talk_slug;
/// use telluride::url::Url;
///
/// let url = Url::parse("https://www.ted.com/talks/candace_parker_how_to_break_down_barriers").unwrap();
/// assert_eq!(talk_slug(&url).as_deref(), Some("candace_parker_how_to_break_down_barriers"));
///
/// let lang = Url::parse("https://www.ted.com/talks/lang/es/some_talk").unwrap();
/// assert_eq!(talk_slug(&lang).as_deref(), Some("some_talk"));
///
/// assert_eq!(talk_slug(&Url::parse("https://embed.ted.com/talks/some_talk").unwrap()), None);
/// ```
pub fn talk_slug(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://www\.ted\.com/talks(?:/lang/[^/#?]+)?/([\w-]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// True for `embed.ted.com` and `embed-ssl.ted.com` URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::ted::is_embed;
/// use telluride::url::Url;
///
/// assert!(is_embed(&Url::parse("https://embed.ted.com/talks/some_talk").unwrap()));
/// assert!(!is_embed(&Url::parse("https://www.ted.com/talks/some_talk").unwrap()));
/// ```
pub fn is_embed(url: &Url) -> bool {
    crate::re!(r"^https?://embed(?:-ssl)?\.ted\.com/").is_match(&url.to_string())
}

/// The `__NEXT_DATA__` JSON of a Next.js page; `None` when the script is
/// missing or does not hold valid JSON.
///
/// # Examples
///
/// ```
/// use telluride::extractor::ted::next_data;
///
/// let page = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"n":1}}</script>"#;
/// assert_eq!(next_data(page).unwrap()["props"]["n"], 1);
/// assert!(next_data("<html></html>").is_none());
/// ```
pub fn next_data(page: &str) -> Option<Value> {
    let c = crate::re!(r#"<script[^>]+id=['"]__NEXT_DATA__['"][^>]*>([^<]+)</script>"#).captures(page)?;
    parse_json(&c[1]).ok()
}

/// HLS renditions and progressive `h264` MP4s of the player resources.
fn formats_of(fetcher: &dyn Fetcher, player: &Value) -> Vec<Format> {
    let mut out = Vec::new();
    let Some(resources) = player.get("resources").and_then(Value::as_object) else {
        return out;
    };
    if let Some(stream) = str_at(&Value::Object(resources.clone()), &["hls", "stream"]).and_then(|u| url_or_none(&u)) {
        out.extend(crate::scrape::hls_formats(fetcher, &stream, "hls", false));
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

/// yt-dlp derives a progressive twin of every HLS video rendition: the
/// `NNNk` in the rendition URL replaces the one in the known MP4 URL, and the
/// result is kept when a HEAD request says it exists.
fn add_http_bitrates(fetcher: &dyn Fetcher, formats: &mut Vec<Format>) {
    let Some(http_url) = formats
        .iter()
        .filter(|f| f.format_id.starts_with("h264-"))
        .map(|f| f.url.clone())
        .rfind(|u| crate::re!(r"\d+k").is_match(u))
    else {
        return;
    };
    let hls: Vec<Format> = formats
        .iter()
        .filter(|f| f.protocol.as_deref() == Some("m3u8_native") && f.has_video())
        .cloned()
        .collect();
    for rendition in hls {
        let Some(bitrate) = crate::re!(r"(\d+k)").captures(&rendition.url).map(|c| c[1].to_string()) else {
            continue;
        };
        let url = crate::re!(r"\d+k").replace(&http_url, bitrate.as_str()).into_owned();
        let mut head = crate::http::Request::get(&url);
        head.method = crate::http::Method::Head;
        if !fetcher.fetch(&head).is_ok_and(|r| r.status < 400) {
            continue;
        }
        let mut twin = rendition;
        twin.format_id = twin.format_id.replacen("hls", "http", 1);
        twin.url = url;
        twin.protocol = Some("https".into());
        twin.ext = "mp4".into();
        if twin.acodec == NO_CODEC {
            twin.acodec = "unknown".into();
        }
        formats.push(twin);
    }
}

/// One talk page: next.js data, formats, and the external-player delegation.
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
    let mut formats = formats_of(ctx.fetcher, &player);
    if let Some(audio) = str_at(talk, &["audioDownload"]) {
        let mut f = format_from_url("audio", &audio);
        f.vcodec = NO_CODEC.into();
        formats.push(f);
    }
    add_http_bitrates(ctx.fetcher, &mut formats);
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
