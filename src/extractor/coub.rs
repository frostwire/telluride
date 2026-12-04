//! The clip website (`coub.com`) looped clips.
//!
//! Ported from yt-dlp's `coub.py` (`CoubIE`; see `docs/PORTED.tsv`). The
//! `coub:` URL scheme is not supported.
//!
//! # URLs handled
//!
//! [`video_id`] accepts `https://coub.com/view/ID`, `/embed/ID`,
//! `/coubs/ID` and the legacy Flash player URL
//! `https://c-cdn.coub.com/fb-player.swf?...coubID=ID`. The id is lowercase
//! letters and digits.
//!
//! # How extraction works
//!
//! One request to the public API, `https://coub.com/api/v2/coubs/ID.json`.
//! A clip website is a muted looping video plus a separate audio track, so the
//! formats are not merged: `file_versions.html5.video.{low,med,high,higher}`
//! become video-only formats (`html5-video-QUALITY`),
//! `file_versions.html5.audio.*` audio-only ones (`html5-audio-QUALITY`),
//! and the `iphone` and `mobile.audio_url` links are added as extras.
//!
//! # What you get
//!
//! Title, thumbnail (`picture`), `duration`, `upload_date`, `uploader`
//! (channel title) and `view_count`, with those video-only/audio-only formats
//! (`filesize` from the API's `size`).
//!
//! # Failures
//!
//! A non-JSON answer is [`Error::Http`] with the status (404 for removed
//! clips); a JSON `error` field becomes `coub said: ...`; a record without a
//! title is `Unable to extract title`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Extracted, Format, NO_CODEC};
use crate::scrape::{
    f64_at, finish, json_get, json_with_status, new_info, str_at, u64_at, url_or_none,
};
use crate::url::Url;
use crate::util::unified_date;
use serde_json::Value;

/// The clip website extractor. See the [module documentation](self).
pub struct Coub;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Coub = Coub;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Coub";
/// The html5 quality ladder the API offers, worst to best.
const QUALITIES: [&str; 4] = ["low", "med", "high", "higher"];

/// The clip id, as yt-dlp's `_VALID_URL` captures it; `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::coub::video_id;
/// use telluride::url::Url;
///
/// let url = Url::parse("http://coub.com/view/5hgox").unwrap();
/// assert_eq!(video_id(&url).as_deref(), Some("5hgox"));
///
/// let embed = Url::parse("https://coub.com/embed/5hgox?muted=true").unwrap();
/// assert_eq!(video_id(&embed).as_deref(), Some("5hgox"));
///
/// assert_eq!(video_id(&Url::parse("https://coub.com/community/art").unwrap()), None);
/// ```
pub fn video_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:coub\.com/(?:view|embed|coubs)/|c-cdn\.coub\.com/fb-player\.swf\?.*\bcoub(?:ID|id)=)([\da-z]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// Video-only and audio-only formats of `file_versions.html5`.
fn html5_formats(file_versions: &Value) -> Vec<Format> {
    let mut out = Vec::new();
    for kind in ["video", "audio"] {
        let Some(items) = json_get(file_versions, &["html5", kind]).and_then(Value::as_object)
        else {
            continue;
        };
        for quality in QUALITIES {
            let Some(item) = items.get(quality).filter(|i| i.is_object()) else {
                continue;
            };
            let Some(url) = str_at(item, &["url"]) else {
                continue;
            };
            let mut f = crate::scrape::format_from_url(&format!("html5-{kind}-{quality}"), &url);
            f.filesize = u64_at(item, &["size"]);
            if kind == "audio" {
                f.vcodec = NO_CODEC.into();
            } else {
                f.acodec = NO_CODEC.into();
            }
            out.push(f);
        }
    }
    out
}

/// The `iphone` combined file and the mobile audio link, when present.
fn extra_formats(file_versions: &Value) -> Vec<Format> {
    let mut out = Vec::new();
    if let Some(u) = str_at(file_versions, &["iphone", "url"]) {
        out.push(crate::scrape::format_from_url("iphone", &u));
    }
    if let Some(u) = str_at(file_versions, &["mobile", "audio_url"]) {
        let mut f = crate::scrape::format_from_url("mobile-audio", &u);
        f.vcodec = NO_CODEC.into();
        out.push(f);
    }
    out
}

impl Extractor for Coub {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        video_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = video_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let api = format!("https://coub.com/api/v2/coubs/{id}.json");
        let (status, body) = json_with_status(ctx.fetcher, &Request::get(&api))?;
        let Some(coub) = body else {
            return Err(Error::Http { status, url: api });
        };
        if let Some(err) = str_at(&coub, &["error"]) {
            return Err(Error::extractor(KEY, format!("coub said: {err}")));
        }
        let title = str_at(&coub, &["title"])
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let fv = coub.get("file_versions").cloned().unwrap_or(Value::Null);
        let mut info = new_info("Coub", KEY, &id, &title, &format!("https://coub.com/view/{id}"));
        info.formats = html5_formats(&fv);
        info.formats.extend(extra_formats(&fv));
        info.thumbnail = str_at(&coub, &["picture"]).and_then(|t| url_or_none(&t));
        info.duration = f64_at(&coub, &["duration"]).map(|d| d as u64);
        info.upload_date = str_at(&coub, &["published_at"])
            .or_else(|| str_at(&coub, &["created_at"]))
            .and_then(|d| unified_date(&d));
        info.uploader = str_at(&coub, &["channel", "title"]);
        info.view_count = u64_at(&coub, &["views_count"]).or_else(|| u64_at(&coub, &["views_increase_count"]));
        finish(KEY, info)
    }
}
