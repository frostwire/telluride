//! Audius tracks, playlists/albums and profiles (`audius.co/...`), ported from
//! yt-dlp's `audius.py`. Audius is a decentralised network: `api.audius.co`
//! lists the API hosts, `resolve` turns a page URL into a track or playlist
//! and `tracks/ID/stream` redirects to the MP3. The `audius:ID` pseudo-URL is
//! not ported; playlist and profile entries use the tracks' page URLs.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Request};
use crate::model::{Entry, Extracted, NO_CODEC, Playlist};
use crate::scrape::{finish, format_from_url, get_json, json_get, new_info, str_at, u64_at, url_or_none};
use crate::url::{percent_decode, percent_encode, Url};
use serde_json::Value;

/// Audius page URLs.
pub struct Audius;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Audius = Audius;

const KEY: &str = "Audius";

/// What an Audius URL names.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// `audius.co/USER/TRACK`
    Track(String),
    /// `audius.co/USER/album/NAME` or `/playlist/NAME`
    Playlist(String),
    /// `audius.co/USER`
    Profile(String),
}

/// Classifies `url` with yt-dlp's three `_VALID_URL`s (lookaheads spelled out).
pub fn classify(url: &Url) -> Option<Target> {
    if !matches!(url.scheme.as_str(), "http" | "https") || url.bare_host() != "audius.co" {
        return None;
    }
    let path = url.path.strip_prefix('/')?;
    if crate::re!(r"^[\w\d-]+/(?:album|playlist)/\S+").is_match(path) {
        return Some(Target::Playlist(url.to_string()));
    }
    if crate::re!(r"^[\w\d-]+/\S+").is_match(path) {
        return Some(Target::Track(url.to_string()));
    }
    crate::re!(r"^[^/]+/?$").is_match(path).then(|| Target::Profile(path.trim_end_matches('/').to_string()))
}

/// yt-dlp's `_prepare_url`: Chrome turns Audius' backslashes into slashes,
/// which the API cannot resolve, so slashes inside the title (the part of the
/// URL after the user, or after `album/`/`playlist/`) become `%5C`.
pub fn prepare_url(url: &str, title: &str) -> String {
    let url = percent_decode(url);
    let title = percent_decode(title);
    if title.contains('/') || title.contains("%2F") {
        let fixed = title.replace('/', "%5C").replace("%2F", "%5C");
        return url.replace(&title, &fixed);
    }
    url
}

fn title_of(url: &str) -> String {
    let rest = crate::re!(r"^https?://(?:www\.)?audius\.co/[\w\d-]+/(\S+)$").captures(url).map_or("", |c| c.get(1).map_or("", |m| m.as_str()));
    match crate::re!(r"^(?:album|playlist)/(\S+)$").captures(rest) {
        Some(c) => c[1].to_string(),
        None => rest.to_string(),
    }
}

fn api_base(fetcher: &dyn Fetcher) -> Result<String> {
    let hosts = get_json(fetcher, &Request::get("https://api.audius.co/"))?;
    json_get(&hosts, &["data", "0"])
        .and_then(Value::as_str)
        .and_then(url_or_none)
        .map(|h| h.trim_end_matches('/').to_string())
        .ok_or_else(|| Error::extractor(KEY, "Unable to get available API hosts"))
}

fn api(ctx: &Context<'_>, base: &str, path: &str) -> Result<Value> {
    let answer = get_json(ctx.fetcher, &Request::get(format!("{base}/v1{path}")))?;
    if let Some(data) = answer.get("data") {
        return Ok(data.clone());
    }
    match str_at(&answer, &["message"]) {
        Some(m) => Err(Error::extractor(KEY, format!("API error: {m}"))),
        None => Err(Error::extractor(KEY, "Unexpected API response")),
    }
}

fn resolve(ctx: &Context<'_>, base: &str, url: &str) -> Result<Value> {
    api(ctx, base, &format!("/resolve?url={}", percent_encode(&prepare_url(url, &title_of(url)))))
}

fn entries_of(tracks: &Value, max: usize) -> Result<Vec<Entry>> {
    let list = tracks.as_array().ok_or_else(|| Error::extractor(KEY, "Unexpected API response"))?;
    list.iter()
        .take(max)
        .map(|t| {
            let id = str_at(t, &["id"]).ok_or_else(|| Error::extractor(KEY, "Unable to get track ID from playlist"))?;
            let url = str_at(t, &["permalink"])
                .map_or_else(|| format!("https://audius.co/{id}"), |p| format!("https://audius.co{p}"));
            Ok(Entry { id, title: str_at(t, &["title"]).unwrap_or_default(), webpage_url: url.clone(), url, ..Entry::default() })
        })
        .collect()
}

fn extract_track(ctx: &Context<'_>, base: &str, url: &str) -> Result<Extracted> {
    let data = resolve(ctx, base, url)?;
    if !data.is_object() {
        return Err(Error::extractor(KEY, "Unexpected API response"));
    }
    let id = str_at(&data, &["id"]).ok_or_else(|| Error::extractor(KEY, "Unable to get ID of the track"))?;
    let title = str_at(&data, &["title"]).ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
    let mut f = format_from_url("0", &format!("{base}/v1/tracks/{id}/stream"));
    f.ext = "mp3".into();
    f.vcodec = NO_CODEC.into();
    let mut info = new_info("audius", KEY, &id, &title, url);
    info.formats = vec![f];
    info.description = str_at(&data, &["description"]);
    info.duration = u64_at(&data, &["duration"]);
    info.uploader = str_at(&data, &["user", "name"]);
    info.view_count = u64_at(&data, &["play_count"]);
    info.thumbnail = ["1000x1000", "480x480", "150x150"]
        .iter()
        .find_map(|k| str_at(&data, &["artwork", k]))
        .and_then(|t| url_or_none(&t));
    finish(KEY, info)
}

fn extract_playlist(ctx: &Context<'_>, base: &str, url: &str) -> Result<Extracted> {
    let data = resolve(ctx, base, url)?;
    let first = data.as_array().filter(|a| a.len() == 1).and_then(|a| a.first()).filter(|p| p.is_object());
    let playlist = first.ok_or_else(|| Error::extractor(KEY, "Unexpected API response"))?;
    let id = str_at(playlist, &["id"]).ok_or_else(|| Error::extractor(KEY, "Unable to get playlist ID"))?;
    let tracks = api(ctx, base, &format!("/playlists/{id}/tracks"))?;
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: str_at(playlist, &["playlist_name"]).unwrap_or_else(|| id.clone()),
        extractor: KEY.into(),
        entries: entries_of(&tracks, ctx.max_entries)?,
    }))
}

fn extract_profile(ctx: &Context<'_>, base: &str, handle: &str) -> Result<Extracted> {
    let profile = api(ctx, base, &format!("/full/users/handle/{handle}"))
        .map_err(|e| Error::extractor(KEY, format!("Could not download profile info; {e}")))?;
    json_get(&profile, &["0"]).filter(|u| u.is_object()).ok_or_else(|| Error::extractor(KEY, "Could not download profile info; unexpected API response"))?;
    let tracks = api(ctx, base, &format!("/full/users/handle/{handle}/tracks"))?;
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: handle.to_string(),
        extractor: KEY.into(),
        entries: entries_of(&tracks, ctx.max_entries)?,
    }))
}

impl Extractor for Audius {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let target = classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let base = api_base(ctx.fetcher)?;
        match target {
            Target::Track(u) => extract_track(ctx, &base, &u),
            Target::Playlist(u) => extract_playlist(ctx, &base, &u),
            Target::Profile(h) => extract_profile(ctx, &base, &h),
        }
    }
}
