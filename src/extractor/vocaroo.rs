//! The audio website voice recordings: `vocaroo.com/ID`, `voca.ro/ID` and
//! `vocaroo.com/embed/ID`.
//!
//! Ported from yt-dlp's `vocaroo.py` (`VocarooIE`; see `docs/PORTED.tsv`).
//!
//! # URLs handled
//!
//! [`audio_id`] accepts `http`/`https` URLs on `vocaroo.com` (also `www.`) and
//! the short `voca.ro`, with an optional `embed/` before the `\w+` id.
//!
//! # How extraction works
//!
//! There is no page or API request. The recording is the MP3
//! `https://media.vocaroo.com/mp3/ID`, or `media1.vocaroo.com` for the newer
//! id shapes ([`media_subdomain`]); the CDN refuses requests without
//! `Referer: https://vocaroo.com/`, which is therefore sent and also recorded
//! in the format's (and the info's) `http_headers` so the downloader repeats
//! it. A HEAD request to the media URL both proves that the recording exists
//! (a 4xx becomes [`Error::Http`]) and returns `x-bz-upload-timestamp`, the
//! upload time in milliseconds. This HEAD is the extraction itself; it is not
//! a link-validity probe in the sense of `AGENTS.md`.
//!
//! # What you get
//!
//! One audio-only `mp3` format, `upload_date`, and the title
//! `Vocaroo video #ID` (the recordings have no title; this is yt-dlp's
//! fallback too).
//!
//! # Failures
//!
//! A deleted or expired recording answers 4xx: [`Error::Http`] with the media
//! URL. A transport failure is a network error.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Method, Request};
use crate::model::{Extracted, NO_CODEC};
use crate::scrape::{date_from_timestamp, finish, format_from_url, new_info};
use crate::url::Url;

/// The audio website extractor. See the [module documentation](self).
pub struct Vocaroo;

/// The instance `build.rs` registers into the extractor registry.
pub static EXTRACTOR: Vocaroo = Vocaroo;

/// `extractor_key` reported in [`Info`](crate::model::Info) and in errors.
const KEY: &str = "Vocaroo";

/// The recording id, per yt-dlp's `_VALID_URL`; `None` for other URLs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::vocaroo::audio_id;
/// use telluride::url::Url;
///
/// let long = Url::parse("https://vocaroo.com/embed/1nlUChOd8Wm").unwrap();
/// assert_eq!(audio_id(&long).as_deref(), Some("1nlUChOd8Wm"));
///
/// let short = Url::parse("https://voca.ro/1nlUChOd8Wm").unwrap();
/// assert_eq!(audio_id(&short).as_deref(), Some("1nlUChOd8Wm"));
///
/// assert_eq!(audio_id(&Url::parse("https://example.com/abc").unwrap()), None);
/// ```
pub fn audio_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:www\.)?(?:vocaroo\.com|voca\.ro)/(?:embed/)?(\w+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// The media host label for an id: ids of 10 characters, or 12 starting with
/// `1`, live on `media1`; all others on `media`.
///
/// # Examples
///
/// ```
/// use telluride::extractor::vocaroo::media_subdomain;
///
/// assert_eq!(media_subdomain("1234567890"), "media1");
/// assert_eq!(media_subdomain("1nlUChOd8Wm0"), "media1");
/// assert_eq!(media_subdomain("abcdefgh"), "media");
/// ```
pub fn media_subdomain(id: &str) -> &'static str {
    if id.len() == 10 || (id.len() == 12 && id.starts_with('1')) {
        "media1"
    } else {
        "media"
    }
}

impl Extractor for Vocaroo {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        audio_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let id = audio_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let media = format!("https://{}.vocaroo.com/mp3/{id}", media_subdomain(&id));
        let mut head = Request::get(&media).header("Referer", "https://vocaroo.com/");
        head.method = Method::Head;
        let resp = ctx.fetcher.fetch(&head)?;
        if resp.status >= 400 {
            return Err(Error::Http { status: resp.status, url: media });
        }
        let mut f = format_from_url("0", &media);
        f.ext = "mp3".into();
        f.vcodec = NO_CODEC.into();
        f.http_headers.insert("Referer".into(), "https://vocaroo.com/".into());
        let mut info = new_info("Vocaroo", KEY, &id, &format!("Vocaroo video #{id}"), &url.to_string());
        info.formats = vec![f];
        info.upload_date = resp
            .header("x-bz-upload-timestamp")
            .and_then(|t| t.trim().parse::<f64>().ok())
            .map(|ms| date_from_timestamp((ms / 1000.0) as i64));
        info.http_headers.insert("Referer".into(), "https://vocaroo.com/".into());
        finish(KEY, info)
    }
}
