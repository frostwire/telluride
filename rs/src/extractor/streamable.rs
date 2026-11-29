//! Streamable (`streamable.com`), ported from yt-dlp's `streamable.py`.
//! Uses the ajax API because the public one omits titles and durations.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Extracted, Format};
use crate::scrape::{
    date_from_timestamp, f64_at, finish, get_json, new_info, str_at, u32_at, u64_at, url_or_none,
};
use crate::url::Url;

/// `https://streamable.com/ID`, `/e/ID`, `/s/ID/...`.
pub struct Streamable;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Streamable = Streamable;

const KEY: &str = "Streamable";

/// The video id, as yt-dlp's `_VALID_URL` captures it.
pub fn video_id(url: &Url) -> Option<String> {
    if url.host != "streamable.com" || !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    crate::re!(r"^/(?:[es]/)?(\w+)")
        .captures(&url.path)
        .map(|c| c[1].to_string())
}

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
        let mut info = new_info("streamable", KEY, &id, &title, &format!("https://streamable.com/{id}"));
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
