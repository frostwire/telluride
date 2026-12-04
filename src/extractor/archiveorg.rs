//! The media archive website items: `archive.org/details/ID`, `archive.org/details/ID/FILE`
//! and `archive.org/embed/ID`.
//!
//! Ported from yt-dlp's `archiveorg.py` (`ArchiveOrgIE`; see `docs/PORTED.tsv`).
//! Comments, subtitles and the Wayback Machine extractors are not ported.
//!
//! # URLs handled
//!
//! [`ArchiveOrg::suitable`] accepts `http`/`https` URLs on `archive.org`
//! (with or without `www.`) whose path starts with `/details/` or `/embed/`
//! and has something after it:
//!
//! - `https://archive.org/details/Cdromics-pc-win-games` (the whole item)
//! - `https://archive.org/details/ITEM/track01.mp3` (one file of an item)
//! - `https://archive.org/embed/ITEM`
//!
//! The identifier (and the optional file name) is percent- and plus-decoded.
//! Other `archive.org` paths (search, `/download/...`) are not ours.
//!
//! # How extraction works
//!
//! 1. `GET https://archive.org/embed/ID` and read the JSON in the `playlist`
//!    attribute of the `<play-av>` tag ([`playlist_data`]). It lists the
//!    playable files by original name (`orig`).
//! 2. `GET https://archive.org/metadata/ID` for the item's title,
//!    description, uploader, `publicdate` and the per-file records (size,
//!    dimensions, `source`, `length`, `original`).
//! 3. Each metadata file with a known video, audio or manifest extension (and
//!    not `private`) becomes a format pointing at
//!    `https://archive.org/download/ID/FILE`. Derivatives are attached to the
//!    playlist entry they were derived from through `original`. Files of
//!    audio extensions get `vcodec: none`.
//!
//! Formats of one entry are ordered worst to best (originals above
//! derivatives, then height, then size) and numbered `0, 1, 2...` after
//! sorting, as yt-dlp does.
//!
//! # What you get
//!
//! - One playable file (or a `/details/ID/FILE` URL): an
//!   [`Extracted::Video`] whose id is `ID` (whole item) or `ID/FILE`, with
//!   `uploader`, `upload_date` (from `publicdate`, falling back to
//!   `addeddate`), thumbnail (a file whose format is `Thumbnail`), duration
//!   (the file's `length`) and description.
//! - Several playable files: an [`Extracted::Playlist`] of at most
//!   `Context::max_entries` entries, each pointing at its
//!   `/details/ID/FILE` URL, which extracts as a single video.
//!
//! # Failures
//!
//! - The embed page has no `<play-av playlist>`: `Unable to extract playlist
//!   data from the embed page` (item removed, restricted or not media).
//! - Playable list is empty: `No playable media found in this item`.
//! - Every file lacks a downloadable URL: yt-dlp's `No video formats found`.
//! - HTTP errors from either request surface as [`Error::Http`].
//!
//! When the site changes, check first that the embed page still carries
//! `<play-av playlist=...>` and that `/metadata/ID` still returns
//! `metadata` and `files`; these two documents are the whole contract.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::html;
use crate::http::Request;
use crate::model::{Entry, Extracted, Format, Info, Playlist, NO_CODEC};
use crate::scrape::{
    clean_html, finish_ordered, get_json, get_text, new_info, str_at, u32_at,
    u64_at,
};
use crate::url::{form_decode, percent_encode, Url};
use crate::util::{parse_duration, unified_date};
use serde_json::Value;

/// The media archive website extractor: `https://archive.org/details/ID[/file]` and
/// `https://archive.org/embed/ID`. See the [module documentation](self).
pub struct ArchiveOrg;

/// The instance `build.rs` registers; the registry asks it [`ArchiveOrg::suitable`]
/// before [`generic`](super::generic) gets a chance.
pub static EXTRACTOR: ArchiveOrg = ArchiveOrg;

/// `extractor_key` reported in [`Info`] and in errors.
const KEY: &str = "ArchiveOrg";
/// Extensions yt-dlp treats as video (`utils.KNOWN_EXTENSIONS`).
const VIDEO_EXTS: &[&str] = &[
    "3g2", "3gp", "f4v", "mk3d", "divx", "mpg", "ogv", "m4v", "wmv", "avi", "flv", "mkv", "mov",
    "mp4", "webm",
];
/// Extensions treated as audio-only: such formats get `vcodec: none`.
const AUDIO_EXTS: &[&str] = &[
    "aac", "ape", "asf", "f4a", "f4b", "m4b", "m4r", "oga", "ogx", "spx", "vorbis", "wma", "weba",
    "aiff", "alac", "flac", "m4a", "mka", "mp3", "ogg", "opus", "wav",
];
/// Manifest extensions: kept as formats, expanded later by the core.
const MANIFEST_EXTS: &[&str] = &["f4f", "f4m", "m3u8", "smil", "mpd"];

/// The item identifier, plus `/FILE` when the URL names one file of the item,
/// percent- and plus-decoded as yt-dlp does. `None` when `url` is not an
/// `archive.org` `/details/` or `/embed/` URL.
///
/// # Examples
///
/// ```
/// use telluride::extractor::archiveorg::video_id;
/// use telluride::url::Url;
///
/// let item = Url::parse("https://archive.org/details/Cdromics-pc-win-games").unwrap();
/// assert_eq!(video_id(&item).as_deref(), Some("Cdromics-pc-win-games"));
///
/// let file = Url::parse("https://archive.org/details/ITEM/my%20song.mp3").unwrap();
/// assert_eq!(video_id(&file).as_deref(), Some("ITEM/my song.mp3"));
///
/// let other = Url::parse("https://archive.org/search?query=x").unwrap();
/// assert_eq!(video_id(&other), None);
/// ```
pub fn video_id(url: &Url) -> Option<String> {
    if !matches!(url.scheme.as_str(), "http" | "https") || url.bare_host() != "archive.org" {
        return None;
    }
    let rest = url
        .path
        .strip_prefix("/details/")
        .or_else(|| url.path.strip_prefix("/embed/"))?;
    (!rest.is_empty()).then(|| form_decode(rest))
}

/// The JSON array in the `playlist` attribute of the embed page's `<play-av>`
/// tag: one object per playable file, with `orig` (the file name in the item)
/// and `title`. `None` when the tag or attribute is missing or is not a JSON
/// array, which the caller reports as an unextractable page.
///
/// # Examples
///
/// ```
/// use telluride::extractor::archiveorg::playlist_data;
///
/// let page = r#"<play-av playlist='[{"orig":"a.mp3","title":"A"}]'></play-av>"#;
/// let list = playlist_data(page).unwrap();
/// assert_eq!(list[0]["orig"], "a.mp3");
///
/// assert!(playlist_data("<html>no player</html>").is_none());
/// ```
pub fn playlist_data(embed_page: &str) -> Option<Vec<Value>> {
    let tag = crate::re!(r#"(?is)<play-av\b(?:[^>'"]|'[^']*'|"[^"]*")*>"#).find(embed_page)?;
    let json = html::attr(tag.as_str(), "playlist")?;
    serde_json::from_str::<Vec<Value>>(&json).ok()
}

/// A playlist entry being assembled from the embed list and the metadata files.
struct Entryish {
    orig: String,
    track: Option<String>,
    formats: Vec<Format>,
    thumbnail: Option<String>,
    title: Option<String>,
    duration: Option<u64>,
    description: Option<String>,
}

fn is_known_ext(ext: &str) -> bool {
    VIDEO_EXTS.contains(&ext) || AUDIO_EXTS.contains(&ext) || MANIFEST_EXTS.contains(&ext)
}

fn quote(name: &str) -> String {
    name.split('/').map(percent_encode).collect::<Vec<_>>().join("/")
}

/// One metadata file as a format, or `None` for unknown extensions and `private` files.
fn file_format(identifier: &str, f: &Value, name: &str) -> Option<Format> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    if !is_known_ext(&ext) || f.get("private").is_some_and(|p| p.as_bool() == Some(true) || p.as_str() == Some("true")) {
        return None;
    }
    let url = format!("https://archive.org/download/{identifier}/{}", quote(name));
    let mut fmt = crate::scrape::format_from_url("", &url);
    fmt.ext = ext.clone();
    fmt.protocol = Some("https".into());
    fmt.width = u32_at(f, &["width"]);
    fmt.height = u32_at(f, &["height"]);
    fmt.filesize = u64_at(f, &["size"]);
    fmt.format_note = str_at(f, &["source"]);
    if AUDIO_EXTS.contains(&ext.as_str()) {
        fmt.vcodec = NO_CODEC.into();
    }
    Some(fmt)
}

/// Attaches each metadata file to its entry: directly by name, or through its
/// `original` (a derivative such as an `.ogg` made from the uploaded `.wav`).
fn apply_files(identifier: &str, files: &[Value], entries: &mut [Entryish]) {
    for f in files {
        let Some(name) = str_at(f, &["name"]) else { continue };
        let idx = entries
            .iter()
            .position(|e| e.orig == name)
            .or_else(|| str_at(f, &["original"]).and_then(|o| entries.iter().position(|e| e.orig == o)));
        let Some(idx) = idx else { continue };
        let entry = &mut entries[idx];
        if entry.orig == name {
            entry.title = str_at(f, &["title"]).or_else(|| Some(name.clone()));
            entry.duration = str_at(f, &["length"]).and_then(|l| parse_duration(&l));
            entry.description = f.get("description").and_then(desc_text);
        }
        if str_at(f, &["format"]).as_deref() == Some("Thumbnail") {
            entry.thumbnail = Some(format!("https://archive.org/download/{identifier}/{name}"));
        }
        if let Some(fmt) = file_format(identifier, f, &name) {
            entry.formats.push(fmt);
        }
    }
}

fn desc_text(v: &Value) -> Option<String> {
    let raw = match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
        _ => return None,
    };
    let cleaned = clean_html(&raw);
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Orders an entry's formats worst to best (originals above derivatives, then
/// height and size) and numbers them like yt-dlp does after sorting.
fn finalize_formats(formats: &mut [Format]) {
    formats.sort_by_key(|f| {
        (
            f.format_note.as_deref() == Some("original"),
            f.height.unwrap_or(0),
            f.filesize.unwrap_or(0),
        )
    });
    for (i, f) in formats.iter_mut().enumerate() {
        f.format_id = i.to_string();
    }
}

fn entry_info(identifier: &str, e: Entryish, page: &str) -> Info {
    let mut info = new_info("archive.org", KEY, &format!("{identifier}/{}", e.orig), e.title.as_deref().or(e.track.as_deref()).unwrap_or(&e.orig), page);
    info.formats = e.formats;
    info.thumbnail = e.thumbnail;
    info.duration = e.duration;
    info.description = e.description;
    info
}

impl Extractor for ArchiveOrg {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let full = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let (identifier, entry_id) = full.split_once('/').map_or((full.as_str(), ""), |(a, b)| (a, b));
        let embed = get_text(ctx.fetcher, &format!("https://archive.org/embed/{identifier}"))?;
        let playlist = playlist_data(&embed)
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract playlist data from the embed page"))?;
        let mut entries: Vec<Entryish> = playlist
            .iter()
            .filter_map(|p| {
                let orig = str_at(p, &["orig"])?;
                (entry_id.is_empty() || orig == entry_id).then(|| Entryish {
                    orig,
                    track: str_at(p, &["title"]),
                    formats: Vec::new(),
                    thumbnail: None,
                    title: None,
                    duration: None,
                    description: None,
                })
            })
            .collect();
        let metadata = get_json(ctx.fetcher, &Request::get(format!("https://archive.org/metadata/{identifier}")))?;
        let m = metadata.get("metadata").cloned().unwrap_or(Value::Null);
        let identifier = str_at(&m, &["identifier"]).unwrap_or_else(|| identifier.to_string());
        if let Some(files) = metadata.get("files").and_then(Value::as_array) {
            apply_files(&identifier, files, &mut entries);
        }
        entries.iter_mut().for_each(|e| finalize_formats(&mut e.formats));
        let page = format!("https://archive.org/details/{identifier}");
        let top_title = str_at(&m, &["title"]);
        let top_desc = m.get("description").and_then(desc_text);
        let uploader = str_at(&m, &["uploader"]).or_else(|| str_at(&m, &["adder"]));
        let date = str_at(&m, &["publicdate"])
            .or_else(|| str_at(&m, &["addeddate"]))
            .and_then(|d| unified_date(&d));
        match entries.len() {
            0 => Err(Error::extractor(KEY, "No playable media found in this item")),
            1 => {
                let e = entries.remove(0);
                let mut info = entry_info(&identifier, e, &page);
                if entry_id.is_empty() {
                    info.id = identifier.clone();
                    if let Some(t) = top_title {
                        info.title = t;
                    }
                    info.description = top_desc.or(info.description);
                }
                info.uploader = uploader;
                info.upload_date = date;
                finish_ordered(KEY, info)
            }
            _ => Ok(Extracted::Playlist(Playlist {
                kind: "playlist".into(),
                title: top_title.unwrap_or_else(|| identifier.clone()),
                extractor: KEY.into(),
                entries: entries
                    .into_iter()
                    .take(ctx.max_entries)
                    .map(|e| {
                        let id = format!("{identifier}/{}", e.orig);
                        let url = format!("https://archive.org/details/{identifier}/{}", quote(&e.orig));
                        Entry {
                            title: e.title.or(e.track).unwrap_or_else(|| e.orig.clone()),
                            webpage_url: url.clone(),
                            url,
                            id,
                            thumbnail: e.thumbnail,
                            duration: e.duration,
                            ..Entry::default()
                        }
                    })
                    .collect(),
            })),
        }
    }
}
