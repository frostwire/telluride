//! The social media website video pins, through the unauthenticated pin resource API.
//!
//! Ported from yt-dlp's `pinterest.py` (`PinterestIE`); see `docs/PORTED.tsv`.
//!
//! # URLs handled
//!
//! `https://www.pinterest.com/pin/ID/` and the same on any country domain (`pinterest.de`,
//! `pinterest.co.uk`, `br.pinterest.com`, ...), with an optional slug (`/pin/some-title--ID/`).
//! Boards and collections are not handled.
//!
//! # How it extracts
//!
//! One GET of `https://www.pinterest.com/resource/PinResource/get/` with the pin id in the
//! `data` query parameter. The answer's `videos.video_list` (or the first video block of a
//! story pin) lists the files: MP4s become direct formats, HLS playlists are expanded into
//! their variants. A pin that embeds an external player (and was not uploaded by the user) is
//! delegated to the extractor for that embed's URL.
//!
//! # Failure modes
//!
//! A removed or private pin, or one without video, gives `Unable to extract the pin data` or
//! `No video formats found`. The social media website may also answer `403`/`429` to datacenter addresses;
//! that surfaces as [`Error::Http`].
//!
//! # What `Info` contains
//!
//! `id`, `title` (title, grid title or the id), `description`, `uploader` (the attributed
//! account's full name), `upload_date`, `duration`, the original image as `thumbnail`, and
//! `webpage_url` `https://www.pinterest.com/pin/ID/`.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::pinterest::{pin_id, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let u = Url::parse("https://www.pinterest.de/pin/my-clip--1234567890/").unwrap();
//! assert_eq!(pin_id(&u).as_deref(), Some("1234567890"));
//! assert!(EXTRACTOR.suitable(&u));
//!
//! let board = Url::parse("https://www.pinterest.com/someone/some-board/").unwrap();
//! assert!(!EXTRACTOR.suitable(&board));
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::Extracted;
use crate::scrape::{
    delegate, f64_at, finish, format_from_url, get_json, json_get, new_info, str_at, u32_at, url_or_none,
};
use crate::url::{percent_encode, Url};
use serde_json::{json, Value};

/// The extractor for the social media website pin URLs on any country domain.
pub struct Pinterest;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Pinterest = Pinterest;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "Pinterest";

/// The numeric pin id of a pin URL, per yt-dlp's `_VALID_URL`; `None` for any other URL.
///
/// # Examples
///
/// ```
/// use telluride::extractor::pinterest::pin_id;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://pinterest.com/pin/987654321/").unwrap();
/// assert_eq!(pin_id(&u).as_deref(), Some("987654321"));
/// ```
pub fn pin_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:[^/]+\.)?pinterest\.(?:com|fr|de|ch|jp|cl|ca|it|co\.uk|nz|ru|com\.au|at|pt|co\.kr|es|com\.mx|dk|ph|th|com\.uy|co|nl|info|kr|ie|vn|com\.vn|ec|mx|in|pe|co\.at|hu|co\.in|co\.nz|id|com\.ec|com\.py|tw|be|uk|com\.bo|com\.pe)/pin/(?:[\w-]+--)?(\d+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// The `video_list` map (format id to file) of a pin: the plain video field, or the first video
/// block of a story pin's pages.
fn video_list(data: &Value) -> Option<&serde_json::Map<String, Value>> {
    json_get(data, &["videos", "video_list"]).and_then(Value::as_object).or_else(|| {
        let pages = json_get(data, &["story_pin_data", "pages"])?.as_array()?;
        pages
            .iter()
            .flat_map(|p| p.get("blocks").and_then(Value::as_array).into_iter().flatten())
            .find_map(|b| json_get(b, &["video", "video_list"]).and_then(Value::as_object))
    })
}

impl Extractor for Pinterest {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        pin_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = pin_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let options = json!({"options": {"field_set_key": "unauth_react_main_pin", "id": id}});
        let api = format!(
            "https://www.pinterest.com/resource/PinResource/get/?data={}",
            percent_encode(&options.to_string())
        );
        let req = Request::get(api).header("X-Pinterest-PWS-Handler", "www/[username].js");
        let answer = get_json(ctx.fetcher, &req)?;
        let data = json_get(&answer, &["resource_response", "data"])
            .filter(|d| d.is_object())
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract the pin data"))?;
        let domain = str_at(data, &["domain"]).unwrap_or_default();
        if !domain.eq_ignore_ascii_case("uploaded by user") {
            if let Some(src) = str_at(data, &["embed", "src"]) {
                return delegate(ctx, KEY, &src);
            }
        }
        let mut formats = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut duration = None;
        for (format_id, f) in video_list(data).into_iter().flatten() {
            let Some(u) = str_at(f, &["url"]).and_then(|u| url_or_none(&u)) else { continue };
            if seen.contains(&u) {
                continue;
            }
            seen.push(u.clone());
            duration = f64_at(f, &["duration"]).map(|d| (d / 1000.0) as u64);
            if format_id.to_ascii_lowercase().contains("hls") || u.ends_with(".m3u8") {
                formats.extend(crate::scrape::hls_formats(ctx.fetcher, &u, format_id, false));
            } else {
                let mut fmt = format_from_url(format_id, &u);
                fmt.ext = "mp4".into();
                fmt.width = u32_at(f, &["width"]);
                fmt.height = u32_at(f, &["height"]);
                formats.push(fmt);
            }
        }
        let title = ["title", "grid_title"]
            .iter()
            .find_map(|k| str_at(data, &[k]))
            .unwrap_or_else(|| id.clone());
        let mut info = new_info("Pinterest", KEY, &id, &title, &format!("https://www.pinterest.com/pin/{id}/"));
        info.formats = formats;
        info.duration = duration;
        info.description = str_at(data, &["seo_description"]).or_else(|| str_at(data, &["description"]));
        info.upload_date = str_at(data, &["created_at"]).and_then(|d| crate::scrape::text_date(&d));
        info.uploader = str_at(data, &["closeup_attribution", "full_name"]);
        info.thumbnail = str_at(data, &["images", "orig", "url"]);
        finish(KEY, info)
    }
}
