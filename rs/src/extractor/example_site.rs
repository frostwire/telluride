//! A minimal, working example of a site extractor and the template for new
//! ones: `example.invalid` pages carry one `<video src>`; the extractor
//! reuses the generic scraper but claims only its own host.
//!
//! Real extractors replace [`ExampleSite::extract`] with the site's own
//! API/page parsing, ported from yt-dlp (see `skills/telluride-extractor-sync`).

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Request};
use crate::model::Extracted;
use crate::url::Url;

/// Handles `https://example.invalid/...` (a reserved TLD, so it can never
/// collide with a real site).
pub struct ExampleSite;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: ExampleSite = ExampleSite;

impl Extractor for ExampleSite {
    fn key(&self) -> &'static str {
        "ExampleSite"
    }

    fn suitable(&self, url: &Url) -> bool {
        url.host_is("example.invalid")
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let page = get_ok(ctx.fetcher, &Request::get(url.to_string()))?.text();
        let mut info = super::generic::scrape_page(url, &page)
            .ok_or_else(|| Error::extractor("ExampleSite", "no video found on the page"))?;
        info.extractor = "example".into();
        info.extractor_key = "ExampleSite".into();
        Ok(Extracted::Video(Box::new(info)))
    }
}
