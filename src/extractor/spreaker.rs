//! The podcast website episodes and shows on `spreaker.com` and `api.spreaker.com`.
//!
//! Ported from yt-dlp's `spreaker.py` (`SpreakerIE`, `SpreakerShowIE`; see
//! `docs/PORTED.tsv`). User and search listings are not ported.
//!
//! # URLs handled
//!
//! [`classify`] returns a [`Target`]:
//!
//! - episodes: `https://www.spreaker.com/episode/TITLE--ID` (the id is the
//!   trailing digits), `https://api.spreaker.com/episode/ID`,
//!   `/download/episode/ID`, `/v2/episodes/ID`;
//! - shows: `https://www.spreaker.com/podcast/NAME--ID`,
//!   `https://api.spreaker.com/show/ID`,
//!   `https://www.spreaker.com/show/ID/episodes/feed`.
//!
//! A `key` query parameter (private episodes and shows) is carried to the
//! API.
//!
//! # How extraction works
//!
//! - Episode: `GET https://api.spreaker.com/v2/episodes/ID[?key=K]`; the
//!   record's `download_url` is the MP3 (one audio-only `mp3` format).
//! - Show: pages of `https://api.spreaker.com/show/ID/episodes?page=N&max_per_page=100`
//!   are read until `last_page`, an empty page or `Context::max_entries`;
//!   at most 50 pages. Episodes without a title or download URL are skipped.
//!
//! # What you get
//!
//! Episode: title, description, `upload_date` (`published_at`), `uploader`
//! (author's full name), `duration` (milliseconds converted to seconds,
//! `duration` or `length`), `view_count`, thumbnail. Show: a playlist whose
//! title is the show id (the API's page does not give a name here) and whose
//! entries link to the episodes' site URLs.
//!
//! # Failures
//!
//! `Unable to find the episode in the API answer` (private, removed or
//! wrong key), `Unable to extract title`, `Unable to extract the download
//! url`, and API HTTP errors.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Entry, Extracted, NO_CODEC, Playlist};
use crate::scrape::{f64_at, finish, format_from_url, get_json, json_get, new_info, str_at, u64_at, url_or_none};
use crate::url::Url;
use crate::util::unified_date;
use serde_json::Value;

/// The podcast website extractor. See the [module documentation](self).
pub struct Spreaker;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Spreaker = Spreaker;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Spreaker";
/// A show's feed is cut after this many pages of 100 episodes.
const MAX_PAGES: usize = 50;

/// What a podcast website URL names, as decided by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// An episode: its numeric id, plus the `key` query value of private episodes.
    Episode(String, Option<String>),
    /// A show: its numeric id, plus the `key` query value of private shows.
    Show(String, Option<String>),
}

/// Classifies `url` with yt-dlp's `_VALID_URL`s of both extractors (episodes
/// first). `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::spreaker::{classify, Target};
/// use telluride::url::Url;
///
/// let ep = Url::parse("https://www.spreaker.com/episode/the-title--12345678").unwrap();
/// assert_eq!(classify(&ep), Some(Target::Episode("12345678".into(), None)));
///
/// let private = Url::parse("https://api.spreaker.com/v2/episodes/42?key=abc").unwrap();
/// assert_eq!(classify(&private), Some(Target::Episode("42".into(), Some("abc".into()))));
///
/// let show = Url::parse("https://www.spreaker.com/podcast/some-show--987").unwrap();
/// assert_eq!(classify(&show), Some(Target::Show("987".into(), None)));
///
/// assert_eq!(classify(&Url::parse("https://www.spreaker.com/user/x").unwrap()), None);
/// ```
pub fn classify(url: &Url) -> Option<Target> {
    let s = url.to_string();
    let key = url.query_param("key");
    for re in [
        crate::re!(r"^https?://api\.spreaker\.com/(?:(?:download/)?episode|v2/episodes)/(\d+)"),
        crate::re!(r"^https?://(?:www\.)?spreaker\.com/episode/[^#?/]*?(\d+)/?(?:[?#]|$)"),
    ] {
        if let Some(c) = re.captures(&s) {
            return Some(Target::Episode(c[1].to_string(), key));
        }
    }
    for re in [
        crate::re!(r"^https?://api\.spreaker\.com/show/(\d+)"),
        crate::re!(r"^https?://(?:www\.)?spreaker\.com/podcast/[\w-]+--(\d+)"),
        crate::re!(r"^https?://(?:www\.)?spreaker\.com/show/(\d+)/episodes/feed"),
    ] {
        if let Some(c) = re.captures(&s) {
            return Some(Target::Show(c[1].to_string(), key));
        }
    }
    None
}

/// An episode record as an [`Info`](crate::model::Info) (not yet sorted or checked for formats).
fn episode_info(data: &Value, episode_id: Option<&str>) -> Result<crate::model::Info> {
    let title = str_at(data, &["title"]).ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
    let download = str_at(data, &["download_url"]).and_then(|u| url_or_none(&u)).ok_or_else(|| Error::extractor(KEY, "Unable to extract the download url"))?;
    let id = episode_id
        .map(str::to_string)
        .or_else(|| json_get(data, &["episode_id"]).map(|v| v.to_string().trim_matches('"').to_string()))
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract the episode id"))?;
    let page = str_at(data, &["site_url"]).unwrap_or_else(|| format!("https://www.spreaker.com/episode/{id}"));
    let mut f = format_from_url("mp3", &download);
    f.ext = "mp3".into();
    f.vcodec = NO_CODEC.into();
    f.acodec = "mp3".into();
    let mut info = new_info("Spreaker", KEY, &id, &title, &page);
    info.formats = vec![f];
    info.description = str_at(data, &["description"]);
    info.upload_date = str_at(data, &["published_at"]).and_then(|d| unified_date(&d));
    info.uploader = str_at(data, &["author", "fullname"]);
    let ms = |k: &str| f64_at(data, &[k]).filter(|d| *d > 0.0).map(|d| (d / 1000.0) as u64);
    info.duration = ms("duration").or_else(|| ms("length"));
    info.view_count = u64_at(data, &["plays_count"]).or_else(|| u64_at(data, &["stats", "plays"]));
    info.thumbnail = ["image_original_url", "image_medium_url", "image_url"].iter().find_map(|k| str_at(data, &[k])).and_then(|u| url_or_none(&u));
    Ok(info)
}

/// A show as a playlist: pages of 100 episodes until the end or `max_entries`.
fn extract_show(ctx: &Context<'_>, show_id: &str, key: Option<&str>) -> Result<Extracted> {
    let mut entries = Vec::new();
    for page in 1..=MAX_PAGES {
        let mut url = format!("https://api.spreaker.com/show/{show_id}/episodes?page={page}&max_per_page=100");
        if let Some(k) = key {
            url.push_str(&format!("&key={}", crate::url::percent_encode(k)));
        }
        let answer = get_json(ctx.fetcher, &Request::get(url))?;
        let Some(pager) = json_get(&answer, &["response", "pager"]).filter(|p| p.is_object()) else { break };
        let Some(results) = pager.get("results").and_then(Value::as_array).filter(|r| !r.is_empty()) else { break };
        for r in results.iter().filter(|r| r.is_object()) {
            let Ok(info) = episode_info(r, None) else { continue };
            entries.push(Entry {
                id: info.id,
                title: info.title,
                webpage_url: info.webpage_url.clone(),
                url: info.webpage_url,
                duration: info.duration,
                upload_date: info.upload_date,
                ..Entry::default()
            });
        }
        if entries.len() >= ctx.max_entries || u64_at(pager, &["last_page"]) == Some(page as u64) {
            break;
        }
    }
    entries.truncate(ctx.max_entries);
    Ok(Extracted::Playlist(Playlist { kind: "playlist".into(), title: show_id.to_string(), extractor: KEY.into(), entries }))
}

impl Extractor for Spreaker {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Target::Episode(id, key) => {
                let mut api = format!("https://api.spreaker.com/v2/episodes/{id}");
                if let Some(k) = key {
                    api.push_str(&format!("?key={}", crate::url::percent_encode(&k)));
                }
                let answer = get_json(ctx.fetcher, &Request::get(api))?;
                let data = json_get(&answer, &["response", "episode"]).filter(|e| e.is_object()).ok_or_else(|| Error::extractor(KEY, "Unable to find the episode in the API answer"))?;
                finish(KEY, episode_info(data, Some(&id))?)
            }
            Target::Show(id, key) => extract_show(ctx, &id, key.as_deref()),
        }
    }
}
