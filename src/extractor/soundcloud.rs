//! SoundCloud tracks and sets (`soundcloud.com/USER/TRACK`, `/USER/sets/SET`),
//! ported from yt-dlp's `soundcloud.py` (`SoundcloudIE`, `SoundcloudSetIE`).
//! The API needs a public `client_id` that the site's own JavaScript carries;
//! it is scraped on every extraction. Each transcoding is resolved to its
//! stream URL (HLS playlists today, progressive MP3 for some tracks). User
//! pages, likes, reposts and stations are not ported; DRM (`ctr-`/`cbc-`)
//! transcodings are skipped.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Fetcher, Request};
use crate::model::{Entry, Extracted, Format, Playlist, NO_CODEC};
use crate::scrape::{
    f64_at, finish, json_get, json_with_status, new_info, str_at, u64_at, url_or_none,
};
use crate::url::{percent_encode, Url};
use crate::util::unified_date;
use serde_json::Value;

/// SoundCloud track and set URLs.
pub struct SoundCloud;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: SoundCloud = SoundCloud;

const KEY: &str = "Soundcloud";
const API: &str = "https://api-v2.soundcloud.com/";
const BASE: &str = "https://soundcloud.com/";
/// Formats yt-dlp requests by default (`protocol_preset`).
const DEFAULT_FORMATS: [&str; 6] = ["http_aac", "hls_aac", "http_opus", "hls_opus", "http_mp3", "hls_mp3"];

/// What a SoundCloud URL names.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// `uploader/title[/secret token]`
    Track { path: String, token: Option<String> },
    /// `api(-v2).soundcloud.com/tracks/ID[?secret_token=...]`
    TrackId { id: String, token: Option<String> },
    /// `uploader/sets/slug[/secret token]`
    Set { path: String, token: Option<String> },
    /// `uploader` or `uploader/tracks|albums|sets|reposts|likes|spotlight|comments`
    User { user: String, resource: String },
}

/// Classifies `url` with yt-dlp's two `_VALID_URL`s (lookaheads spelled out).
pub fn classify(url: &Url) -> Option<Target> {
    let s = url.to_string();
    if let Some(c) = crate::re!(r"^https?://api(?:-v2)?\.soundcloud\.com/tracks/(?:soundcloud%3Atracks%3A)?(\d+)(?:/?\?secret_token=([^&]+))?").captures(&s) {
        return Some(Target::TrackId { id: c[1].to_string(), token: c.get(2).map(|m| m.as_str().to_string()) });
    }
    if let Some(c) = crate::re!(r"^https?://(?:(?:www|m)\.)?soundcloud\.com/([\w\d-]+)/sets/([:\w\d-]+)(?:/([^?/]+))?").captures(&s) {
        let token = c.get(3).map(|m| m.as_str().to_string());
        let mut path = format!("{}/sets/{}", &c[1], &c[2]);
        if let Some(t) = &token {
            path.push('/');
            path.push_str(t);
        }
        return Some(Target::Set { path, token });
    }
    if let Some(c) = crate::re!(r"^https?://(?:(?:www|m)\.)?soundcloud\.com/([^/]+)(?:/(tracks|albums|sets|reposts|likes|spotlight|comments))?/?(?:[?#].*)?$").captures(&s) {
        let resource = c.get(2).map_or("all", |m| m.as_str()).to_string();
        return Some(Target::User { user: c[1].to_string(), resource });
    }
    let host_path = crate::re!(r"^https?://(?:www\.|m\.)?soundcloud\.com/(.*)$").captures(&s)?;
    let rest = &host_path[1];
    if rest.starts_with("stations/track") {
        return None;
    }
    let c = crate::re!(r"^([\w\d-]+)/([\w\d-]+)(?:/([^?]+?))?(?:[?].*)?$").captures(rest)?;
    let title = &c[2];
    let reserved = crate::re!(r"^(?:tracks|albums|sets|reposts|likes|spotlight|comments)$");
    let after_user = &rest[c[1].len() + 1..];
    let reserved_path = crate::re!(r"^(?:tracks|albums|sets(?:/.+?)?|reposts|likes|spotlight|comments)/?(?:$|[?#])");
    if reserved_path.is_match(after_user) || reserved.is_match(title) {
        return None;
    }
    let token = c.get(3).map(|m| m.as_str().to_string());
    if token.as_deref().is_some_and(|t| crate::re!(r"^(?:albums|sets|recommended)").is_match(t)) {
        return None;
    }
    let path = match &token {
        Some(t) => format!("{}/{title}/{t}", &c[1]),
        None => format!("{}/{title}", &c[1]),
    };
    Some(Target::Track { path, token })
}

/// The `client_id` the site's scripts carry: the first of its `<script src>`
/// files, last to first, that contains `client_id:"<32 chars>"`.
pub fn scrape_client_id(fetcher: &dyn Fetcher) -> Result<String> {
    let home = get_ok(fetcher, &Request::get(BASE))?.text();
    let srcs: Vec<String> = crate::re!(r#"<script[^>]+src="([^"]+)""#)
        .captures_iter(&home)
        .map(|c| c[1].to_string())
        .collect();
    for src in srcs.iter().rev() {
        let Ok(resp) = get_ok(fetcher, &Request::get(src)) else { continue };
        if let Some(c) = crate::re!(r#"client_id\s*:\s*"([0-9a-zA-Z]{32})""#).captures(&resp.text()) {
            return Ok(c[1].to_string());
        }
    }
    Err(Error::extractor(KEY, "Unable to extract client id"))
}

/// The `client_id` kept from an earlier run when the fetcher allows it: finding one costs the
/// home page and a 700 ms script on every query, and an id lives for weeks. A refused id is
/// replaced by [`Api::get`].
fn stored_client_id(fetcher: &dyn Fetcher) -> Result<String> {
    use crate::extractor::youtube::challenges::Cache;
    if fetcher.persist_cache() {
        if let Some(id) = Cache::system()
            .load("soundcloud", "client_id")
            .and_then(|v| v.as_str().map(str::to_string))
        {
            return Ok(id);
        }
    }
    fresh_client_id(fetcher)
}

/// Scrapes a new `client_id` and keeps it for the next run.
fn fresh_client_id(fetcher: &dyn Fetcher) -> Result<String> {
    use crate::extractor::youtube::challenges::Cache;
    let id = scrape_client_id(fetcher)?;
    if fetcher.persist_cache() {
        Cache::system().store("soundcloud", "client_id", &Value::String(id.clone()));
    }
    Ok(id)
}

/// A kept `client_id` plus retry-once-on-401/403 API access.
struct Api<'a> {
    fetcher: &'a dyn Fetcher,
    client_id: std::sync::Mutex<String>,
}

impl Api<'_> {
    fn client_id(&self) -> String {
        self.client_id.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Api<'_> {
    fn get(&self, url: &str, extra_query: &[(&str, &str)]) -> Result<Value> {
        for first in [true, false] {
            let mut full = url.to_string();
            let mut sep = if url.contains('?') { '&' } else { '?' };
            for (k, v) in extra_query {
                full.push_str(&format!("{sep}{k}={}", percent_encode(v)));
                sep = '&';
            }
            full.push_str(&format!("{sep}client_id={}", self.client_id()));
            let (status, body) = json_with_status(self.fetcher, &Request::get(&full))?;
            match (status, body) {
                (200..=299, Some(b)) => return Ok(b),
                (401 | 403, _) if first => {
                    let fresh = fresh_client_id(self.fetcher)?;
                    *self.client_id.lock().unwrap_or_else(|e| e.into_inner()) = fresh;
                }
                (200..=299, None) => return Err(Error::Parse("Unable to parse JSON response".into())),
                _ => return Err(Error::Http { status, url: url.to_string() }),
            }
        }
        Err(Error::extractor(KEY, "The API refused the client id"))
    }
}

fn transcoding_format(api: &Api<'_>, t: &Value, secret: Option<&str>, has_drm: &mut bool) -> Option<Format> {
    let format_url = url_or_none(&str_at(t, &["url"])?)?;
    let preset = str_at(t, &["preset"])?;
    let preset_base = preset.split('_').next().unwrap_or("").to_string();
    let mut protocol = str_at(t, &["format", "protocol"]).unwrap_or_else(|| "http".into());
    if protocol.starts_with("ctr-") || protocol.starts_with("cbc-") {
        *has_drm = true;
        return None;
    }
    if protocol == "progressive" {
        protocol = "http".into();
    }
    if protocol != "hls" && format_url.contains("/hls") {
        protocol = "hls".into();
    }
    if protocol == "encrypted-hls" || format_url.contains("/encrypted-hls") {
        protocol = "hls-aes".into();
    }
    let short = format!("{protocol}_{preset_base}");
    if preset_base == "abr" || !DEFAULT_FORMATS.contains(&short.as_str()) {
        return None;
    }
    let query: Vec<(&str, &str)> = secret.map(|s| ("secret_token", s)).into_iter().collect();
    let stream = api.get(&format_url, &query).ok()?;
    let stream_url = str_at(&stream, &["url"]).and_then(|u| url_or_none(&u))?;
    let mime = str_at(t, &["format", "mime_type"]).unwrap_or_default();
    let codec = crate::re!(r#"codecs="([^"]+)""#).captures(&mime).map(|c| c[1].to_string());
    let mut ext = match codec.as_deref().map(|c| &c[..c.len().min(4)]) {
        Some("mp4a") => "m4a".to_string(),
        Some("opus") => "opus".to_string(),
        _ => super::generic::ext_from_mime(&mime).unwrap_or("").to_string(),
    };
    if ext.is_empty() || ext == "m3u8" {
        ext = preset_base.clone();
    }
    let premium = str_at(t, &["quality"]).as_deref() == Some("hq");
    let abr: Option<f64> = crate::re!(r"(\d+)k$")
        .captures(&preset)
        .or_else(|| crate::re!(r"\.(\d+)\.(?:opus|mp3)[/?]").captures(&stream_url))
        .and_then(|c| c[1].parse().ok())
        .or(if premium && preset.contains("aac") { Some(256.0) } else { None });
    let preview = t.get("snipped").and_then(Value::as_bool) == Some(true)
        || format_url.contains("/preview/")
        || crate::re!(r"/(?:preview|playlist)/0/30/").is_match(&stream_url);
    let mut id = format!("{protocol}_{preset}");
    if preview {
        id.push_str("_preview");
    }
    let mut f = crate::scrape::format_from_url(&id, &stream_url);
    f.ext = ext;
    f.vcodec = NO_CODEC.into();
    if let Some(c) = codec {
        f.acodec = c;
    }
    f.abr = abr;
    f.protocol = Some(if protocol.starts_with("hls") { "m3u8_native" } else { "http" }.into());
    f.format_note = premium.then(|| "Premium".to_string());
    Some(f)
}

fn thumbnail(info: &Value) -> Option<String> {
    let art = str_at(info, &["artwork_url"]).or_else(|| str_at(info, &["user", "avatar_url"]))?;
    let url = url_or_none(&art)?;
    Some(crate::re!(r"-[0-9a-z]+\.(?:jpg|png)").replace(&url, "-t500x500.jpg").into_owned())
}

fn track_info(api: &Api<'_>, info: &Value, secret: Option<&str>) -> Result<Extracted> {
    let id = match json_get(info, &["id"]) {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => return Err(Error::extractor(KEY, "Unable to extract the track id")),
    };
    let transcodings: Vec<&Value> = info
        .pointer("/media/transcodings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    // each transcoding is one request to the API: asked at the same time
    let answers = crate::util::par_map(&transcodings, |t| {
        let mut drm = false;
        let format = transcoding_format(api, t, secret, &mut drm);
        (format, drm)
    });
    let has_drm = answers.iter().any(|(_, drm)| *drm);
    let formats: Vec<Format> = answers.into_iter().filter_map(|(f, _)| f).collect();
    if formats.is_empty() {
        if has_drm {
            return Err(Error::extractor(KEY, "This video is DRM protected"));
        }
        if str_at(info, &["policy"]).as_deref() == Some("BLOCK") {
            return Err(Error::extractor(KEY, "This video is not available from your location due to geo restriction"));
        }
    }
    let title = str_at(info, &["title"]).unwrap_or_else(|| id.clone());
    let page = str_at(info, &["permalink_url"]).unwrap_or_else(|| format!("{BASE}{id}"));
    let mut out = new_info("soundcloud", KEY, &id, &title, &page);
    out.formats = formats;
    out.uploader = str_at(info, &["user", "username"]);
    out.description = str_at(info, &["description"]);
    out.duration = f64_at(info, &["duration"]).map(|d| (d / 1000.0) as u64);
    out.view_count = u64_at(info, &["playback_count"]);
    out.upload_date = str_at(info, &["created_at"]).and_then(|d| unified_date(&d));
    out.thumbnail = thumbnail(info);
    finish(KEY, out)
}

fn set_playlist(api: &Api<'_>, ctx: &Context<'_>, set: &Value, token: Option<&str>) -> Result<Extracted> {
    let id = json_get(set, &["id"]).map(|v| v.to_string().trim_matches('"').to_string()).unwrap_or_default();
    let mut tracks: Vec<Value> = set.get("tracks").and_then(Value::as_array).cloned().unwrap_or_default();
    if let (false, Some(token)) = (tracks.iter().all(|t| t.get("permalink_url").is_some()), token) {
        let ids: Vec<String> = tracks.iter().filter_map(|t| json_get(t, &["id"]).map(|v| v.to_string())).collect();
        let joined = ids.join(",");
        let url = format!("{API}tracks");
        if let Ok(Value::Array(full)) = api.get(&url, &[("ids", &joined), ("playlistId", &id), ("playlistSecretToken", token)]) {
            tracks = full;
        }
    }
    let entries: Vec<Entry> = tracks
        .iter()
        .filter_map(|t| {
            let tid = json_get(t, &["id"]).map(|v| v.to_string().trim_matches('"').to_string());
            let url = str_at(t, &["permalink_url"]).or_else(|| {
                let tid = tid.as_ref()?;
                Some(match token {
                    Some(tok) => format!("{API}tracks/{tid}?secret_token={tok}"),
                    None => format!("{API}tracks/{tid}"),
                })
            })?;
            Some(Entry {
                id: tid.unwrap_or_default(),
                title: str_at(t, &["title"]).unwrap_or_default(),
                webpage_url: url.clone(),
                url,
                duration: f64_at(t, &["duration"]).map(|d| (d / 1000.0) as u64),
                ..Entry::default()
            })
        })
        .take(ctx.max_entries)
        .collect();
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: str_at(set, &["title"]).unwrap_or(id),
        extractor: KEY.into(),
        entries,
    }))
}

/// The API path of each user page, per yt-dlp's `_BASE_URL_MAP`.
fn user_endpoint(resource: &str, id: &str) -> Option<String> {
    Some(match resource {
        "all" => format!("stream/users/{id}"),
        "tracks" => format!("users/{id}/tracks"),
        "albums" => format!("users/{id}/albums"),
        "sets" => format!("users/{id}/playlists"),
        "reposts" => format!("stream/users/{id}/reposts"),
        "likes" => format!("users/{id}/likes"),
        "spotlight" => format!("users/{id}/spotlight"),
        "comments" => format!("users/{id}/comments"),
        _ => return None,
    })
}

/// Listing pages are cut after this many pages of 200 items.
const MAX_PAGES: usize = 50;

fn user_playlist(api: &Api<'_>, ctx: &Context<'_>, user: &str, resource: &str) -> Result<Extracted> {
    let info = api.get(&format!("{API}resolve?url={BASE}{user}"), &[])?;
    let id = json_get(&info, &["id"]).map(|v| v.to_string().trim_matches('"').to_string()).ok_or_else(|| Error::extractor(KEY, "Unable to resolve the user"))?;
    let endpoint = user_endpoint(resource, &id).ok_or_else(|| Error::Unsupported(user.to_string()))?;
    let mut url = format!("{API}{endpoint}");
    let mut query: Vec<(&str, &str)> = vec![("limit", "200"), ("linked_partitioning", "1"), ("offset", "0")];
    let mut entries = Vec::new();
    for _ in 0..MAX_PAGES {
        let page = api.get(&url, &query)?;
        query.clear();
        for e in page.get("collection").and_then(Value::as_array).into_iter().flatten() {
            let item = [Some(e), e.get("track"), e.get("playlist")]
                .into_iter()
                .flatten()
                .find_map(|c| str_at(c, &["permalink_url"]).and_then(|u| url_or_none(&u)).map(|u| (c, u)));
            let Some((c, link)) = item else { continue };
            entries.push(Entry {
                id: json_get(c, &["id"]).map(|v| v.to_string().trim_matches('"').to_string()).unwrap_or_default(),
                title: str_at(c, &["title"]).unwrap_or_default(),
                webpage_url: link.clone(),
                url: link,
                duration: f64_at(c, &["duration"]).map(|d| (d / 1000.0) as u64),
                ..Entry::default()
            });
        }
        match str_at(&page, &["next_href"]).filter(|_| entries.len() < ctx.max_entries) {
            Some(next) => url = next,
            None => break,
        }
    }
    entries.truncate(ctx.max_entries);
    let name = str_at(&info, &["username"]).unwrap_or_else(|| user.to_string());
    let mut label = resource.to_string();
    if let Some(first) = label.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: format!("{name} ({label})"),
        extractor: KEY.into(),
        entries,
    }))
}

impl Extractor for SoundCloud {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let target = classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let api = Api { fetcher: ctx.fetcher, client_id: std::sync::Mutex::new(stored_client_id(ctx.fetcher)?) };
        match target {
            Target::TrackId { id, token } => {
                let q: Vec<(&str, &str)> = token.as_deref().map(|t| ("secret_token", t)).into_iter().collect();
                let info = api.get(&format!("{API}tracks/{id}"), &q)?;
                track_info(&api, &info, token.as_deref())
            }
            Target::Track { path, token } => {
                let info = api.get(&format!("{API}resolve?url={BASE}{path}"), &[])?;
                track_info(&api, &info, token.as_deref())
            }
            Target::User { user, resource } => user_playlist(&api, ctx, &user, &resource),
            Target::Set { path, token } => {
                let set = api.get(&format!("{API}resolve?url={BASE}{path}"), &[])?;
                if let Some(errs) = set.get("errors").and_then(Value::as_array) {
                    let msgs: Vec<String> = errs.iter().filter_map(|e| str_at(e, &["error_message"])).collect();
                    return Err(Error::extractor(KEY, format!("unable to download video webpage: {}", msgs.join(","))));
                }
                set_playlist(&api, ctx, &set, token.as_deref())
            }
        }
    }
}
