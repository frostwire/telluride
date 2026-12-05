//! # Telluride
//!
//! **Telluride finds the video and audio files behind a web page, and downloads them.**
//!
//! It is the extractor that powers [FrostWire](https://www.frostwire.com)'s cloud downloads: a
//! pure-Rust successor to the Python/yt-dlp wrapper of the same name, shipped as
//!
//! - this **library** (`telluride`), which turns a page URL into typed metadata
//!   ([`model::Info`]: title, thumbnail, duration and every downloadable stream, worst to best),
//! - the **`telluride` command line tool**, a thin shell over [`app::run`] that prints the JSON
//!   FrostWire reads, or downloads the best format, and
//! - an Android JNI library (`jni/` in the repository), built on [`api`], that runs the same
//!   code in-process inside the FrostWire app.
//!
//! The crate is a single package, `telluride-rs`; the library is imported as `telluride`.
//!
//! # Feature tour
//!
//! - **About sixty sites**: video websites, music and audio websites, social media websites that
//!   happen to contain media, and adult video websites, each one an [`extractor`] module
//!   ported from yt-dlp. `docs/SITES.md` describes them.
//! - **A generic fallback**: any page with `og:video`, `<video>`/`<source>`, JSON-LD
//!   `contentUrl` or a KVS player ([`kvs`]) yields formats, and a direct media link is
//!   recognised by its extension or `Content-Type`.
//! - **HLS and DASH**: master playlists and MPD manifests are expanded into one
//!   [`model::Format`] per rendition ([`formats::m3u8`], [`formats::mpd`]).
//! - **yt-dlp's format sorting**: [`formats::sort`] orders formats worst to best the way
//!   yt-dlp's default `-S` does.
//! - **A central dead-link check**: [`probe`] asks each direct link for its first bytes, drops
//!   the dead ones and unwraps links that really serve a playlist. No extractor has to do it.
//! - **A downloader**: [`download`] picks the best video and audio, fetches them (chunked,
//!   HLS and DASH included), merges them in pure Rust ([`container`]; Telluride needs no ffmpeg at all, audio is saved as it is) and prints yt-dlp-shaped
//!   progress lines.
//! - **An embedded JavaScript engine** (the `js` feature, module `js`): QuickJS runs yt-dlp's
//!   player challenge solver, sandboxed, with a memory limit and a deadline.
//! - **Fully offline testing**: every byte of network traffic goes through one trait,
//!   [`http::Fetcher`], so extractors are exercised against recorded fixtures.
//! - **No panics on input**: network bytes are untrusted, so every failure is an [`Error`].
//!
//! # Quick start
//!
//! Extraction needs a [`http::Fetcher`]. [`http::UreqFetcher`] is the real network; it is used
//! in `no_run` examples because documentation tests must not touch the network:
//!
//! ```no_run
//! use telluride::{api, http::UreqFetcher};
//!
//! let fetcher = UreqFetcher::new(false);
//! match api::query_video_json(&fetcher, "https://video.example.com/watch?v=ID") {
//!     Some(json) => println!("{json}"),
//!     None => eprintln!("nothing found"),
//! }
//! ```
//!
//! To work with typed data instead of JSON text, build a [`extractor::Context`] and call
//! [`app::extract_video`]:
//!
//! ```no_run
//! use telluride::{app, extractor::Context, http::UreqFetcher, model::MAX_PLAYLIST_ENTRIES};
//!
//! # fn main() -> telluride::Result<()> {
//! let fetcher = UreqFetcher::new(false);
//! let ctx = Context { fetcher: &fetcher, max_entries: MAX_PLAYLIST_ENTRIES };
//! let info = app::extract_video(&ctx, "https://video.example.com/watch?v=ID")?;
//! println!("{} has {} formats", info.title, info.formats.len());
//! # Ok(())
//! # }
//! ```
//!
//! Because `Fetcher` is a trait you can also run the whole pipeline over canned pages. This
//! example is complete and offline: a two-method fetcher serves one HTML page that carries an
//! `og:video` tag, and the generic extractor turns it into an [`model::Info`].
//!
//! ```
//! use std::collections::BTreeMap;
//! use telluride::error::{Error, Result};
//! use telluride::http::{Fetcher, Request, Response, Stream};
//!
//! /// Serves one page, answers 404 to everything else.
//! struct OnePage;
//!
//! impl Fetcher for OnePage {
//!     fn fetch(&self, req: &Request) -> Result<Response> {
//!         let known = req.url == "https://videos.example.org/clip";
//!         Ok(Response {
//!             status: if known { 200 } else { 404 },
//!             final_url: req.url.clone(),
//!             headers: BTreeMap::new(),
//!             body: if known {
//!                 br#"<html><head><title>My clip</title>
//!                     <meta property="og:video:secure_url"
//!                           content="https://cdn.example.org/clip.mp4"></head></html>"#
//!                     .to_vec()
//!             } else {
//!                 Vec::new()
//!             },
//!         })
//!     }
//!
//!     // Media is never streamed here. A failed probe keeps the link, so
//!     // refusing to open anything is enough.
//!     fn open(&self, req: &Request) -> Result<Stream> {
//!         Err(Error::Network(format!("offline: {}", req.url)))
//!     }
//! }
//!
//! let json = telluride::api::query_video_json(&OnePage, "https://videos.example.org/clip")
//!     .expect("the page has a video");
//! assert!(json.contains("\"title\":\"My clip\""));
//! assert!(json.contains("https://cdn.example.org/clip.mp4"));
//! ```
//!
//! # How extraction flows
//!
//! ```text
//!   page URL ("https://...")
//!       |
//!       v
//!   url::Url::parse ---- InvalidUrl --------------------------+
//!       |                                                     |
//!       v                                                     |
//!   extractor::find  (first Extractor whose suitable() is     |
//!       |             true; generic::Generic is last)         |
//!       v                                                     |
//!   Extractor::extract(&Context, &Url)   <---- http::Fetcher  |
//!       |        |   every request goes through this trait    |
//!       |        '-- scrape / html / kvs / formats helpers     |
//!       v                                                     |
//!   model::Extracted::{Video(Info) | Playlist}                 |
//!       |                                                     |
//!       v                                                     |
//!   app::extract_video                                        |
//!       |-- default Referer for every format                  |
//!       |-- probe::check_info  (drop dead links, unwrap       |
//!       |                       playlists served as files)    |
//!       '-- deferred playlists expanded only if needed        |
//!       |                                                     |
//!       v                                                     v
//!   app::run / api::*   -->  JSON (stdout / JNI string)   "ERROR: ..." line
//!       |
//!       '-- or download::download (best video + audio, merged by `container`)
//! ```
//!
//! 1. **Parse.** [`url::Url`] is a small, panic-free URL type (no `url` crate).
//! 2. **Pick an extractor.** [`extractor::find`] walks the generated
//!    [`extractor::REGISTRY`]; each [`extractor::Extractor::suitable`] is an offline, cheap
//!    check and the checks are disjoint (`tests/test_registry.rs` enforces it).
//! 3. **Extract.** The extractor fetches pages and APIs through [`http::Fetcher`], scrapes them
//!    with [`html`], [`scrape`] and [`kvs`], parses manifests with [`formats`], and returns an
//!    [`model::Info`] whose `formats` are ordered worst to best (see [`scrape::finish`]).
//! 4. **Check.** [`app::extract_video`] adds a `Referer`, then [`probe::check_info`] verifies the
//!    direct links. If nothing is left the answer is yt-dlp's "Requested format is not
//!    available".
//! 5. **Emit.** [`app::run`] prints the JSON FrostWire reads; [`api`] returns it as a string.
//!
//! The longer version, with caching, the registry and the testing strategy, is in
//! [`docs/ARCHITECTURE.md`](https://github.com/frostwire/telluride/blob/master/docs/ARCHITECTURE.md).
//!
//! # Public modules
//!
//! | Module | What it is for |
//! |--------|----------------|
//! | [`api`] | In-process entry points for embedders (JNI): JSON in, JSON out, never panics |
//! | [`app`] | The program: banner, mode dispatch, `extract_video`, `extract_playlist`, JSON and `ERROR:` output |
//! | [`cli`] | Command line parsing (`-a`, `-m`, `-p`, `--help`) |
//! | [`container`] | Pure-Rust MP4, WebM/Matroska and MPEG-TS: merge video + audio, remux HLS, copy audio out, no ffmpeg |
//! | [`download`] | The downloader: format selection, HTTP/HLS/DASH transfer, video+audio merge, progress lines |
//! | [`error`] | The one [`Error`] enum and the [`Result`] alias |
//! | [`extractor`] | The [`extractor::Extractor`] trait, the registry and one module per site |
//! | [`formats`] | Format sorting, codec strings, HLS (`m3u8`) and DASH (`mpd`) manifest parsers |
//! | [`html`] | Tolerant HTML scraping: meta tags, media tags, JSON-LD |
//! | [`http`] | The [`http::Fetcher`] abstraction, request/response types and the `ureq` implementation |
//! | `js` | QuickJS solver for video website player challenges (needs the `js` feature) |
//! | [`kvs`] | The "Kernel Video Sharing" player that many tube sites run |
//! | [`model`] | [`model::Info`], [`model::Format`], [`model::Playlist`]: the data FrostWire reads as JSON |
//! | [`normalize`] | URL normalisation applied before extraction |
//! | [`probe`] | The central dead-link check and sniffing of what a direct link serves |
//! | [`scrape`] | Helpers shared by extractors: JSON lookup, HLS/DASH expansion, `finish` |
//! | [`url`] | A small URL type plus percent-encoding helpers |
//! | [`util`] | Parsing helpers: durations, dates, counts, cookies, entity decoding, `par_map` |
//!
//! # Cargo features
//!
//! | Feature | Default | Effect |
//! |---------|---------|--------|
//! | `js` | yes | Compiles the `js` module and its QuickJS dependency (`rquickjs`). It runs yt-dlp's player challenge solver. Without it the library still builds and works for every other site; the formats that need a solved challenge are unavailable and [`api::warm_up`] returns `None`. |
//!
//! ```toml
//! # Everything except the JavaScript engine (smaller, no C compiler needed for QuickJS):
//! telluride-rs = { version = "49", default-features = false }
//! ```
//!
//! # The FrostWire contract
//!
//! FrostWire parses what Telluride prints; the following is its API and is pinned by
//! `tests/test_output_contract.rs`:
//!
//! - stdout starts with a banner whose first line contains `Build N` ([`app::BUILD`]) and which
//!   never contains `{`; the JSON begins at the first `{` of stdout.
//! - `-m URL` prints one JSON object ([`model::Info`]); `-p URL` prints a playlist object
//!   ([`model::Playlist`], `"type": "playlist"`).
//! - Any stdout line containing `ERROR:` is a failure and the exit status is non-zero. The text
//!   after `ERROR: ` is the [`Error`]'s `Display`.
//! - Download mode prints `[download] Destination: <file>` and yt-dlp-shaped progress lines.
//!
//! # Stability
//!
//! Versions track **Telluride build numbers**: the major version is the build ([`app::BUILD`],
//! always equal to `CARGO_PKG_VERSION_MAJOR`). A new build ships weekly, mostly with site
//! fixes. The JSON contract above is stable; the Rust API may change between builds, so pin an
//! exact version if you depend on it.
//!
//! # Minimum supported Rust version
//!
//! Rust **1.85** (edition 2021). It is raised only with a new build number.
//!
//! # License
//!
//! MIT. Copyright 2020 onwards FrostWire LLC. The extractor logic, format sorting and
//! the challenge-solver bundle are ported from [yt-dlp](https://github.com/yt-dlp/yt-dlp)
//! (public domain, Unlicense); the ledger `docs/PORTED.tsv` records which yt-dlp file and
//! commit each module mirrors.

pub mod api;
pub mod app;
pub mod cli;
pub mod container;
pub mod download;
pub mod error;
pub mod extractor;
pub mod formats;
pub mod html;
pub mod http;
#[cfg(feature = "js")]
pub mod js;
pub mod kvs;
pub mod model;
pub mod normalize;
pub mod probe;
pub mod scrape;
pub mod url;
pub mod util;

pub use error::{Error, Result};
