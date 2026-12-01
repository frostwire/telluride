//! A minimal, working example of a site extractor, and the template for new ones.
//!
//! # URLs handled
//!
//! Any URL on `example.invalid` or one of its subdomains (a reserved TLD, so it can never
//! collide with a real site): `https://example.invalid/anything`.
//!
//! # How it extracts
//!
//! One GET of the page, then [`generic::scrape_page`](super::generic::scrape_page): the page
//! must carry a media reference (`<video src>`, `og:video`, JSON-LD `contentUrl`, ...). The result
//! is relabelled with this extractor's name and key. Nothing here is a port of a yt-dlp
//! extractor, so it has no ledger row.
//!
//! # Failure modes
//!
//! A page without any media reference gives [`Error::Extractor`] ("no video found on the
//! page"); a non-2xx answer gives [`Error::Http`].
//!
//! # Using it as a template
//!
//! Copy the file, rename the struct, change [`key`](Extractor::key) and
//! [`suitable`](Extractor::suitable), and replace the body of `extract` with the site's own
//! API or page parsing, ported from yt-dlp. The full checklist (tests, ledger row,
//! registration) is in the [`extractor`](super) module documentation.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::{example_site::EXTRACTOR, Extractor};
//! use telluride::url::Url;
//!
//! let yes = Url::parse("https://example.invalid/clip/1").unwrap();
//! let no = Url::parse("https://example.com/clip/1").unwrap();
//! assert!(EXTRACTOR.suitable(&yes));
//! assert!(!EXTRACTOR.suitable(&no));
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Request};
use crate::model::Extracted;
use crate::url::Url;

/// Handles `https://example.invalid/...` (a reserved TLD, so it can never
/// collide with a real site). A unit struct: extractors hold no state.
pub struct ExampleSite;

/// Registered automatically by `build.rs`, which looks for exactly this name in every module of
/// `src/extractor/`.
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
