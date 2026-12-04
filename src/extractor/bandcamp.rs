//! The music website tracks and albums on artist subdomains (`artist.bandcamp.com`).
//!
//! Ported from yt-dlp's `bandcamp.py` (`BandcampIE`, `BandcampAlbumIE`; see
//! `docs/PORTED.tsv`). Weekly shows (`bandcamp.com/?show=N`) and artist or
//! user pages are not ported.
//!
//! # URLs handled
//!
//! [`classify`] returns a [`Kind`]:
//!
//! - `https://artist.bandcamp.com/track/slug` is [`Kind::Track`];
//! - `https://artist.bandcamp.com/album/slug` (and the bare
//!   `https://bandcamp.com/album/slug`) is [`Kind::Album`].
//!
//! # How extraction works
//!
//! The page itself is the API: it embeds HTML-escaped JSON in
//! `data-tralbum="{...}"` (the track/album record), `data-embed` (artist) and,
//! on a free-download page, `data-blob`. [`data_attr`] unescapes and parses
//! these.
//!
//! - Track: `trackinfo[0].file` maps `mp3-128` style ids to streaming URLs
//!   (extension and `abr` come from the id; audio only). If the track has a
//!   `freeDownloadPage`, that page is fetched too and, for each offered
//!   encoding, its `statdownload` URL ([`stat_url`]) is requested to obtain
//!   the real (`retry_url`) lossless link. Free-download formats are listed
//!   after the streams, so the lossless ones rank best.
//! - Album: the same `data-tralbum` yields the track list; every entry with a
//!   positive duration becomes a playlist entry whose URL is the track's
//!   `title_link` resolved against the album URL, at most
//!   `Context::max_entries`.
//!
//! # What you get
//!
//! Track: id (the numeric track id, or the album-level id for free-download
//! tracks), `Artist - Title`, `uploader`, `duration`, `upload_date` (from
//! `publish_date`), `og:image` thumbnail. Album: a playlist titled after the
//! album (slug or subdomain when the title is missing).
//!
//! # Failures
//!
//! `Unable to extract tralbum data` (page changed or not a music website item),
//! `Unable to extract track title` / `track id`, `The page doesn't contain
//! any tracks` for an album without tracks. A track with no `file` map (not
//! playable) and no free download ends with `No video formats found`.
//! Failures of the free-download side requests are swallowed: only the
//! lossless formats are lost. Check `data-tralbum` first when it breaks.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::{get_ok, Fetcher, Request};
use crate::model::{Entry, Extracted, Format, Playlist, NO_CODEC};
use crate::scrape::{
    f64_at, finish_ordered, get_text, json_get, new_info, parse_json, str_at, url_or_none,
};
use crate::url::Url;
use crate::util::{clean_text, html_unescape, unified_date};
use serde_json::Value;

/// The music website extractor. See the [module documentation](self).
pub struct Bandcamp;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Bandcamp = Bandcamp;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Bandcamp";

/// Which the music website page this URL names.
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// A single track: (artist subdomain, slug).
    Track(String, String),
    /// An album: (artist subdomain, slug).
    Album(String, String),
}

/// Classifies `url` with yt-dlp's `_VALID_URL`s: `*.bandcamp.com/track/SLUG`
/// is a track, `[SUB.]bandcamp.com/album/SLUG` an album (the subdomain is
/// empty for the bare domain). `None` for anything else.
///
/// # Examples
///
/// ```
/// use telluride::extractor::bandcamp::{classify, Kind};
/// use telluride::url::Url;
///
/// let t = Url::parse("https://youtube-dl.bandcamp.com/track/youtube-dl-test-song").unwrap();
/// assert_eq!(classify(&t), Some(Kind::Track("youtube-dl".into(), "youtube-dl-test-song".into())));
///
/// let a = Url::parse("https://nightbringer.bandcamp.com/album/hierophany-of-the-open-grave").unwrap();
/// assert!(matches!(classify(&a), Some(Kind::Album(..))));
///
/// assert_eq!(classify(&Url::parse("https://artist.bandcamp.com/").unwrap()), None);
/// ```
pub fn classify(url: &Url) -> Option<Kind> {
    let s = url.to_string();
    if let Some(c) = crate::re!(r"^https?://([^/]+)\.bandcamp\.com/track/([^/?#&]+)").captures(&s) {
        return Some(Kind::Track(c[1].to_string(), c[2].to_string()));
    }
    let c = crate::re!(r"^https?://(?:([^.]+)\.)?bandcamp\.com/album/([^/?#&]+)").captures(&s)?;
    let sub = c.get(1).map_or("", |m| m.as_str()).to_string();
    // The weekly show lives under bandcamp.com/?show=N, not /album/.
    Some(Kind::Album(sub, c[2].to_string()))
}

/// The JSON object in a `data-ATTR="{...}"` (or single-quoted) attribute,
/// HTML-unescaped and parsed, as yt-dlp's `_extract_data_attr`. `None` when
/// the attribute is absent or its value is not valid JSON.
///
/// # Examples
///
/// ```
/// use telluride::extractor::bandcamp::data_attr;
///
/// let page = r#"<div data-tralbum="{&quot;id&quot;:42}"></div>"#;
/// assert_eq!(data_attr(page, "tralbum").unwrap()["id"], 42);
/// assert!(data_attr(page, "embed").is_none());
/// ```
pub fn data_attr(page: &str, attr: &str) -> Option<Value> {
    let pattern = format!(r#"data-{attr}=(?:"(\{{.+?\}})"|'(\{{.+?\}})')"#);
    let re = regex::Regex::new(&pattern).ok()?;
    let c = re.captures(page)?;
    let raw = c.get(1).or_else(|| c.get(2))?.as_str();
    parse_json(&html_unescape(raw)).ok()
}

/// The streaming MP3 formats of `trackinfo[0].file` (ids look like `mp3-128`).
fn stream_formats(track_info: &Value) -> Vec<Format> {
    let Some(files) = track_info.get("file").and_then(Value::as_object) else {
        return Vec::new();
    };
    files
        .iter()
        .filter_map(|(id, u)| {
            let url = url_or_none(u.as_str()?)?;
            let (ext, abr) = id.split_once('-')?;
            let mut f = crate::scrape::format_from_url(id, &url);
            f.ext = ext.to_string();
            f.vcodec = NO_CODEC.into();
            f.acodec = ext.to_string();
            f.abr = abr.parse().ok();
            Some(f)
        })
        .collect()
}

/// The lossless formats of a free download page, via the `statdownload`
/// JSON that hands out the real (retry) URL.
fn free_download_formats(fetcher: &dyn Fetcher, link: &str) -> Vec<Format> {
    let Ok(resp) = get_ok(fetcher, &Request::get(link)) else {
        return Vec::new();
    };
    let Some(blob) = data_attr(&resp.text(), "blob") else {
        return Vec::new();
    };
    let item = json_get(&blob, &["digital_items", "0"]).or_else(|| json_get(&blob, &["download_items", "0"]));
    let Some(downloads) = item.and_then(|i| i.get("downloads")).and_then(Value::as_object) else {
        return Vec::new();
    };
    let names: Vec<(String, String)> = blob
        .get("download_formats")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| Some((str_at(f, &["name"])?, str_at(f, &["file_extension"])?.trim_matches('.').to_string())))
        .collect();
    let mut out = Vec::new();
    for (key, d) in downloads {
        let Some(url) = str_at(d, &["url"]) else { continue };
        let id = str_at(d, &["encoding_name"]).unwrap_or_else(|| key.clone());
        let stat = stat_url(&url);
        let Ok(r) = get_ok(fetcher, &Request::get(stat)) else { continue };
        let text = r.text();
        let (Some(a), Some(b)) = (text.find('{'), text.rfind('}')) else { continue };
        let Ok(stat) = parse_json(&text[a..=b.max(a)]) else { continue };
        let Some(retry) = str_at(&stat, &["retry_url"]).and_then(|u| url_or_none(&u)) else { continue };
        let mut f = crate::scrape::format_from_url(&id, &retry);
        if let Some((_, ext)) = names.iter().find(|(n, _)| *n == id) {
            f.ext = ext.clone();
        }
        f.format_note = str_at(d, &["description"]);
        f.vcodec = NO_CODEC.into();
        f.acodec = id.split('-').next().unwrap_or("unknown").to_string();
        out.push(f);
    }
    out
}

/// Turns a free-download URL into its `statdownload` twin, which answers the
/// JSON holding the real (`retry_url`) link: `/download/` becomes
/// `/statdownload/` and a cache-busting `.rand` query parameter is added.
/// yt-dlp uses a random number; any value works, so this one is a hash of the
/// URL (stable, which keeps the extractor deterministic and testable).
///
/// # Examples
///
/// ```
/// use telluride::extractor::bandcamp::stat_url;
///
/// let u = stat_url("https://popplers5.bandcamp.com/download/track?id=1");
/// assert!(u.starts_with("https://popplers5.bandcamp.com/statdownload/track?id=1&.rand="));
/// assert_eq!(u, stat_url("https://popplers5.bandcamp.com/download/track?id=1"));
/// ```
pub fn stat_url(url: &str) -> String {
    let rand = url.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    }) % 1_000_000_000;
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{}{sep}.rand={rand}", url.replace("/download/", "/statdownload/"))
}

/// Single track: streaming formats plus, when offered, the free lossless downloads.
fn extract_track(ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
    let page = get_text(ctx.fetcher, &url.to_string())?;
    let tralbum = data_attr(&page, "tralbum")
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract tralbum data"))?;
    let embed = data_attr(&page, "embed").unwrap_or(Value::Null);
    let track_info = json_get(&tralbum, &["trackinfo", "0"]).filter(|t| t.is_object());
    let mut formats = track_info.map(stream_formats).unwrap_or_default();
    let mut track_id = track_info.and_then(|t| id_string(t, &["track_id"]).or_else(|| id_string(t, &["id"])));
    let track = track_info.and_then(|t| str_at(t, &["title"]));
    let artist = str_at(&embed, &["artist"])
        .or_else(|| str_at(&tralbum, &["current", "artist"]))
        .or_else(|| str_at(&tralbum, &["artist"]));
    if let Some(link) = str_at(&tralbum, &["freeDownloadPage"]) {
        track_id = id_string(&tralbum, &["id"]).or(track_id);
        formats.extend(free_download_formats(ctx.fetcher, &link));
    }
    let title = match (&artist, &track) {
        (Some(a), Some(t)) => format!("{a} - {t}"),
        (None, Some(t)) => t.clone(),
        _ => return Err(Error::extractor(KEY, "Unable to extract track title")),
    };
    let id = track_id.ok_or_else(|| Error::extractor(KEY, "Unable to extract track id"))?;
    let mut info = new_info("Bandcamp", KEY, &id, &title, &url.to_string());
    info.formats = formats;
    info.thumbnail = html::meta_content(&page, &["og:image"]);
    info.uploader = artist;
    info.duration = track_info
        .and_then(|t| f64_at(t, &["duration"]))
        .or_else(|| html::meta_content(&page, &["duration"]).and_then(|d| d.trim().parse().ok()))
        .map(|d| d as u64);
    info.upload_date = str_at(&tralbum, &["current", "publish_date"])
        .or_else(|| str_at(&tralbum, &["album_publish_date"]))
        .and_then(|d| bandcamp_date(&d));
    // Streams first, then the free (lossless) downloads: already worst to best.
    finish_ordered(KEY, info)
}

/// A JSON id that the music website sends as either a string or a number.
fn id_string(v: &Value, path: &[&str]) -> Option<String> {
    match json_get(v, path)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Converts the music website's `29 Nov 2012 21:22:07 GMT` dates to `YYYYMMDD`;
/// `None` when no `D Mon YYYY` part is found.
///
/// # Examples
///
/// ```
/// use telluride::extractor::bandcamp::bandcamp_date;
///
/// assert_eq!(bandcamp_date("29 Nov 2012 21:22:07 GMT").as_deref(), Some("20121129"));
/// assert_eq!(bandcamp_date("not a date"), None);
/// ```
pub fn bandcamp_date(s: &str) -> Option<String> {
    let c = crate::re!(r"(\d{1,2})\s+([A-Za-z]{3})[a-z]*\s+(\d{4})").captures(s)?;
    let months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let m = months.iter().position(|m| c[2].eq_ignore_ascii_case(m))? + 1;
    let d: u32 = c[1].parse().ok()?;
    unified_date(&format!("{}{:02}{:02}", &c[3], m, d))
}

/// Album: one playlist entry per track that has a duration (unreleased tracks have none).
fn extract_album(ctx: &Context<'_>, url: &Url, uploader: &str, slug: &str) -> Result<Extracted> {
    let page = get_text(ctx.fetcher, &url.to_string())?;
    let tralbum = data_attr(&page, "tralbum")
        .ok_or_else(|| Error::extractor(KEY, "Unable to extract tralbum data"))?;
    let tracks = tralbum
        .get("trackinfo")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| Error::extractor(KEY, "The page doesn't contain any tracks"))?;
    let entries = tracks
        .iter()
        .filter(|t| f64_at(t, &["duration"]).is_some_and(|d| d > 0.0))
        .filter_map(|t| {
            let link = url.join(&str_at(t, &["title_link"])?).ok()?.to_string();
            Some(Entry {
                id: id_string(t, &["track_id"]).or_else(|| id_string(t, &["id"]))?,
                title: str_at(t, &["title"]).unwrap_or_default(),
                url: link.clone(),
                webpage_url: link,
                duration: f64_at(t, &["duration"]).map(|d| d as u64),
                ..Entry::default()
            })
        })
        .take(ctx.max_entries)
        .collect();
    let title = str_at(&tralbum, &["current", "title"]).map(|t| clean_text(&t));
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: title.unwrap_or_else(|| if slug.is_empty() { uploader.to_string() } else { slug.to_string() }),
        extractor: KEY.into(),
        entries,
    }))
}

impl Extractor for Bandcamp {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Kind::Track(..) => extract_track(ctx, url),
            Kind::Album(u, s) => extract_album(ctx, url, &u, &s),
        }
    }
}
