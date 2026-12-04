//! The photo and video website videos, through the photo and video website's public REST API.
//!
//! Ported from yt-dlp's `flickr.py`; see `docs/PORTED.tsv`.
//!
//! # URLs handled
//!
//! `https://www.flickr.com/photos/USER/ID` (also `secure.flickr.com` and without `www.`), where
//! `USER` is a user path alias or NSID. Photos that are not videos are refused. Albums, groups
//! and galleries are not handled.
//!
//! # How it extracts
//!
//! 1. `hermes_error_beacon.gne` publishes the site's own public API key (`site_key`).
//! 2. `flickr.photos.getInfo` says whether the photo is a video and gives its title,
//!    description, owner, upload date, views and secret.
//! 3. `flickr.video.getStreamInfo` (with the secret) lists the MP4 streams and the HLS master.
//!    Streams are ordered by yt-dlp's quality ranking (`PREFERENCE`, worst first); HLS is
//!    expanded into its variants.
//!
//! # Failure modes
//!
//! A private or removed photo makes the API answer `stat: fail`, reported as
//! `[Flickr] <API message>`; a photo that is not a video gives `[Flickr] not a video`.
//!
//! # What `Info` contains
//!
//! `id`, `title`, `description`, `uploader` (real name), `upload_date`, `duration`,
//! `view_count`, and the stream formats ordered worst to best.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::flickr::{photo_id, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let u = Url::parse("https://www.flickr.com/photos/some_user/53012345678/in/photostream/").unwrap();
//! assert_eq!(photo_id(&u).as_deref(), Some("53012345678"));
//! assert!(EXTRACTOR.suitable(&u));
//!
//! let home = Url::parse("https://www.flickr.com/photos/some_user/").unwrap();
//! assert!(!EXTRACTOR.suitable(&home));
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::Extracted;
use crate::scrape::{finish_ordered, format_from_url, get_json, json_get, new_info, str_at, u64_at, url_or_none};
use crate::url::{percent_encode, Url};
use serde_json::Value;

/// The extractor for the photo and video website photo-page URLs.
pub struct Flickr;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Flickr = Flickr;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "Flickr";
/// Stream types in yt-dlp's quality order, worst first; unknown types rank below all of them.
const PREFERENCE: [&str; 10] =
    ["288p", "iphone_wifi", "100", "300", "700", "360p", "appletv", "720p", "1080p", "orig"];

/// The numeric photo id of a photo-page URL, per yt-dlp's `_VALID_URL`; `None` for any other URL.
///
/// # Examples
///
/// ```
/// use telluride::extractor::flickr::photo_id;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://flickr.com/photos/me/12345").unwrap();
/// assert_eq!(photo_id(&u).as_deref(), Some("12345"));
/// ```
pub fn photo_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:www\.|secure\.)?flickr\.com/photos/[\w\-_@]+/(\d+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// One the photo and video website REST call (`flickr.<method>`). A `stat` other than `ok` becomes an
/// [`Error::Extractor`] carrying the API's own message.
fn call_api(ctx: &Context<'_>, method: &str, photo: &str, key: &str, secret: Option<&str>) -> Result<Value> {
    let mut url = format!(
        "https://api.flickr.com/services/rest?photo_id={photo}&method=flickr.{method}&api_key={}&format=json&nojsoncallback=1",
        percent_encode(key)
    );
    if let Some(s) = secret {
        url.push_str(&format!("&secret={}", percent_encode(s)));
    }
    let data = get_json(ctx.fetcher, &Request::get(url))?;
    if str_at(&data, &["stat"]).as_deref() != Some("ok") {
        let msg = str_at(&data, &["message"]).unwrap_or_else(|| "the API call failed".into());
        return Err(Error::extractor(KEY, msg));
    }
    Ok(data)
}

/// Position of a stream type in [`PREFERENCE`], or -1 when unknown.
fn rank(stream_type: &str) -> i32 {
    PREFERENCE.iter().position(|p| *p == stream_type).map_or(-1, |i| i as i32)
}

impl Extractor for Flickr {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        photo_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = photo_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let beacon = get_json(ctx.fetcher, &Request::get("https://www.flickr.com/hermes_error_beacon.gne"))?;
        let key = str_at(&beacon, &["site_key"]).ok_or_else(|| Error::extractor(KEY, "Unable to extract the API key"))?;
        let info = call_api(ctx, "photos.getInfo", &id, &key, None)?;
        let photo = info.get("photo").filter(|p| p.is_object()).ok_or_else(|| Error::extractor(KEY, "Unable to extract the photo info"))?;
        if str_at(photo, &["media"]).as_deref() != Some("video") {
            return Err(Error::extractor(KEY, "not a video"));
        }
        let secret = str_at(photo, &["secret"]).ok_or_else(|| Error::extractor(KEY, "Unable to extract the photo secret"))?;
        let streams = call_api(ctx, "video.getStreamInfo", &id, &key, Some(&secret))?;
        let mut ranked: Vec<(i32, Vec<crate::model::Format>)> = Vec::new();
        for s in json_get(&streams, &["streams", "stream"]).and_then(Value::as_array).into_iter().flatten() {
            let ty = match s.get("type") {
                Some(Value::String(t)) => t.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => "None".into(),
            };
            let Some(stream_url) = str_at(s, &["_content"]).and_then(|u| url_or_none(&u)) else { continue };
            let formats = if ty == "hls" {
                crate::scrape::hls_formats(ctx.fetcher, &stream_url, "hls", false)
            } else {
                let mut f = format_from_url(&ty, &stream_url);
                f.ext = "mp4".into();
                vec![f]
            };
            ranked.push((rank(&ty), formats));
        }
        ranked.sort_by_key(|(r, _)| *r);
        let title = json_get(photo, &["title", "_content"]).and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(&id).to_string();
        let mut out = new_info("Flickr", KEY, &id, &title, &url.to_string());
        out.formats = ranked.into_iter().flat_map(|(_, f)| f).collect();
        out.description = json_get(photo, &["description", "_content"]).and_then(Value::as_str).filter(|d| !d.is_empty()).map(str::to_string);
        out.upload_date = u64_at(photo, &["dateuploaded"]).map(|t| crate::scrape::date_from_timestamp(t as i64));
        out.duration = u64_at(photo, &["video", "duration"]);
        out.view_count = u64_at(photo, &["views"]);
        out.uploader = str_at(photo, &["owner", "realname"]);
        finish_ordered(KEY, out)
    }
}
