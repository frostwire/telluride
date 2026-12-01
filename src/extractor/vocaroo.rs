//! Vocaroo voice recordings (`vocaroo.com/ID`, `voca.ro/ID`), ported from
//! yt-dlp's `vocaroo.py`. The recording is `https://media[1].vocaroo.com/mp3/ID`
//! (the host depends on the id's shape) and needs a `Referer`; a HEAD request
//! confirms it exists and yields the upload time.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Method, Request};
use crate::model::{Extracted, NO_CODEC};
use crate::scrape::{date_from_timestamp, finish, format_from_url, new_info};
use crate::url::Url;

/// Vocaroo recording URLs.
pub struct Vocaroo;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Vocaroo = Vocaroo;

const KEY: &str = "Vocaroo";

/// The recording id, per yt-dlp's `_VALID_URL`.
pub fn audio_id(url: &Url) -> Option<String> {
    let s = url.to_string();
    crate::re!(r"^https?://(?:www\.)?(?:vocaroo\.com|voca\.ro)/(?:embed/)?(\w+)")
        .captures(&s)
        .map(|c| c[1].to_string())
}

/// The media host for an id: ids of 10 characters, or 12 starting with `1`,
/// live on `media1`.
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
