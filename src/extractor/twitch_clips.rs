//! The video website clips, through the video website's GraphQL endpoint.
//!
//! Ported from yt-dlp's `twitch.py` (`TwitchClipsIE`); see `docs/PORTED.tsv`. VODs live in
//! [`twitch_vod`](super::twitch_vod), which shares this module's [`CLIENT_ID`] and [`GQL`].
//!
//! # URLs handled
//!
//! * `https://clips.twitch.tv/SLUG`;
//! * `https://clips.twitch.tv/embed?clip=SLUG`;
//! * `https://www.twitch.tv/CHANNEL/clip/SLUG` (also `go.twitch.tv`, `m.twitch.tv`).
//!
//! Live streams, channel pages and collections are not handled.
//!
//! # How it extracts
//!
//! One POST to `https://gql.twitch.tv/gql` of the persisted query `ShareClipRenderStatus`
//! (identified by its SHA-256, not sent as text) with the video website's public web client id. The answer
//! lists the clip's renditions (`videoQualities`) and a playback access token. Each rendition
//! URL gets the token's `sig` and `token` appended as query parameters; without them the CDN
//! answers 403. Portrait renditions (`portrait-<quality>`) rank below the normal ones, as in
//! yt-dlp.
//!
//! # Failure modes
//!
//! A deleted or unpublished clip returns no clip object: `[TwitchClips] This clip is no longer
//! available`. If the video website rotates the persisted-query hash the answer lacks the clip as well;
//! that needs a sync with yt-dlp.
//!
//! # What `Info` contains
//!
//! `id`, `title`, `thumbnail`, `duration`, `view_count`, `upload_date`, `uploader` (the curator's
//! display name) and the signed MP4 formats ordered worst to best.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::twitch_clips::{clip_slug, with_access, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let u = Url::parse("https://www.twitch.tv/somechannel/clip/FunnyClipSlug-abc").unwrap();
//! assert_eq!(clip_slug(&u).as_deref(), Some("FunnyClipSlug-abc"));
//! assert!(EXTRACTOR.suitable(&u));
//!
//! assert_eq!(with_access("https://cdn.example/v.mp4", "s g", "t"), "https://cdn.example/v.mp4?sig=s%20g&token=t");
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Request};
use crate::model::Extracted;
use crate::scrape::{
    f64_at, finish_ordered, format_from_url, json_get, new_info, parse_json, str_at, u32_at, u64_at,
    url_or_none,
};
use crate::url::{percent_encode, Url};
use crate::util::unified_date;
use serde_json::{json, Value};

/// The extractor for the video website clip URLs.
pub struct TwitchClips;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: TwitchClips = TwitchClips;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "TwitchClips";
/// The video website's public web client id, sent as `Client-ID` on every GraphQL call (shared with
/// [`twitch_vod`](super::twitch_vod)).
pub const CLIENT_ID: &str = "ue6666qo983tsx6so1t0vnawi233wa";
/// SHA-256 of the persisted `ShareClipRenderStatus` query; the video website rotates it occasionally.
const SHARE_CLIP_HASH: &str = "2db6a3b20eabf510bd3cf465ae2408834b59eb6b8af89ca73ab1486cacecfb63";
/// The video website's GraphQL endpoint (shared with [`twitch_vod`](super::twitch_vod)).
pub const GQL: &str = "https://gql.twitch.tv/gql";

/// The clip slug of a clip URL, per yt-dlp's `_VALID_URL`; `None` for any other URL.
///
/// # Examples
///
/// ```
/// use telluride::extractor::twitch_clips::clip_slug;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://clips.twitch.tv/embed?clip=Slug123&parent=x.example").unwrap();
/// assert_eq!(clip_slug(&u).as_deref(), Some("Slug123"));
/// ```
pub fn clip_slug(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:clips\.twitch\.tv/(?:embed\?.*?\bclip=|(?:[^/]+/)*)|(?:(?:www|go|m)\.)?twitch\.tv/(?:[^/]+/)?clip/)([^/?#&]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// Appends the playback access token (`sig` and `token`, percent-encoded) to a clip source URL,
/// using `?` or `&` as the URL requires.
///
/// # Examples
///
/// ```
/// use telluride::extractor::twitch_clips::with_access;
///
/// assert_eq!(with_access("https://c.example/a.mp4?x=1", "a", "b"), "https://c.example/a.mp4?x=1&sig=a&token=b");
/// ```
pub fn with_access(url: &str, sig: &str, token: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}sig={}&token={}", percent_encode(sig), percent_encode(token))
}

/// MP4 formats of one clip asset (landscape or portrait), each URL signed with the token.
fn quality_formats(asset: &Value, portrait: bool, sig: &str, token: &str) -> Vec<crate::model::Format> {
    asset
        .get("videoQualities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|q| {
            let src = url_or_none(&str_at(q, &["sourceURL"])?)?;
            let quality = str_at(q, &["quality"]);
            let id = match (&quality, portrait) {
                (Some(q), true) => format!("portrait-{q}"),
                (None, true) => "portrait".to_string(),
                (Some(q), false) => q.clone(),
                (None, false) => "default".to_string(),
            };
            let mut f = format_from_url(&id, &with_access(&src, sig, token));
            f.ext = "mp4".into();
            f.height = quality.as_deref().and_then(|q| q.parse().ok()).or_else(|| u32_at(q, &["height"]));
            f.width = u32_at(q, &["width"]);
            f.fps = f64_at(q, &["frameRate"]).filter(|f| *f > 0.0);
            Some(f)
        })
        .collect()
}

impl Extractor for TwitchClips {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        clip_slug(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let slug = clip_slug(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let ops = json!([{
            "operationName": "ShareClipRenderStatus",
            "variables": {"slug": slug},
            "extensions": {"persistedQuery": {"version": 1, "sha256Hash": SHARE_CLIP_HASH}},
        }]);
        let mut req = Request::post_json(GQL, &ops.to_string());
        req.headers.insert("Content-Type".into(), "text/plain;charset=UTF-8".into());
        req.headers.insert("Client-ID".into(), CLIENT_ID.into());
        let answer = parse_json(&get_ok(ctx.fetcher, &req)?.text())?;
        let clip = json_get(&answer, &["0", "data", "clip"])
            .filter(|c| c.is_object())
            .ok_or_else(|| Error::extractor(KEY, "This clip is no longer available"))?;
        let sig = str_at(clip, &["playbackAccessToken", "signature"]).unwrap_or_default();
        let token = str_at(clip, &["playbackAccessToken", "value"]).unwrap_or_default();
        let empty = Value::Null;
        let mut formats = quality_formats(json_get(clip, &["assets", "0"]).unwrap_or(&empty), false, &sig, &token);
        // Portrait versions rank below the default ones, as in yt-dlp (`quality: -2`).
        let mut ordered = quality_formats(json_get(clip, &["assets", "1"]).unwrap_or(&empty), true, &sig, &token);
        ordered.append(&mut formats);
        let id = str_at(clip, &["id"]).unwrap_or_else(|| slug.clone());
        let title = str_at(clip, &["title"]).unwrap_or_else(|| slug.clone());
        let mut info = new_info("twitch:clips", KEY, &id, &title, &url.to_string());
        info.formats = ordered;
        info.thumbnail = str_at(clip, &["thumbnailURL"]);
        info.duration = u64_at(clip, &["durationSeconds"]);
        info.view_count = u64_at(clip, &["viewCount"]);
        info.upload_date = str_at(clip, &["createdAt"]).and_then(|d| unified_date(&d));
        info.uploader = str_at(clip, &["curator", "displayName"]);
        finish_ordered(KEY, info)
    }
}
