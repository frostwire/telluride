//! Site extractors and the registry that picks one for a URL.
//!
//! An *extractor* turns a page URL into an [`Extracted`] value: a single
//! [`Info`](crate::model::Info) (one video or audio item with its list of
//! [`Format`](crate::model::Format)s) or a [`Playlist`](crate::model::Playlist). Each site, or
//! family of sites, is one type implementing [`Extractor`].
//!
//! # How a URL finds its extractor
//!
//! [`extract`] parses the URL, then [`find`] walks [`REGISTRY`] in order and returns the first
//! extractor whose [`Extractor::suitable`] says yes. The registry is generated at build time
//! (see below) and lists every site module alphabetically, most specific first, with
//! [`generic::Generic`] last because it accepts every URL. For that reason each site's
//! `suitable` must be:
//!
//! * **offline**: it only looks at the parsed [`Url`], never at the network;
//! * **cheap**: it runs for every URL against every extractor;
//! * **disjoint** from the other extractors': two sites claiming the same URL make the
//!   outcome depend on alphabetical order. `tests/test_registry.rs` checks the sample URLs.
//!
//! # Adding a site
//!
//! 1. **Read the upstream extractor.** Telluride's extractors are ports of yt-dlp's. Read the
//!    Python file (and note the commit you read it at) before writing Rust; the
//!    `telluride-extractor-sync` skill describes the whole port-and-sync loop.
//! 2. **Create `src/extractor/<site>.rs`** (or `src/extractor/<site>/mod.rs` for a large site).
//!    Start it with `//!` docs that say which URL shapes it handles, how it extracts (API,
//!    page scraping, embedded JSON), what it cannot do, and where it was ported from.
//! 3. **Define a unit struct** and implement [`Extractor`] for it:
//!    [`key`](Extractor::key) is yt-dlp's `extractor_key`, [`suitable`](Extractor::suitable)
//!    matches only your URLs, [`extract`](Extractor::extract) fetches through
//!    `ctx.fetcher` (never the network directly) and returns an [`Extracted`].
//! 4. **Export the registration constant**: `pub static EXTRACTOR: <Type> = <Type>;`. This
//!    exact name is the convention `build.rs` relies on.
//! 5. **Do nothing else to register it.** `build.rs` scans this directory, declares every
//!    module as `pub mod <name>` and writes `OUT_DIR/registry.rs` (included below) with
//!    `&<name>::EXTRACTOR` for each file except `mod` and `generic`. There is no shared list
//!    to edit, so two people adding two sites never conflict.
//! 6. **Write tests** in `tests/test_site_<site>.rs`: a `suitable` test with matching and
//!    non-matching URLs, a fixture-driven extraction test (recorded pages in
//!    `tests/fixtures/<site>/`, served by `tests/common::MockFetcher`), and a failure-path
//!    test (404, login wall, missing field) that expects an [`Error`], not a panic. Live
//!    tests are `#[ignore]`.
//! 7. **Add a row to `docs/PORTED.tsv`**: module, yt-dlp file, the yt-dlp commit you read it
//!    at, date, notes. Also add a sample URL to `health/urls.tsv` for the daily health check.
//!
//! The rules every extractor follows: never panic on input (network bytes are untrusted),
//! never embed a raw response body in an error (use
//! [`truncate_for_log`](crate::util::truncate_for_log)), and do not probe media links yourself:
//! [`crate::probe`] checks them centrally after extraction.
//!
//! # Example: a complete extractor
//!
//! The following compiles and runs offline. It implements an extractor for a made-up site
//! whose pages say `<video data-src="...">` and answers it from a fake [`Fetcher`]. `Demo` is
//! called directly: the registry only knows the modules in this directory.
//!
//! ```
//! use telluride::error::{Error, Result};
//! use telluride::extractor::{Context, Extractor};
//! use telluride::http::{get_ok, Fetcher, Request, Response, Stream};
//! use telluride::model::{Extracted, Format, Info};
//! use telluride::url::Url;
//! use std::collections::BTreeMap;
//!
//! struct Demo;
//!
//! impl Extractor for Demo {
//!     fn key(&self) -> &'static str { "Demo" }
//!
//!     // Offline and cheap: host and path shape only.
//!     fn suitable(&self, url: &Url) -> bool {
//!         url.host_is("demo.example") && url.path.starts_with("/v/")
//!     }
//!
//!     fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
//!         let page = get_ok(ctx.fetcher, &Request::get(url.to_string()))?.text();
//!         let media = page
//!             .split("data-src=\"")
//!             .nth(1)
//!             .and_then(|rest| rest.split('"').next())
//!             .ok_or_else(|| Error::extractor("Demo", "no video found on the page"))?;
//!         let id = url.last_segment().unwrap_or_default();
//!         Ok(Extracted::Video(Box::new(Info {
//!             title: id.clone(),
//!             id,
//!             ext: "mp4".into(),
//!             extractor: "demo".into(),
//!             extractor_key: "Demo".into(),
//!             webpage_url: url.to_string(),
//!             formats: vec![Format::new("http", media, "mp4")],
//!             ..Info::default()
//!         })))
//!     }
//! }
//!
//! /// A fetcher that answers every request with the same page.
//! struct Canned(&'static str);
//!
//! impl Fetcher for Canned {
//!     fn fetch(&self, req: &Request) -> Result<Response> {
//!         Ok(Response {
//!             status: 200,
//!             final_url: req.url.clone(),
//!             headers: BTreeMap::new(),
//!             body: self.0.as_bytes().to_vec(),
//!         })
//!     }
//!     fn open(&self, _req: &Request) -> Result<Stream> {
//!         Err(Error::Network("not needed by this example".into()))
//!     }
//! }
//!
//! let fetcher = Canned(r#"<video data-src="https://cdn.demo.example/a.mp4"></video>"#);
//! let ctx = Context { fetcher: &fetcher, max_entries: 50 };
//! let url = Url::parse("https://demo.example/v/abc").unwrap();
//!
//! assert!(Demo.suitable(&url));
//! assert!(!Demo.suitable(&Url::parse("https://other.example/v/abc").unwrap()));
//! match Demo.extract(&ctx, &url).unwrap() {
//!     Extracted::Video(info) => {
//!         assert_eq!(info.id, "abc");
//!         assert_eq!(info.formats[0].url, "https://cdn.demo.example/a.mp4");
//!     }
//!     Extracted::Playlist(_) => unreachable!(),
//! }
//! ```
//!
//! For a working registered example see [`example_site`], which reuses the generic scraper but
//! claims only its own host.
//!
//! # Where the sites live
//!
//! See `docs/SITES.md` for the supported-site list and `docs/PORTED.tsv` for the ledger tying
//! each module to the yt-dlp file and commit it mirrors.

pub mod generic;

use crate::error::{Error, Result};
use crate::http::Fetcher;
use crate::model::Extracted;
use crate::url::Url;

/// What an extractor gets besides the URL.
///
/// It is built by the caller (the CLI, the JNI library, a test) and borrowed for the duration of
/// one extraction, so extractors stay stateless unit structs.
///
/// # Examples
///
/// ```
/// use telluride::extractor::Context;
/// use telluride::http::UreqFetcher;
///
/// let fetcher = UreqFetcher::new(false);
/// let ctx = Context { fetcher: &fetcher, max_entries: 50 };
/// assert_eq!(ctx.max_entries, 50);
/// ```
pub struct Context<'a> {
    /// Network access. Every request an extractor makes goes through this, so tests can replace
    /// the network with recorded fixtures.
    pub fetcher: &'a dyn Fetcher,
    /// Maximum playlist entries to return. Single-video extractors ignore it.
    pub max_entries: usize,
}

/// One site (or family of sites).
///
/// Implementors are stateless unit structs (`Sync` so the registry can be a `static`). See the
/// [module documentation](self) for the full tutorial on writing one.
pub trait Extractor: Sync {
    /// yt-dlp's `extractor_key`, e.g. `Youtube`. It is reported in the output as
    /// `extractor_key` and used in [`Error::Extractor`] messages.
    fn key(&self) -> &'static str;

    /// Cheap, offline check: is this URL one of ours?
    ///
    /// Must not touch the network and must not overlap with another extractor's URLs; the
    /// first extractor in [`REGISTRY`] that returns `true` wins.
    fn suitable(&self, url: &Url) -> bool;

    /// Fetches and parses the page(s) behind `url`.
    ///
    /// # Errors
    /// Any [`Error`]: [`Error::Network`]/[`Error::Http`] when the site cannot be reached,
    /// [`Error::Parse`] when its answer has an unexpected shape, [`Error::Extractor`] when the
    /// site says why (removed, private, geo-blocked, login required). Extractors must not
    /// panic on malformed input.
    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted>;
}

include!(concat!(env!("OUT_DIR"), "/registry.rs"));

/// The first extractor that claims `url`, or `None` when none does.
///
/// [`generic::Generic`] accepts every URL, so with the generated registry this is `Some` for any
/// parsed URL; it is `None` only for a registry without the fallback.
///
/// # Examples
///
/// ```
/// use telluride::extractor::find;
/// use telluride::url::Url;
///
/// let yt = Url::parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap();
/// assert_eq!(find(&yt).unwrap().key(), "Youtube");
///
/// // Anything no site claims falls through to the generic scraper.
/// let unknown = Url::parse("https://some-blog.invalid/post").unwrap();
/// assert_eq!(find(&unknown).unwrap().key(), "Generic");
/// ```
pub fn find(url: &Url) -> Option<&'static dyn Extractor> {
    REGISTRY.iter().copied().find(|e| e.suitable(url))
}

/// Parses `page_url`, picks an extractor and runs it.
///
/// This is the single entry point the rest of the crate uses; [`crate::app::extract_video`]
/// wraps it with link probing and format clean-up.
///
/// # Errors
/// [`Error::InvalidUrl`] when `page_url` is not an absolute URL, [`Error::Unsupported`] when no
/// extractor claims it, or whatever the chosen extractor returns.
///
/// # Examples
///
/// ```
/// use telluride::extractor::{extract, Context};
/// use telluride::http::UreqFetcher;
///
/// let fetcher = UreqFetcher::new(false);
/// let ctx = Context { fetcher: &fetcher, max_entries: 50 };
/// // Not an absolute URL: rejected before any network access.
/// assert!(extract(&ctx, "not a url").is_err());
/// ```
pub fn extract(ctx: &Context<'_>, page_url: &str) -> Result<Extracted> {
    let url = Url::parse(page_url)?;
    match find(&url) {
        Some(e) => e.extract(ctx, &url),
        None => Err(Error::Unsupported(page_url.to_string())),
    }
}
