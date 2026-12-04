//! The video website videos: `streamable.com/ID`, `/e/ID` and `/s/ID/...`.
//!
//! Ported from yt-dlp's `streamable.py` (`StreamableIE`; see
//! `docs/PORTED.tsv`).
//!
//! # URLs handled
//!
//! [`video_id`] accepts `http`/`https` URLs on exactly `streamable.com` (not
//! `www.`) whose path is `/ID`, `/e/ID` (embed) or `/s/ID/...` (share link).
//! The id is the first run of word characters after the optional `e/`/`s/`.
//!
//! # How extraction works
//!
//! One request to the ajax API, `https://ajax.streamable.com/videos/ID`,
//! because the public API omits titles and durations. `status` must be `2`
//! (ready). Each entry of `files` (`mp4`, `mp4-mobile`, ...) becomes an MP4
//! format with width, height, size, frame rate (floored), video bitrate and,
//! when the API knows them, the codec names.
//!
//! # What you get
//!
//! Title (the video website title when the clip came from the video website), description,
//! thumbnail, `uploader`, `upload_date` (from `date_added`), `duration`,
//! `view_count`, and `webpage_url` `https://streamable.com/ID`.
//!
//! # Failures
//!
//! `This video is currently unavailable. It may still be uploading or
//! processing.` for any status other than 2 (including removed clips);
//! `Unable to extract title`; HTTP errors from the API; and yt-dlp's `No
//! video formats found` for an empty `files`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Extracted, Format};
use crate::scrape::{
    date_from_timestamp, f64_at, finish, get_json, new_info, str_at, u32_at, u64_at, url_or_none,
};
use crate::url::Url;

/// The video website extractor. See the [module documentation](self).
pub struct Streamable;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Streamable = Streamable;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Streamable";

/// The video id, as yt-dlp's `_VALID_URL` captures it; `None` for other hosts
/// (including `www.streamable.com`), schemes and the empty path.
///
/// # Examples
///
/// ```
/// use telluride::extractor::streamable::video_id;
/// use telluride::url::Url;
///
/// let page = Url::parse("https://streamable.com/dnd1").unwrap();
/// assert_eq!(video_id(&page).as_deref(), Some("dnd1"));
///
/// let embed = Url::parse("https://streamable.com/e/dnd1").unwrap();
/// assert_eq!(video_id(&embed).as_deref(), Some("dnd1"));
///
/// let share = Url::parse("https://streamable.com/s/dnd1/abcdef").unwrap();
/// assert_eq!(video_id(&share).as_deref(), Some("dnd1"));
///
/// assert_eq!(video_id(&Url::parse("https://example.com/dnd1").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<String> {
    if url.bare_host() != "streamable.com" || !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    crate::re!(r"^/(?:[es]/)?(\w+)")
        .captures(&url.path)
        .map(|c| c[1].to_string())
}

/// One `files` entry as an MP4 format (frame rate floored, bitrate in kbit/s).
fn file_format(key: &str, f: &serde_json::Value) -> Option<Format> {
    let url = url_or_none(f.get("url")?.as_str()?)?;
    let mut fmt = crate::scrape::format_from_url(key, &url);
    fmt.ext = "mp4".into();
    fmt.width = u32_at(f, &["width"]);
    fmt.height = u32_at(f, &["height"]);
    fmt.filesize = u64_at(f, &["size"]);
    fmt.fps = f64_at(f, &["framerate"]).map(f64::floor);
    fmt.vbr = f64_at(f, &["bitrate"]).map(|b| b / 1000.0);
    if let Some(v) = str_at(f, &["input_metadata", "video_codec_name"]) {
        fmt.vcodec = v;
    }
    if let Some(a) = str_at(f, &["input_metadata", "audio_codec_name"]) {
        fmt.acodec = a;
    }
    Some(fmt)
}

impl Extractor for Streamable {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let video = get_json(
            ctx.fetcher,
            &Request::get(format!("https://ajax.streamable.com/videos/{id}")),
        )?;
        if u64_at(&video, &["status"]) != Some(2) {
            return Err(Error::extractor(
                KEY,
                "This video is currently unavailable. It may still be uploading or processing.",
            ));
        }
        let title = str_at(&video, &["reddit_title"])
            .or_else(|| str_at(&video, &["title"]))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let mut info = new_info("Streamable", KEY, &id, &title, &format!("https://streamable.com/{id}"));
        if let Some(files) = video.get("files").and_then(|f| f.as_object()) {
            info.formats = files.iter().filter_map(|(k, f)| file_format(k, f)).collect();
        }
        info.description = str_at(&video, &["description"]);
        info.thumbnail = str_at(&video, &["thumbnail_url"]).and_then(|t| url_or_none(&t));
        info.uploader = str_at(&video, &["owner", "user_name"]);
        info.upload_date = f64_at(&video, &["date_added"]).map(|t| date_from_timestamp(t as i64));
        info.duration = u64_at(&video, &["duration"]);
        info.view_count = u64_at(&video, &["plays"]);
        finish(KEY, info)
    }
}
