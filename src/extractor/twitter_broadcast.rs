//! Social media website broadcasts: live streams and their replays.
//!
//! Ported from yt-dlp's `twitter.py` (`TwitterBroadcastIE`); see `docs/PORTED.tsv`. It reuses
//! the GraphQL and REST helpers of [`twitter`](super::twitter).
//!
//! # URLs handled
//!
//! `https://x.com/i/broadcasts/ID` and the same on `twitter.com`, `www.`, `m.` and `mobile.`
//! hosts. Posts (including the ones that carry a broadcast card) belong to
//! [`twitter`](super::twitter).
//!
//! # How it extracts
//!
//! 1. The `BroadcastQuery` GraphQL operation (guest token, see the twitter module) returns the
//!    broadcast object: state, title (`status`), user, start time, view count, images.
//! 2. `live_video_stream/status/MEDIA_KEY` on the REST API returns the HLS playlist address
//!    (`noRedirectPlaybackUrl`, else `location`).
//! 3. The playlist is expanded into its variants; when it is a single stream the broadcast's own
//!    width and height fill the gaps. Live broadcasts are flagged live so the HLS layer treats
//!    the playlist as open-ended.
//!
//! # Failure modes
//!
//! * Ended broadcasts whose replay is off: `[TwitterBroadcast] This broadcast is no longer
//!   available`.
//! * Not yet started: `This broadcast is scheduled to start later` / `has not yet started`.
//! * Geo-blocked stream: `This video is not available from your location due to geo
//!   restriction`.
//!
//! # What `Info` contains
//!
//! `id` (the broadcast id), `title` (the status text, or `<name> - X Broadcast`), `uploader`,
//! `view_count`, `upload_date`, `thumbnail`, and the HLS formats.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::twitter_broadcast::{broadcast_id, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let u = Url::parse("https://x.com/i/broadcasts/1OyKAYWPRrWKb").unwrap();
//! assert_eq!(broadcast_id(&u).as_deref(), Some("1OyKAYWPRrWKb"));
//! assert!(EXTRACTOR.suitable(&u));
//!
//! let tweet = Url::parse("https://x.com/someone/status/1234567890").unwrap();
//! assert!(!EXTRACTOR.suitable(&tweet));
//! ```

use super::twitter::{call_api, call_graphql, API_BASE};
use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::model::Extracted;
use crate::scrape::{clean_html, finish, hls_formats, json_get, new_info, str_at, url_or_none};
use crate::url::Url;
use crate::util::unified_date;
use serde_json::Value;

/// The extractor for broadcast URLs (`/i/broadcasts/ID`).
pub struct TwitterBroadcast;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: TwitterBroadcast = TwitterBroadcast;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "TwitterBroadcast";
/// The `extractor` name reported in the output (yt-dlp's `IE_NAME`).
const NAME: &str = "twitter:broadcast";
/// GraphQL operation path (`<persisted-query id>/<operation name>`) of the broadcast query.
const ENDPOINT: &str = "0THBwNgta8LrS-cno61adw/BroadcastQuery";

/// The broadcast id of a broadcast URL; `None` for any other URL (posts included).
///
/// # Examples
///
/// ```
/// use telluride::extractor::twitter_broadcast::broadcast_id;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://twitter.com/i/broadcasts/1abcDEF").unwrap();
/// assert_eq!(broadcast_id(&u).as_deref(), Some("1abcDEF"));
/// ```
pub fn broadcast_id(url: &Url) -> Option<String> {
    let re = crate::re!(
        r"^https?://(?:(?:www|m(?:obile)?)\.)?(?:twitter|x)\.com/i/broadcasts/(\w+)"
    );
    re.captures(&url.to_string()).map(|c| c[1].to_string())
}

impl Extractor for TwitterBroadcast {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        broadcast_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let display_id = broadcast_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let variables = format!(r#"{{"id":"{display_id}"}}"#);
        let data = call_graphql(ctx.fetcher, ENDPOINT, &variables, None, None)?;
        let broadcast = data.get("broadcast").filter(|b| b.is_object());
        let id = broadcast.and_then(|b| str_at(b, &["broadcast_id"]));
        let state = broadcast
            .and_then(|b| str_at(b, &["state"]))
            .map(|s| s.to_lowercase());
        let live_status = state.as_deref().map(|s| match s {
            "notstarted" | "prepublished" => "is_upcoming",
            "running" => "is_live",
            _ => "was_live",
        });
        let available = broadcast
            .and_then(|b| b.get("available_for_replay"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (Some(broadcast), Some(id)) = (broadcast, id) else {
            return Err(Error::extractor(KEY, "This broadcast is no longer available"));
        };
        if live_status == Some("was_live") && !available {
            return Err(Error::extractor(KEY, "This broadcast is no longer available"));
        }
        if live_status == Some("is_upcoming") {
            return Err(Error::extractor(
                KEY,
                if broadcast.get("scheduled_start_time").is_some() {
                    "This broadcast is scheduled to start later"
                } else {
                    "This broadcast has not yet started"
                },
            ));
        }
        let media_key = str_at(broadcast, &["media_key"])
            .filter(|k| !k.is_empty())
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract media key"))?;
        let stream = call_api(
            ctx.fetcher,
            &format!("{API_BASE}live_video_stream/status/{media_key}"),
            &[403],
        )?;
        let m3u8 = ["noRedirectPlaybackUrl", "location"]
            .iter()
            .find_map(|k| str_at(&stream, &["source", k]).and_then(|u| url_or_none(&u)))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract the stream URL"))?;
        if m3u8.contains("/live_video_stream/geoblocked/") {
            return Err(Error::extractor(
                KEY,
                "This video is not available from your location due to geo restriction",
            ));
        }
        let m3u8_id = Url::parse(&m3u8)
            .ok()
            .and_then(|u| u.query_param("type"))
            .unwrap_or_else(|| "hls".into());
        let mut formats = hls_formats(ctx.fetcher, &m3u8, &m3u8_id, live_status == Some("is_live"));
        if formats.len() == 1 {
            let size = |key: &str| {
                broadcast
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
            };
            if formats[0].height.is_none() {
                formats[0].height = size("height");
            }
            if formats[0].width.is_none() {
                formats[0].width = size("width");
            }
        }
        let name = json_get(broadcast, &["user_results", "result", "core", "name"])
            .and_then(Value::as_str)
            .map(clean_html)
            .filter(|n| !n.is_empty());
        let title = str_at(broadcast, &["status"])
            .map(|s| clean_html(&s))
            .filter(|s| !s.is_empty())
            .or_else(|| name.as_ref().map(|n| format!("{n} - X Broadcast")))
            .unwrap_or_else(|| id.clone());
        let mut info = new_info(NAME, KEY, &id, &title, &url.to_string());
        info.formats = formats;
        info.uploader = name;
        info.view_count = broadcast.get("total_watched").and_then(Value::as_u64);
        info.upload_date = broadcast
            .get("start_time")
            .and_then(Value::as_i64)
            .map(|ms| crate::scrape::date_from_timestamp(ms / 1000))
            .or_else(|| str_at(broadcast, &["start_time"]).and_then(|d| unified_date(&d)));
        info.thumbnail = ["image_url", "image_url_medium", "image_url_small"]
            .iter()
            .find_map(|k| str_at(broadcast, &[k]).and_then(|u| url_or_none(&u)));
        finish(KEY, info)
    }
}
