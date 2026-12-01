//! Jamendo tracks and albums (`jamendo.com/track/ID`, `/album/ID`), ported
//! from yt-dlp's `jamendo.py`. The site's JSON API wants an `X-Jam-Call`
//! signature (SHA-1 of the path and a nonce); the audio URLs are fixed
//! templates per format (MP3, Ogg, FLAC).

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Entry, Extracted, Format, Playlist, NO_CODEC};
use crate::scrape::{finish_ordered, get_json, json_get, new_info, sha1_hex, str_at, u64_at, url_or_none};
use crate::url::Url;
use serde_json::Value;

/// Jamendo track and album URLs.
pub struct Jamendo;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Jamendo = Jamendo;

const KEY: &str = "Jamendo";
/// `(format id, sub domain, ext)`, worst to best as yt-dlp ranks them.
const FORMATS: [(&str, &str, &str); 4] = [
    ("mp31", "mp3l", "mp3"),
    ("mp32", "mp3d", "mp3"),
    ("ogg1", "ogg", "ogg"),
    ("flac", "flac", "flac"),
];

/// What a Jamendo URL names.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// `track/ID`
    Track(String),
    /// `album/ID`
    Album(String),
}

/// Classifies `url` with yt-dlp's two `_VALID_URL`s.
pub fn classify(url: &Url) -> Option<Target> {
    let s = url.to_string();
    if let Some(c) = crate::re!(r"^https?://(?:licensing\.jamendo\.com/[^/]+|(?:www\.)?jamendo\.com)/track/(\d+)").captures(&s) {
        return Some(Target::Track(c[1].to_string()));
    }
    crate::re!(r"^https?://(?:www\.)?jamendo\.com/album/(\d+)")
        .captures(&s)
        .map(|c| Target::Album(c[1].to_string()))
}

/// The `X-Jam-Call` header value for `path` and `nonce`.
pub fn jam_call(path: &str, nonce: &str) -> String {
    format!("${}*{nonce}~", sha1_hex(format!("{path}{nonce}").as_bytes()))
}

fn nonce() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!("0.{nanos:09}")
}

fn call_api(ctx: &Context<'_>, resource: &str, id: &str) -> Result<Value> {
    let path = format!("/api/{resource}s");
    let req = Request::get(format!("https://www.jamendo.com{path}?id%5B%5D={id}")).header("X-Jam-Call", &jam_call(&path, &nonce()));
    let answer = get_json(ctx.fetcher, &req)?;
    answer
        .get(0)
        .filter(|v| v.is_object())
        .cloned()
        .ok_or_else(|| Error::extractor(KEY, format!("{resource} {id} was not found")))
}

fn extract_track(ctx: &Context<'_>, id: &str, page: &str) -> Result<Extracted> {
    let track = call_api(ctx, "track", id)?;
    let title = str_at(&track, &["name"]).ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
    let side = |resource: &str, key: &str| {
        let sid = json_get(&track, &[key]).map(|v| v.to_string().trim_matches('"').to_string())?;
        call_api(ctx, resource, &sid).ok()
    };
    let artist = side("artist", "artistId").and_then(|a| str_at(&a, &["name"]));
    let formats: Vec<Format> = FORMATS
        .iter()
        .map(|(fid, sub, ext)| {
            let url = format!("https://{sub}.jamendo.com/?trackid={id}&format={fid}&from=app-97dab294");
            let mut f = crate::scrape::format_from_url(fid, &url);
            f.ext = (*ext).into();
            f.vcodec = NO_CODEC.into();
            f.acodec = (*ext).into();
            f
        })
        .collect();
    let mut info = new_info("Jamendo", KEY, id, &title, page);
    info.formats = formats;
    info.description = str_at(&track, &["description"]);
    info.duration = u64_at(&track, &["duration"]);
    info.uploader = artist;
    info.upload_date = u64_at(&track, &["dateCreated"]).map(|t| crate::scrape::date_from_timestamp(t as i64));
    info.view_count = u64_at(&track, &["stats", "listenedAll"]);
    info.thumbnail = ["size300", "size200", "size130", "size100"]
        .iter()
        .find_map(|k| json_get(&track, &["cover", "big", k]).or_else(|| json_get(&track, &["cover", "small", k])).and_then(Value::as_str))
        .and_then(url_or_none);
    finish_ordered(KEY, info)
}

fn extract_album(ctx: &Context<'_>, id: &str) -> Result<Extracted> {
    let album = call_api(ctx, "album", id)?;
    let name = str_at(&album, &["name"]);
    let entries: Vec<Entry> = album
        .get("tracks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let tid = json_get(t, &["id"]).map(|v| v.to_string().trim_matches('"').to_string()).filter(|s| !s.is_empty() && s != "null")?;
            let url = format!("https://www.jamendo.com/track/{tid}");
            Some(Entry { id: tid, title: str_at(t, &["name"]).unwrap_or_default(), webpage_url: url.clone(), url, ..Entry::default() })
        })
        .take(ctx.max_entries)
        .collect();
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: name.unwrap_or_else(|| id.to_string()),
        extractor: KEY.into(),
        entries,
    }))
}

impl Extractor for Jamendo {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Target::Track(id) => extract_track(ctx, &id, &url.to_string()),
            Target::Album(id) => extract_album(ctx, &id),
        }
    }
}
