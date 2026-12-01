//! PeerTube videos, accounts, channels and playlists on the instances yt-dlp
//! knows, ported from yt-dlp's `peertube.py` (`PeerTubeIE`,
//! `PeerTubePlaylistIE`). Every instance speaks the same REST API
//! (`/api/v1/videos/ID`); the instance list is yt-dlp's (about 1300 hosts).
//! The `peertube:HOST:ID` pseudo-URL, subtitles and video passwords are not
//! ported.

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

/// PeerTube pages on known instances.
pub struct PeerTube;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: PeerTube = PeerTube;

const KEY: &str = "PeerTube";
const PAGE_SIZE: usize = 30;
/// Listings are cut after this many pages.
const MAX_PAGES: usize = 50;

/// Which PeerTube page a URL is.
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// `https://HOST/w/ID`, `/videos/watch/ID`, `/videos/embed/ID`, `/api/vN/videos/ID`.
    Video { host: String, id: String },
    /// `/a/ACCOUNT`, `/c/CHANNEL` or `/w/p/PLAYLIST`: (host, API collection, name).
    List { host: String, collection: &'static str, name: String },
}

/// True when `host` is a PeerTube instance yt-dlp knows.
pub fn is_instance(host: &str) -> bool {
    instances::INSTANCES.binary_search(&host.to_ascii_lowercase().as_str()).is_ok()
}

/// Classifies `url` with yt-dlp's two `_VALID_URL`s.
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

fn resolution_height(label: &str) -> Option<u32> {
    crate::re!(r"(\d+)p").captures(label).and_then(|c| c[1].parse().ok())
}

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

fn api(host: &str, path: &str) -> String {
    format!("https://{host}/api/v1/{path}")
}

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
