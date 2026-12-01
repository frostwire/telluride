//! Audioboom posts (`audioboom.com/posts/ID`, `/boos/ID`), ported from
//! yt-dlp's `audioboom.py`. The page embeds the player's props as JSON
//! (`V5DetailPagePlayer`); the Open Graph audio tag is the fallback.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Request};
use crate::model::{Extracted, NO_CODEC};
use crate::scrape::{clean_html, f64_at, finish, format_from_url, json_get, new_info, search_json, str_at, url_or_none};
use crate::url::Url;
use crate::util::html_unescape;

/// Audioboom post URLs.
pub struct Audioboom;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Audioboom = Audioboom;

const KEY: &str = "AudioBoom";

/// The numeric post id, per yt-dlp's `_VALID_URL`.
pub fn post_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:www\.)?audioboom\.com/(?:boos|posts)/([0-9]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

impl Extractor for Audioboom {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        post_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = post_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let page_url = format!("https://audioboom.com/posts/{id}");
        let page = get_ok(ctx.fetcher, &Request::get(&page_url))?.text();
        // The props are an HTML-escaped JSON attribute.
        let unescaped = html_unescape(&page);
        let store = search_json(&unescaped, crate::re!(r#"data-react-class="V5DetailPagePlayer"\s*data-react-props=["']"#));
        let clip = store.as_ref().and_then(|s| json_get(s, &["clips", "0"])).filter(|c| c.is_object());
        let meta = |names: &[&str]| html::meta_content(&page, names);
        let audio = clip
            .and_then(|c| str_at(c, &["clipURLPriorToLoading"]))
            .or_else(|| meta(&["og:audio"]))
            .and_then(|u| url_or_none(&u))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract the audio url"))?;
        let title = clip
            .and_then(|c| str_at(c, &["title"]))
            .or_else(|| meta(&["og:title", "og:audio:title", "audio_title"]))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut f = format_from_url("0", &audio);
        f.vcodec = NO_CODEC.into();
        let mut info = new_info("AudioBoom", KEY, &id, &title, &page_url);
        info.formats = vec![f];
        info.description = clip
            .and_then(|c| str_at(c, &["description"]))
            .or_else(|| clip.and_then(|c| str_at(c, &["formattedDescription"])).map(|d| clean_html(&d)))
            .or_else(|| meta(&["og:description"]));
        info.duration = clip
            .and_then(|c| f64_at(c, &["duration"]))
            .or_else(|| meta(&["weibo:audio:duration"]).and_then(|d| d.trim().parse().ok()))
            .map(|d| d as u64);
        info.uploader = clip
            .and_then(|c| str_at(c, &["author"]))
            .or_else(|| meta(&["og:audio:artist", "twitter:audio:artist_name", "audio_artist"]));
        finish(KEY, info)
    }
}
