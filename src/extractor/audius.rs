//! The music website tracks, playlists/albums and artist profiles on `audius.co`.
//!
//! Ported from yt-dlp's `audius.py` (`AudiusIE`, `AudiusPlaylistIE`,
//! `AudiusProfileIE`; see `docs/PORTED.tsv`). The `audius:ID` pseudo-URL is
//! not ported: playlist and profile entries carry the tracks' page URLs.
//!
//! # URLs handled
//!
//! [`classify`] decides (path after `https://audius.co/`, with or without
//! `www.`):
//!
//! - `USER/album/NAME` or `USER/playlist/NAME`: [`Target::Playlist`]
//! - `USER/TRACK`: [`Target::Track`], e.g.
//!   `https://audius.co/pzl/the-cubes-a-theory-of-everything`
//! - `USER` alone: [`Target::Profile`]
//!
//! The playlist shape is tested first so `album/...` is not mistaken for a
//! track.
//!
//! # How extraction works
//!
//! The music website is decentralised, so every request starts with
//! `GET https://api.audius.co/`, which lists API hosts. yt-dlp picks one at
//! random; we try the first three in order, moving on only when a host itself is down
//! (no connection or a 5xx). Then, against that host's `/v1`:
//!
//! - tracks and playlists: `resolve?url=PAGE_URL` (after [`prepare_url`]) maps
//!   the page URL to the record; a track streams from
//!   `/v1/tracks/ID/stream`, a playlist adds `/v1/playlists/ID/tracks`;
//! - profiles: `/v1/full/users/handle/HANDLE` (existence check) and
//!   `.../tracks`.
//!
//! No result is cached between extractions.
//!
//! # What you get
//!
//! - Track: one audio-only `mp3` format (the redirecting stream URL), title,
//!   description, `uploader` (artist name), `duration`, `view_count` (play
//!   count) and the largest available artwork as thumbnail.
//! - Playlist/profile: a playlist of at most `Context::max_entries` entries
//!   (id, title, page URL).
//!
//! # Failures
//!
//! `Unable to get available API hosts` when the host list is empty or
//! unreachable; `API error: MESSAGE` when the API answers with a message and
//! no data; `Unexpected API response` for any shape this code does not
//! expect (for example a resolve that returns a track where a playlist was
//! expected, or a non-single-element playlist array); `Could not download
//! profile info` for unknown handles. If the site changes, compare the API
//! paths above first.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Request};
use crate::model::{Entry, Extracted, NO_CODEC, Playlist};
use crate::scrape::{finish, format_from_url, get_json, json_get, new_info, str_at, u64_at, url_or_none};
use crate::url::{percent_decode, percent_encode, Url};
use serde_json::Value;

/// The music website extractor. See the [module documentation](self).
pub struct Audius;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Audius = Audius;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Audius";

/// What a music website URL names, as decided by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A track page, `audius.co/USER/TRACK`; carries the full page URL.
    Track(String),
    /// An album or playlist page, `audius.co/USER/album/NAME` or
    /// `.../playlist/NAME`; carries the full page URL.
    Playlist(String),
    /// An artist profile, `audius.co/USER`; carries the handle without slashes.
    Profile(String),
}

/// Classifies `url` with yt-dlp's three `_VALID_URL`s (lookaheads spelled out):
/// playlists first, then tracks, then bare profile handles. `None` for other
/// hosts, non-http(s) schemes and the empty path.
///
/// # Examples
///
/// ```
/// use telluride::extractor::audius::{classify, Target};
/// use telluride::url::Url;
///
/// let track = Url::parse("https://audius.co/pzl/the-cubes-a-theory-of-everything").unwrap();
/// assert!(matches!(classify(&track), Some(Target::Track(_))));
///
/// let album = Url::parse("https://audius.co/pzl/album/some-album").unwrap();
/// assert!(matches!(classify(&album), Some(Target::Playlist(_))));
///
/// let profile = Url::parse("https://audius.co/pzl/").unwrap();
/// assert_eq!(classify(&profile), Some(Target::Profile("pzl".into())));
///
/// assert_eq!(classify(&Url::parse("https://example.com/a/b").unwrap()), None);
/// ```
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

/// yt-dlp's `_prepare_url`: Chrome turns the music website's backslashes into slashes,
/// which the API cannot resolve, so slashes inside the title (the part of the
/// URL after the user, or after `album/`/`playlist/`) become `%5C`. Both
/// arguments are percent-decoded first; a title without a slash returns the
/// decoded URL unchanged.
///
/// # Examples
///
/// ```
/// use telluride::extractor::audius::prepare_url;
///
/// assert_eq!(
///     prepare_url("https://audius.co/user/a%2Fb", "a%2Fb"),
///     "https://audius.co/user/a%5Cb"
/// );
/// assert_eq!(
///     prepare_url("https://audius.co/user/plain", "plain"),
///     "https://audius.co/user/plain"
/// );
/// ```
pub fn prepare_url(url: &str, title: &str) -> String {
    let url = percent_decode(url);
    let title = percent_decode(title);
    if title.contains('/') || title.contains("%2F") {
        let fixed = title.replace('/', "%5C").replace("%2F", "%5C");
        return url.replace(&title, &fixed);
    }
    url
}

/// The title part of a track or playlist URL (what `prepare_url` may need to repair).
fn title_of(url: &str) -> String {
    let rest = crate::re!(r"^https?://(?:www\.)?audius\.co/[\w\d-]+/(\S+)$").captures(url).map_or("", |c| c.get(1).map_or("", |m| m.as_str()));
    match crate::re!(r"^(?:album|playlist)/(\S+)$").captures(rest) {
        Some(c) => c[1].to_string(),
        None => rest.to_string(),
    }
}

/// The API hosts from the network directory, in the order it lists them (at most
/// [`MAX_HOSTS`]). yt-dlp picks one at random; we try them in order so one dead host does not
/// break every the music website link.
fn api_bases(fetcher: &dyn Fetcher) -> Result<Vec<String>> {
    let hosts = get_json(fetcher, &Request::get("https://api.audius.co/"))?;
    let bases: Vec<String> = json_get(&hosts, &["data"])
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .filter_map(url_or_none)
                .map(|h| h.trim_end_matches('/').to_string())
                .take(MAX_HOSTS)
                .collect()
        })
        .unwrap_or_default();
    if bases.is_empty() {
        return Err(Error::extractor(KEY, "Unable to get available API hosts"));
    }
    Ok(bases)
}

/// How many API hosts one extraction may try before giving up.
const MAX_HOSTS: usize = 3;

/// True for a failure of the host itself (no connection, a 5xx), as opposed to an answer about
/// the track: only the first kind is worth retrying on another host.
fn host_is_down(e: &Error) -> bool {
    matches!(e, Error::Network(_)) || matches!(e, Error::Http { status, .. } if *status >= 500)
}

/// GET `{base}/v1{path}` and unwrap the `data` envelope, or turn `message` into an error.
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
        let mut last = None;
        for base in api_bases(ctx.fetcher)? {
            let result = match &target {
                Target::Track(u) => extract_track(ctx, &base, u),
                Target::Playlist(u) => extract_playlist(ctx, &base, u),
                Target::Profile(h) => extract_profile(ctx, &base, h),
            };
            match result {
                Err(e) if host_is_down(&e) => last = Some(e),
                other => return other,
            }
        }
        Err(last.unwrap_or_else(|| Error::extractor(KEY, "Unable to get available API hosts")))
    }
}
