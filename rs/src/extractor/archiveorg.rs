//! Internet Archive items (`archive.org/details/ID`, `/embed/ID`), ported
//! from yt-dlp's `archiveorg.py` (`ArchiveOrgIE`). The embeddable player
//! lists the playable files, the metadata API describes them; one playable
//! file gives a video, several give a playlist. Comments, subtitles and the
//! Wayback Machine extractors are not ported.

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

/// `https://archive.org/details/ID[/file]` and `https://archive.org/embed/ID`.
pub struct ArchiveOrg;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: ArchiveOrg = ArchiveOrg;

const KEY: &str = "ArchiveOrg";
const VIDEO_EXTS: &[&str] = &[
    "3g2", "3gp", "f4v", "mk3d", "divx", "mpg", "ogv", "m4v", "wmv", "avi", "flv", "mkv", "mov",
    "mp4", "webm",
];
const AUDIO_EXTS: &[&str] = &[
    "aac", "ape", "asf", "f4a", "f4b", "m4b", "m4r", "oga", "ogx", "spx", "vorbis", "wma", "weba",
    "aiff", "alac", "flac", "m4a", "mka", "mp3", "ogg", "opus", "wav",
];
const MANIFEST_EXTS: &[&str] = &["f4f", "f4m", "m3u8", "smil", "mpd"];

/// `identifier[/entry]`, percent- and plus-decoded as yt-dlp does.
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

/// The JSON of the `playlist` attribute of the embed page's `<play-av>`.
pub fn playlist_data(embed_page: &str) -> Option<Vec<Value>> {
    let tag = crate::re!(r#"(?is)<play-av\b(?:[^>'"]|'[^']*'|"[^"]*")*>"#).find(embed_page)?;
    let json = html::attr(tag.as_str(), "playlist")?;
    serde_json::from_str::<Vec<Value>>(&json).ok()
}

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
