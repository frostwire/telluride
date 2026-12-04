//! The video website videos, accounts, channels and playlists on the instances yt-dlp knows.
//!
//! Ported from yt-dlp's `peertube.py` (`PeerTubeIE`, `PeerTubePlaylistIE`); see
//! `docs/PORTED.tsv`.
//!
//! The video website is a federation of independent servers that all speak the same REST API, so one
//! extractor serves them all, but only for hosts on the built-in list (see [`is_instance`] and
//! the private `instances` module): `suitable` must be decided offline from the URL alone, and
//! a video website URL on an unlisted host is indistinguishable from any other web page. Such pages
//! fall through to the generic scraper.
//!
//! # URLs handled
//!
//! On a listed host only ([`classify`] returns a [`Kind`]):
//!
//! * [`Kind::Video`] - `https://HOST/w/ID`, `/videos/watch/ID`, `/videos/embed/ID`,
//!   `/api/v1/videos/ID`, where `ID` is a 22-character short id or a UUID;
//! * [`Kind::List`] - `/a/ACCOUNT` (account), `/c/CHANNEL` (channel) and `/w/p/PLAYLIST`
//!   (playlist).
//!
//! The `peertube:HOST:ID` pseudo-URL, subtitles and password-protected videos are not ported.
//!
//! # How it extracts
//!
//! * **Video**: `GET https://HOST/api/v1/videos/ID`. The formats are the HLS playlists of
//!   `streamingPlaylists` (expanded into variants) plus every web-video and playlist file
//!   with its resolution label, size and frame rate. A description of 250 characters or more
//!   is truncated by the API, so the full text is fetched from `.../description`. The
//!   webpage URL is normalised to `https://HOST/videos/watch/ID`.
//! * **List**: pages of 30 videos from `/api/v1/<collection>/NAME/videos` (newest first,
//!   NSFW included), up to `max_entries` entries or 50 pages, as a [`Playlist`] whose
//!   entries point at `https://HOST/w/ID`.
//!
//! # Failure modes
//!
//! A removed or private video gives the API's 404/403 as [`Error::Http`];
//! a video without any file gives `No video formats found`; a title-less answer gives
//! `[PeerTube] Unable to extract title`. Instances that are down or block the client surface as
//! [`Error::Network`].
//!
//! # What `Info` contains
//!
//! `id`, `title`, `description`, `thumbnail`, `upload_date`, `uploader` (the account's display
//! name), `duration`, `view_count` and the formats (audio-only files have `vcodec` `none`).
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::peertube::{classify, is_instance, Kind};
//! use telluride::url::Url;
//!
//! assert!(is_instance("bitcointv.com"));
//! assert!(!is_instance("not-a-peertube.example"));
//!
//! let video = Url::parse("https://bitcointv.com/w/9wLTaGeJYPrfPdRVVdYKsZ").unwrap();
//! assert!(matches!(classify(&video), Some(Kind::Video { .. })));
//!
//! let channel = Url::parse("https://bitcointv.com/c/somechannel/videos").unwrap();
//! assert!(matches!(classify(&channel), Some(Kind::List { collection: "video-channels", .. })));
//!
//! // Same shape of URL, unknown host: not ours.
//! let other = Url::parse("https://not-a-peertube.example/w/9wLTaGeJYPrfPdRVVdYKsZ").unwrap();
//! assert_eq!(classify(&other), None);
//! ```

mod instances;

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Entry, Extracted, Format, NO_CODEC, Playlist};
use crate::scrape::{
    finish, format_from_url, get_json, hls_formats_with, new_info, str_at, u64_at,
    url_or_none,
};
use crate::url::Url;
use crate::util::unified_date;
use serde_json::Value;

/// The extractor for the video website pages on the instances in the built-in list.
pub struct PeerTube;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: PeerTube = PeerTube;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "PeerTube";
/// Videos requested per listing page (the API's `count`).
const PAGE_SIZE: usize = 30;
/// Listings are cut after this many pages.
const MAX_PAGES: usize = 50;

/// Which the video website page a URL is, as returned by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// `https://HOST/w/ID`, `/videos/watch/ID`, `/videos/embed/ID`, `/api/vN/videos/ID`.
    Video {
        /// The instance host (lower case).
        host: String,
        /// Short id or UUID of the video.
        id: String,
    },
    /// `/a/ACCOUNT`, `/c/CHANNEL` or `/w/p/PLAYLIST`: (host, API collection, name).
    List {
        /// The instance host (lower case).
        host: String,
        /// API collection: `accounts`, `video-channels` or `video-playlists`.
        collection: &'static str,
        /// Account, channel or playlist name as in the URL.
        name: String,
    },
}

/// True when `host` is a video website instance yt-dlp knows (case-insensitive; a binary search over
/// the sorted list, so it is cheap enough for `suitable`).
///
/// # Examples
///
/// ```
/// use telluride::extractor::peertube::is_instance;
///
/// assert!(is_instance("BitcoinTV.com"));
/// assert!(!is_instance("youtube.com"));
/// ```
pub fn is_instance(host: &str) -> bool {
    instances::INSTANCES.binary_search(&host.to_ascii_lowercase().as_str()).is_ok()
}

/// Classifies `url` with yt-dlp's two `_VALID_URL`s. `None` unless the host is a known instance
/// and the path is a video, account, channel or playlist page.
///
/// # Examples
///
/// ```
/// use telluride::extractor::peertube::{classify, Kind};
/// use telluride::url::Url;
///
/// let u = Url::parse("https://bitcointv.com/a/someone").unwrap();
/// assert_eq!(
///     classify(&u),
///     Some(Kind::List { host: "bitcointv.com".into(), collection: "accounts", name: "someone".into() })
/// );
/// ```
pub fn classify(url: &Url) -> Option<Kind> {
    if !matches!(url.scheme.as_str(), "http" | "https") || !is_instance(&url.host) {
        return None;
    }
    let host = url.host.clone();
    let path = url.path.as_str();
    if let Some(c) = crate::re!(r"^/(?:videos/(?:watch|embed)|api/v\d/videos|w)/([\da-zA-Z]{22}|[\da-fA-F]{8}-[\da-fA-F]{4}-[\da-fA-F]{4}-[\da-fA-F]{4}-[\da-fA-F]{12})").captures(path) {
        return Some(Kind::Video { host, id: c[1].to_string() });
    }
    let c = crate::re!(r"^/(w/p|a|c)/([^/]+)").captures(path)?;
    let collection = match &c[1] {
        "a" => "accounts",
        "c" => "video-channels",
        _ => "video-playlists",
    };
    Some(Kind::List { host, collection, name: c[2].to_string() })
}

/// The height in a resolution label such as `720p` (also `1280x720` style labels via the caller).
fn resolution_height(label: &str) -> Option<u32> {
    crate::re!(r"(\d+)p").captures(label).and_then(|c| c[1].parse().ok())
}

/// Formats from API `files` entries: height/width from the resolution label, size, frame rate;
/// the pseudo-resolution `0p` is an audio-only file.
fn file_formats(files: &[Value]) -> Vec<Format> {
    files
        .iter()
        .filter_map(|file| {
            let url = url_or_none(&str_at(file, &["fileUrl"])?)?;
            let label = str_at(file, &["resolution", "label"]);
            let mut f = format_from_url(label.as_deref().unwrap_or("0"), &url);
            if let Some(l) = &label {
                f.height = resolution_height(l);
                if let Some(c) = crate::re!(r"(\d+)x(\d+)").captures(l) {
                    f.width = c[1].parse().ok();
                    f.height = c[2].parse().ok();
                }
            }
            f.filesize = u64_at(file, &["size"]);
            if label.as_deref() == Some("0p") {
                f.vcodec = NO_CODEC.into();
            } else {
                f.fps = u64_at(file, &["fps"]).map(|v| v as f64);
            }
            Some(f)
        })
        .collect()
}

/// URL of an API v1 endpoint on `host`.
fn api(host: &str, path: &str) -> String {
    format!("https://{host}/api/v1/{path}")
}

/// One video through the REST API; see the module docs for what is collected.
fn extract_video(ctx: &Context<'_>, host: &str, id: &str) -> Result<Extracted> {
    let video = get_json(ctx.fetcher, &Request::get(api(host, &format!("videos/{id}"))))?;
    let title = str_at(&video, &["name"]).ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
    let mut files: Vec<Value> = video.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut formats = Vec::new();
    for playlist in video.get("streamingPlaylists").and_then(Value::as_array).into_iter().flatten() {
        if let Some(u) = str_at(playlist, &["playlistUrl"]).and_then(|u| url_or_none(&u)) {
            formats.extend(hls_formats_with(ctx.fetcher, &u, None, true));
        }
        if let Some(pf) = playlist.get("files").and_then(Value::as_array) {
            files.extend(pf.iter().cloned());
        }
    }
    let file_fmts = file_formats(&files);
    formats.extend(file_fmts);
    // yt-dlp numbers formats that have no id (live HLS renditions).
    for (i, f) in formats.iter_mut().enumerate() {
        if f.format_id.is_empty() {
            f.format_id = i.to_string();
        }
    }
    let mut description = str_at(&video, &["description"]);
    if description.as_ref().is_some_and(|d| d.chars().count() >= 250) {
        let full = get_json(ctx.fetcher, &Request::get(api(host, &format!("videos/{id}/description")))).ok();
        if let Some(d) = full.as_ref().and_then(|f| str_at(f, &["description"])) {
            description = Some(d);
        }
    }
    let page = format!("https://{host}/videos/watch/{id}");
    let mut info = new_info("PeerTube", KEY, id, &title, &page);
    info.formats = formats;
    info.description = description;
    info.thumbnail = str_at(&video, &["thumbnailPath"])
        .and_then(|p| Url::parse(&page).ok()?.join(&p).ok())
        .map(|u| u.to_string());
    info.upload_date = str_at(&video, &["publishedAt"]).and_then(|d| unified_date(&d));
    info.uploader = str_at(&video, &["account", "displayName"]);
    info.duration = u64_at(&video, &["duration"]);
    info.view_count = u64_at(&video, &["views"]);
    finish(KEY, info)
}

/// An account, channel or playlist as a [`Playlist`], paged until `max_entries`, the end of the
/// listing or [`MAX_PAGES`]. A missing collection title falls back to the name in the URL.
fn extract_list(ctx: &Context<'_>, host: &str, collection: &str, name: &str) -> Result<Extracted> {
    let info = get_json(ctx.fetcher, &Request::get(api(host, &format!("{collection}/{name}")))).unwrap_or(Value::Null);
    let mut entries = Vec::new();
    let mut start = 0;
    for _ in 0..MAX_PAGES {
        if entries.len() >= ctx.max_entries {
            break;
        }
        let page = api(host, &format!("{collection}/{name}/videos?sort=-createdAt&start={start}&count={PAGE_SIZE}&nsfw=both"));
        let data = get_json(ctx.fetcher, &Request::get(page))?;
        let items = data.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
        if items.is_empty() {
            break;
        }
        for v in &items {
            let short = str_at(v, &["shortUUID"]).or_else(|| str_at(v, &["video", "shortUUID"]));
            let Some(short) = short else { continue };
            let url = format!("https://{host}/w/{short}");
            entries.push(Entry {
                title: str_at(v, &["name"]).or_else(|| str_at(v, &["video", "name"])).unwrap_or_default(),
                id: short,
                webpage_url: url.clone(),
                url,
                duration: u64_at(v, &["duration"]).or_else(|| u64_at(v, &["video", "duration"])),
                ..Entry::default()
            });
        }
        if items.len() < PAGE_SIZE {
            break;
        }
        start += PAGE_SIZE;
    }
    entries.truncate(ctx.max_entries);
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: str_at(&info, &["displayName"]).unwrap_or_else(|| name.to_string()),
        extractor: KEY.into(),
        entries,
    }))
}

impl Extractor for PeerTube {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Kind::Video { host, id } => extract_video(ctx, &host, &id),
            Kind::List { host, collection, name } => extract_list(ctx, &host, collection, &name),
        }
    }
}
