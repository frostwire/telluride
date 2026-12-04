//! The podcast website podcast episodes: `api.simplecast.com/episodes/UUID` and
//! `player.simplecast.com/UUID`.
//!
//! Ported from yt-dlp's `simplecast.py` (`SimplecastIE`; see
//! `docs/PORTED.tsv`). Podcast and episode pages on `*.simplecast.com` (which
//! yt-dlp resolves with its `SimplecastEpisodeIE`/`SimplecastPodcastIE`) are
//! not ported.
//!
//! # URLs handled
//!
//! [`episode_id`] accepts `http`/`https` URLs of the API
//! (`https://api.simplecast.com/episodes/UUID`) and of the player
//! (`https://player.simplecast.com/UUID`), where `UUID` is the lowercase
//! hexadecimal 8-4-4-4-12 form.
//!
//! # How extraction works
//!
//! One request, `GET https://api.simplecast.com/episodes/UUID`. The audio
//! file is `audio_file.url` (falling back to `audio_file_url`, then
//! `enclosure_url`), passed through `scrape::clean_podcast_url` to strip the
//! analytics redirect prefixes (`chtbl.com`, `pdst.fm`, ...) hosts put in
//! front of the real file.
//!
//! # What you get
//!
//! One audio-only format (size from `audio_file.size`), trimmed title and
//! description, `duration`, `upload_date` (`published_at`), thumbnail,
//! `uploader` (the podcast's title) and `webpage_url` from `episode_url`
//! (falling back to the input URL).
//!
//! # Failures
//!
//! `Unable to extract title`, `Unable to extract the audio url`, and API HTTP
//! errors (unknown UUID: 404).

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::Request;
use crate::model::{Extracted, NO_CODEC};
use crate::scrape::{clean_podcast_url, finish, format_from_url, get_json, new_info, str_at, u64_at, url_or_none};
use crate::url::Url;
use crate::util::unified_date;

/// The podcast website extractor. See the [module documentation](self).
pub struct Simplecast;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Simplecast = Simplecast;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "simplecast";

/// The episode UUID, per yt-dlp's `_VALID_URL`; `None` for other URLs and for
/// ids that are not lowercase 8-4-4-4-12 hexadecimal.
///
/// # Examples
///
/// ```
/// use telluride::extractor::simplecast::episode_id;
/// use telluride::url::Url;
///
/// let player = Url::parse("https://player.simplecast.com/b6dc49a2-9404-4853-9aa9-9a3b9c6a5cf3").unwrap();
/// assert_eq!(episode_id(&player).as_deref(), Some("b6dc49a2-9404-4853-9aa9-9a3b9c6a5cf3"));
///
/// let api = Url::parse("https://api.simplecast.com/episodes/b6dc49a2-9404-4853-9aa9-9a3b9c6a5cf3").unwrap();
/// assert!(episode_id(&api).is_some());
///
/// assert_eq!(episode_id(&Url::parse("https://player.simplecast.com/not-a-uuid").unwrap()), None);
/// ```
pub fn episode_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:api\.simplecast\.com/episodes|player\.simplecast\.com)/([\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12})")
        .captures(&s)
        .map(|c| c[1].to_string())
}

impl Extractor for Simplecast {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        episode_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = episode_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let ep = get_json(ctx.fetcher, &Request::get(format!("https://api.simplecast.com/episodes/{id}")))?;
        let title = str_at(&ep, &["title"]).map(|t| t.trim().to_string()).ok_or_else(|| Error::extractor(KEY, "Unable to extract title"))?;
        let audio = str_at(&ep, &["audio_file", "url"])
            .or_else(|| str_at(&ep, &["audio_file_url"]))
            .or_else(|| str_at(&ep, &["enclosure_url"]))
            .map(|u| clean_podcast_url(&u))
            .and_then(|u| url_or_none(&u))
            .ok_or_else(|| Error::extractor(KEY, "Unable to extract the audio url"))?;
        let mut f = format_from_url("0", &audio);
        f.vcodec = NO_CODEC.into();
        f.filesize = u64_at(&ep, &["audio_file", "size"]).or_else(|| u64_at(&ep, &["audio_file_size"]));
        let page = str_at(&ep, &["episode_url"]).unwrap_or_else(|| url.to_string());
        let mut info = new_info("simplecast", KEY, &id, &title, &page);
        info.formats = vec![f];
        info.description = str_at(&ep, &["description"]).map(|d| d.trim().to_string());
        info.duration = u64_at(&ep, &["duration"]);
        info.upload_date = str_at(&ep, &["published_at"]).and_then(|d| unified_date(&d));
        info.thumbnail = str_at(&ep, &["image_url"]);
        info.uploader = str_at(&ep, &["podcast", "title"]);
        finish(KEY, info)
    }
}
