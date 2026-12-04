//! Gaming clip website clips (`medal.tv/games/GAME/clips/ID`).
//!
//! Ported from yt-dlp's `medaltv.py` (`MedalTVIE`; see `docs/PORTED.tsv`).
//!
//! # URLs handled
//!
//! [`clip_id`] accepts `http`/`https` URLs on `medal.tv` (with or without
//! `www.`) of the form `/games/GAME/clips/ID...`, for example
//! `https://medal.tv/games/valorant/clips/abc123`. The id is everything up
//! to the next `/`, `?`, `#` or `&`.
//!
//! # How extraction works
//!
//! `GET https://medal.tv/api/content/ID` (JSON). `contentUrlHls` is expanded
//! into HLS renditions (`hls-...`; when the playlist cannot be read the
//! manifest itself is offered), `contentUrl` is the source MP4
//! (`http-source`). Links containing `video/privacy-protected-guest` are
//! placeholders and are dropped. If nothing is left (clips of private games
//! hide both), a HEAD request to `.../api/content/ID/socialVideoUrl` is
//! followed and its final URL is offered as `social-video`. That one HEAD is
//! how the social URL is discovered (it is a redirect), not a validity check.
//!
//! # What you get
//!
//! Title (`contentTitle`, falling back to the id), description, `duration`,
//! `view_count`, `uploader` (poster's display name), thumbnail and
//! `upload_date` from the `created` millisecond timestamp.
//!
//! # Failures
//!
//! A non-2xx answer with `errorMessage` is reported as `MESSAGE (EXTRA)`
//! (e.g. a removed or private clip); without a message it is
//! [`Error::Http`]; a 2xx answer that is not JSON is a parse error; no
//! usable format ends with `No video formats found`.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Method, Request};
use crate::model::Extracted;
use crate::scrape::{
    finish, format_from_url, json_get, json_with_status, new_info, str_at, u64_at, url_or_none,
};
use crate::url::Url;
use serde_json::Value;

/// The clip website extractor. See the [module documentation](self).
pub struct Medal;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Medal = Medal;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "MedalTV";

/// The clip id, per yt-dlp's `_VALID_URL`; `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::medal::clip_id;
/// use telluride::url::Url;
///
/// let url = Url::parse("https://medal.tv/games/valorant/clips/abc123?invite=x").unwrap();
/// assert_eq!(clip_id(&url).as_deref(), Some("abc123"));
///
/// assert_eq!(clip_id(&Url::parse("https://medal.tv/games/valorant").unwrap()), None);
/// ```
pub fn clip_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:www\.)?medal\.tv/games/[^/?#&]+/clips/([^/?#&]+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// Follows the `socialVideoUrl` redirect (HEAD) and returns where it lands, if the answer is not an error.
fn social_video_url(fetcher: &dyn Fetcher, id: &str) -> Option<String> {
    let mut req = Request::get(format!("https://medal.tv/api/content/{id}/socialVideoUrl"));
    req.method = Method::Head;
    let resp = fetcher.fetch(&req).ok().filter(|r| r.status < 400)?;
    url_or_none(&resp.final_url)
}

impl Extractor for Medal {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        clip_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = clip_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let api = format!("https://medal.tv/api/content/{id}");
        let req = Request::get(&api).header("Accept", "application/json");
        let (status, body) = json_with_status(ctx.fetcher, &req)?;
        let content = match body {
            Some(c) if (200..300).contains(&status) => c,
            Some(c) => {
                let msg = str_at(&c, &["errorMessage"]).unwrap_or_default();
                let extra = json_get(&c, &["additionalInfo", "0"]).and_then(Value::as_str).unwrap_or("");
                return Err(if msg.is_empty() {
                    Error::Http { status, url: api }
                } else {
                    Error::extractor(KEY, format!("{msg} ({extra})"))
                });
            }
            None if (200..300).contains(&status) => {
                return Err(Error::Parse("Unable to parse JSON response".into()))
            }
            None => return Err(Error::Http { status, url: api }),
        };
        let mut formats = Vec::new();
        if let Some(hls) = str_at(&content, &["contentUrlHls"]).and_then(|u| url_or_none(&u)) {
            formats.extend(crate::scrape::hls_formats(ctx.fetcher, &hls, "hls", false));
        }
        if let Some(http) = str_at(&content, &["contentUrl"]).and_then(|u| url_or_none(&u)) {
            let mut f = format_from_url("http-source", &http);
            f.ext = "mp4".into();
            formats.push(f);
        }
        formats.retain(|f| !f.url.contains("video/privacy-protected-guest"));
        if formats.is_empty() {
            if let Some(u) = social_video_url(ctx.fetcher, &id) {
                let mut f = format_from_url("social-video", &u);
                f.ext = "mp4".into();
                formats.push(f);
            }
        }
        let title = str_at(&content, &["contentTitle"]).unwrap_or_else(|| id.clone());
        let mut info = new_info("MedalTV", KEY, &id, &title, &url.to_string());
        info.formats = formats;
        info.description = str_at(&content, &["contentDescription"]);
        info.duration = u64_at(&content, &["videoLengthSeconds"]);
        info.view_count = u64_at(&content, &["views"]);
        info.uploader = str_at(&content, &["poster", "displayName"]);
        info.thumbnail = str_at(&content, &["thumbnailUrl"]).and_then(|u| url_or_none(&u));
        info.upload_date = u64_at(&content, &["created"])
            .map(|ms| crate::scrape::date_from_timestamp((ms / 1000) as i64));
        finish(KEY, info)
    }
}
