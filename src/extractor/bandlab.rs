//! The music website tracks, posts, revisions and embeds on `bandlab.com`.
//!
//! Ported from yt-dlp's `bandlab.py` (`BandlabIE`; see `docs/PORTED.tsv`).
//! `BandlabPlaylistIE` (albums and playlists) is not ported.
//!
//! # URLs handled
//!
//! [`classify`] returns `(id, kind)` where kind is the URL's own word:
//!
//! - `https://www.bandlab.com/track/ID`, `/post/ID`, `/revision/ID` with an id
//!   of hex digits, `-` and `_`;
//! - `https://www.bandlab.com/embed/?id=ID` (kind `embed`).
//!
//! The `revId`/`id` query parameters and `sharedKey` (private shares) are
//! honoured.
//!
//! # How extraction works
//!
//! Everything goes through the JSON API `https://www.bandlab.com/api/v1.3/`,
//! called with the web client's headers (`x-client-id: BandLab-Web`,
//! `x-client-version`, `referer`). Unless the URL already names a revision,
//! `posts/ID` is fetched first; a post that has a revision (inline, or by
//! `revisionId`) continues to `revisions/ID?edit=false`, whose
//! `mixdown.file` is the audio (an m4a). A post without a revision is
//! handled by its `type`: `Track` (`track.sample.audioUrl`) or `Video`
//! (`video.url`).
//!
//! # What you get
//!
//! One format: audio-only for revisions and tracks, a video file for video
//! posts (title is the caption cut to 72 characters). Plus `uploader`,
//! `view_count`, `upload_date`, `duration`, thumbnail and description where
//! the record has them.
//!
//! # Failures
//!
//! `No video formats found` when the record has no media URL, `Could not
//! extract data for post type ...` for post types other than Track/Video, and
//! HTTP errors from the API (private or deleted posts answer 4xx). If it
//! breaks, check the API version in the path and the client-id headers first.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Extracted, NO_CODEC};
use crate::scrape::{f64_at, finish, format_from_url, get_json, json_get, new_info, str_at, u64_at, url_or_none};
use crate::url::{percent_encode, Url};
use crate::util::unified_date;
use serde_json::Value;

/// The music website extractor. See the [module documentation](self).
pub struct BandLab;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: BandLab = BandLab;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Bandlab";

/// `(id, url type)` per yt-dlp's two `_VALID_URL`s; the type is `track`,
/// `post`, `revision` or `embed`. `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::bandlab::classify;
/// use telluride::url::Url;
///
/// let post = Url::parse("https://www.bandlab.com/post/21e88cd7-8282-ee11-a4a7-00155d4cb0e1").unwrap();
/// assert_eq!(
///     classify(&post),
///     Some(("21e88cd7-8282-ee11-a4a7-00155d4cb0e1".to_string(), "post".to_string()))
/// );
///
/// let embed = Url::parse("https://www.bandlab.com/embed/?id=ab12-cd34").unwrap();
/// assert_eq!(classify(&embed), Some(("ab12-cd34".to_string(), "embed".to_string())));
///
/// assert_eq!(classify(&Url::parse("https://www.bandlab.com/someartist").unwrap()), None);
/// ```
pub fn classify(url: &Url) -> Option<(String, String)> {
    let s = url.to_string();
    if let Some(c) = crate::re!(r"^https?://(?:www\.)?bandlab\.com/(track|post|revision)/([\da-f_-]+)").captures(&s) {
        return Some((c[2].to_string(), c[1].to_string()));
    }
    let c = crate::re!(r"^https?://(?:www\.)?bandlab\.com/embed/\?(?:[^#]*&)?id=([\da-f-]+)").captures(&s)?;
    Some((c[1].to_string(), "embed".to_string()))
}

/// GET `api/v1.3/{endpoint}/{id}` with the headers the web client sends.
fn call_api(ctx: &Context<'_>, endpoint: &str, id: &str, query: &str) -> Result<Value> {
    let url = if query.is_empty() {
        format!("https://www.bandlab.com/api/v1.3/{endpoint}/{id}")
    } else {
        format!("https://www.bandlab.com/api/v1.3/{endpoint}/{id}?{query}")
    };
    let req = Request::get(url)
        .header("accept", "application/json")
        .header("referer", "https://www.bandlab.com/")
        .header("x-client-id", "BandLab-Web")
        .header("x-client-version", "10.1.124");
    get_json(ctx.fetcher, &req)
}

/// Common audio result shared by revisions and tracks.
fn base_info(data: &Value, id: &str, title: Option<String>, url: &str, audio: Option<String>) -> Result<Extracted> {
    let audio = audio.ok_or_else(|| Error::extractor(KEY, "No video formats found"))?;
    let mut f = format_from_url("0", &audio);
    f.vcodec = NO_CODEC.into();
    let mut info = new_info("Bandlab", KEY, id, title.as_deref().unwrap_or(id), url);
    info.formats = vec![f];
    info.uploader = str_at(data, &["creator", "name"]);
    info.view_count = u64_at(data, &["counters", "plays"]);
    info.upload_date = str_at(data, &["createdOn"]).and_then(|d| unified_date(&d));
    finish(KEY, info)
}

fn truncated_caption(caption: &str) -> String {
    let flat = caption.replace('\n', " ");
    if flat.chars().count() > 72 {
        format!("{}...", flat.chars().take(69).collect::<String>())
    } else {
        flat
    }
}

/// A revision record: the mixdown file is the audio.
fn revision_result(rev: &Value, url: &str) -> Result<Extracted> {
    let id = str_at(rev, &["revisionId"]).or_else(|| str_at(rev, &["id"])).ok_or_else(|| Error::extractor(KEY, "Unable to extract the revision id"))?;
    let audio = str_at(rev, &["mixdown", "file"]).and_then(|u| url_or_none(&u));
    let mut out = base_info(rev, &id, str_at(rev, &["song", "name"]), url, audio)?;
    if let Extracted::Video(info) = &mut out {
        info.thumbnail = str_at(rev, &["song", "picture", "url"]);
        info.description = str_at(rev, &["description"]);
        info.duration = f64_at(rev, &["mixdown", "duration"]).map(|d| d as u64);
    }
    Ok(out)
}

/// A post without a revision: a `Track` sample or a `Video`.
fn post_result(post: &Value, url: &str) -> Result<Extracted> {
    let id = str_at(post, &["revisionId"]).or_else(|| str_at(post, &["id"])).ok_or_else(|| Error::extractor(KEY, "Unable to extract the post id"))?;
    match str_at(post, &["type"]).as_deref() {
        Some("Track") => {
            let audio = str_at(post, &["track", "sample", "audioUrl"]).and_then(|u| url_or_none(&u));
            let mut out = base_info(post, &id, str_at(post, &["track", "name"]), url, audio)?;
            if let Extracted::Video(info) = &mut out {
                info.description = str_at(post, &["caption"]);
                info.thumbnail = str_at(post, &["track", "picture", "original", "url"]).or_else(|| str_at(post, &["track", "picture", "url"]));
                info.duration = f64_at(post, &["track", "sample", "duration"]).map(|d| d as u64);
            }
            Ok(out)
        }
        Some("Video") => {
            let vid = str_at(post, &["id"]).unwrap_or(id);
            let title = str_at(post, &["caption"]).map(|c| truncated_caption(&c));
            let video_url = str_at(post, &["video", "url"]).and_then(|u| url_or_none(&u)).ok_or_else(|| Error::extractor(KEY, "No video formats found"))?;
            let mut info = new_info("Bandlab", KEY, &vid, title.as_deref().unwrap_or(&vid), url);
            info.formats = vec![format_from_url("0", &video_url)];
            info.description = str_at(post, &["caption"]);
            info.thumbnail = str_at(post, &["video", "picture", "url"]);
            info.duration = f64_at(post, &["video", "duration"]).map(|d| d as u64);
            info.uploader = str_at(post, &["creator", "name"]);
            info.view_count = u64_at(post, &["video", "counters", "plays"]);
            finish(KEY, info)
        }
        other => Err(Error::extractor(KEY, format!("Could not extract data for post type {other:?}"))),
    }
}

impl Extractor for BandLab {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let (display_id, url_type) = classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let page = url.to_string();
        let mut revision_id = ["revId", "id"].iter().find_map(|k| url.query_param(k));
        if url_type == "revision" {
            revision_id = Some(display_id.clone());
        }
        let mut revision = None;
        if revision_id.is_none() {
            let query = url.query_param("sharedKey").map(|k| format!("sharedKey={}", percent_encode(&k))).unwrap_or_default();
            let post = call_api(ctx, "posts", &display_id, &query)?;
            revision_id = str_at(&post, &["revisionId"]).or_else(|| str_at(&post, &["revision", "id"]));
            revision = json_get(&post, &["revision"]).filter(|r| r.is_object()).cloned();
            if revision.is_none() && revision_id.is_none() {
                return post_result(&post, &page);
            }
        }
        let revision = match revision {
            Some(r) => r,
            None => call_api(ctx, "revisions", revision_id.as_deref().unwrap_or(&display_id), "edit=false")?,
        };
        revision_result(&revision, &page)
    }
}
