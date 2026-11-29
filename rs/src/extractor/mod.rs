//! Site extractors and the registry that picks one for a URL.
//!
//! To add a site: create `src/extractor/<site>.rs` with a unit struct that
//! implements [`Extractor`] and exports
//! `pub static EXTRACTOR: <Type> = <Type>;`, add a fixture-driven test in
//! `rs/tests/test_<site>.rs`, and record where it was ported from in
//! `rs/PORTED.tsv` (see the `telluride-extractor-sync` skill). `build.rs`
//! registers it automatically, ahead of `generic::Generic`.

pub mod generic;

use crate::error::{Error, Result};
use crate::http::Fetcher;
use crate::model::Extracted;
use crate::url::Url;

/// What an extractor gets besides the URL.
pub struct Context<'a> {
    /// Network access.
    pub fetcher: &'a dyn Fetcher,
    /// Maximum playlist entries to return.
    pub max_entries: usize,
}

/// One site (or family of sites).
pub trait Extractor: Sync {
    /// yt-dlp's `extractor_key`, e.g. `Youtube`.
    fn key(&self) -> &'static str;

    /// Cheap, offline check: is this URL one of ours?
    fn suitable(&self, url: &Url) -> bool;

    /// Fetches and parses the page(s).
    ///
    /// # Errors
    /// Any [`Error`]; extractors must not panic on malformed input.
    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted>;
}

include!(concat!(env!("OUT_DIR"), "/registry.rs"));

/// The first extractor that claims `url`.
pub fn find(url: &Url) -> Option<&'static dyn Extractor> {
    REGISTRY.iter().copied().find(|e| e.suitable(url))
}

/// Parses `page_url`, picks an extractor and runs it.
///
/// # Errors
/// [`Error::InvalidUrl`], or whatever the extractor returns.
pub fn extract(ctx: &Context<'_>, page_url: &str) -> Result<Extracted> {
    let url = Url::parse(page_url)?;
    match find(&url) {
        Some(e) => e.extract(ctx, &url),
        None => Err(Error::Unsupported(page_url.to_string())),
    }
}
