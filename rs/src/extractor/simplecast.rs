//! Simplecast episodes (`api.simplecast.com/episodes/UUID`,
//! `player.simplecast.com/UUID`), ported from yt-dlp's `simplecast.py`
//! (`SimplecastIE`). The API names the audio file; analytics redirect
//! prefixes are stripped from it. Podcast and episode pages on
//! `*.simplecast.com` are not ported.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Extracted, NO_CODEC};
use crate::scrape::{clean_podcast_url, finish, format_from_url, get_json, new_info, str_at, u64_at, url_or_none};
use crate::url::Url;
use crate::util::unified_date;

/// Simplecast episode API and player URLs.
pub struct Simplecast;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Simplecast = Simplecast;

const KEY: &str = "simplecast";

/// The episode UUID, per yt-dlp's `_VALID_URL`.
pub fn episode_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:api\.simplecast\.com/episodes|player\.simplecast\.com)/([\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12})")
        .captures(&s)
        .map(|c| c[1].to_string())
}

impl Extractor for Simplecast {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        episode_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = episode_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let ep = get_json(ctx.fetcher, &Request::get(format!("https://api.simplecast.com/episodes/{id}")))?;
        let title = str_at(&ep, &["title"]).map(|t| t.trim().to_string()).ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let audio = str_at(&ep, &["audio_file", "url"])
            .or_else(|| str_at(&ep, &["audio_file_url"]))
            .or_else(|| str_at(&ep, &["enclosure_url"]))
            .map(|u| clean_podcast_url(&u))
            .and_then(|u| url_or_none(&u))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract the audio url"))?;
        let mut f = format_from_url("0", &audio);
        f.vcodec = NO_CODEC.into();
        f.filesize = u64_at(&ep, &["audio_file", "size"]).or_else(|| u64_at(&ep, &["audio_file_size"]));
        let page = str_at(&ep, &["episode_url"]).unwrap_or_else(|| url.to_string());
        let mut info = new_info("simplecast", KEY, &id, &title, &page);
        info.formats = vec![f];
        info.description = str_at(&ep, &["description"]).map(|d| d.trim().to_string());
        info.duration = u64_at(&ep, &["duration"]);
        info.upload_date = str_at(&ep, &["published_at"]).and_then(|d| unified_date(&d));
        info.thumbnail = str_at(&ep, &["image_url"]);
        info.uploader = str_at(&ep, &["podcast", "title"]);
        finish(KEY, info)
    }
}
