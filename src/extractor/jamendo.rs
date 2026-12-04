//! The music website tracks and albums (`jamendo.com`).
//!
//! Ported from yt-dlp's `jamendo.py` (`JamendoIE`, `JamendoAlbumIE`; see
//! `docs/PORTED.tsv`). Cover-image HEAD checks are skipped.
//!
//! # URLs handled
//!
//! [`classify`] returns a [`Target`]:
//!
//! - `https://www.jamendo.com/track/ID/slug` and the licensing site's
//!   `https://licensing.jamendo.com/en/track/ID` are [`Target::Track`];
//! - `https://www.jamendo.com/album/ID/slug` is [`Target::Album`].
//!
//! # How extraction works
//!
//! The site's JSON API (`https://www.jamendo.com/api/tracks?id[]=ID`, and
//! `albums`, `artists`) demands an `X-Jam-Call` header: `$` + SHA-1 of the
//! request path and a nonce + `*` + nonce + `~` ([`jam_call`]; the SHA-1 is
//! the in-tree one in `scrape`, no dependency). The nonce here comes from the
//! clock's sub-second nanos, any value works.
//!
//! Audio files are not in the API: they are fixed URL templates,
//! `https://SUB.jamendo.com/?trackid=ID&format=FMT&from=app-97dab294`, one
//! per format (`mp31`/`mp3l`, `mp32`/`mp3d`, `ogg1`/`ogg`, `flac`), listed
//! worst to best. The extractor does not check that they exist.
//!
//! # What you get
//!
//! A track gives four audio-only formats, description, `duration`,
//! `upload_date` (from `dateCreated`), `view_count` (`listenedAll`), the
//! largest cover as thumbnail and the artist name (second API call, best
//! effort) as `uploader`. An album gives a playlist of its tracks' page URLs,
//! at most `Context::max_entries`.
//!
//! # Failures
//!
//! `track ID was not found` / `album ID was not found` when the API returns
//! no object, `Unable to extract title`. Rejected signatures show up as HTTP
//! errors: if the API starts answering 403, check how the `X-Jam-Call` is
//! built first.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Entry, Extracted, Format, Playlist, NO_CODEC};
use crate::scrape::{finish_ordered, get_json, json_get, new_info, sha1_hex, str_at, u64_at, url_or_none};
use crate::url::Url;
use serde_json::Value;

/// The music website extractor. See the [module documentation](self).
pub struct Jamendo;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Jamendo = Jamendo;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Jamendo";
/// `(format id, sub domain, ext)`, worst to best as yt-dlp ranks them.
/// Audio formats offered for every track.
const FORMATS: [(&str, &str, &str); 4] = [
    ("mp31", "mp3l", "mp3"),
    ("mp32", "mp3d", "mp3"),
    ("ogg1", "ogg", "ogg"),
    ("flac", "flac", "flac"),
];

/// What a music website URL names, as decided by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A track page; carries the numeric track id.
    Track(String),
    /// An album page; carries the numeric album id.
    Album(String),
}

/// Classifies `url` with yt-dlp's two `_VALID_URL`s; `None` for anything
/// that is neither a track nor an album page.
///
/// # Examples
///
/// ```
/// use telluride::extractor::jamendo::{classify, Target};
/// use telluride::url::Url;
///
/// let t = Url::parse("https://www.jamendo.com/track/196219/stories-from-emona-i").unwrap();
/// assert_eq!(classify(&t), Some(Target::Track("196219".into())));
///
/// let l = Url::parse("https://licensing.jamendo.com/en/track/1496667/ascetic-needs").unwrap();
/// assert_eq!(classify(&l), Some(Target::Track("1496667".into())));
///
/// let a = Url::parse("https://www.jamendo.com/album/121486/duck-on-cover").unwrap();
/// assert_eq!(classify(&a), Some(Target::Album("121486".into())));
///
/// assert_eq!(classify(&Url::parse("https://www.jamendo.com/artist/5").unwrap()), None);
/// ```
pub fn classify(url: &Url) -> Option<Target> {
    let s = url.to_string();
    if let Some(c) = crate::re!(r"^https?://(?:licensing\.jamendo\.com/[^/]+|(?:www\.)?jamendo\.com)/track/(\d+)").captures(&s) {
        return Some(Target::Track(c[1].to_string()));
    }
    crate::re!(r"^https?://(?:www\.)?jamendo\.com/album/(\d+)")
        .captures(&s)
        .map(|c| Target::Album(c[1].to_string()))
}

/// The `X-Jam-Call` header value for `path` and `nonce`:
/// `$` + SHA-1 hex of `path + nonce` + `*` + `nonce` + `~`.
///
/// # Examples
///
/// ```
/// use telluride::extractor::jamendo::jam_call;
///
/// let h = jam_call("/api/tracks", "0.123456789");
/// assert!(h.starts_with('$') && h.ends_with("*0.123456789~"));
/// assert_eq!(h.len(), 1 + 40 + 1 + "0.123456789".len() + 1);
/// ```
pub fn jam_call(path: &str, nonce: &str) -> String {
    format!("${}*{nonce}~", sha1_hex(format!("{path}{nonce}").as_bytes()))
}

/// A throwaway nonce shaped like the site's `Math.random()`; the server only checks the hash.
fn nonce() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!("0.{nanos:09}")
}

/// Signed GET of one record (`/api/{resource}s?id[]=ID`); errors when the API returns no object.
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

/// A track: fixed-template formats plus metadata (and the artist name, best effort).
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

/// An album as a playlist of track page URLs.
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
