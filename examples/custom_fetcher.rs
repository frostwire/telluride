//! Run a complete extraction **offline**, by implementing [`telluride::http::Fetcher`] over an
//! in-memory map. A tutorial.
//!
//! Every byte of network traffic in Telluride goes through the [`Fetcher`] trait. Extractors,
//! the dead-link probe and the downloader all receive a `&dyn Fetcher`, never an HTTP client.
//! That is how Telluride's own tests run thousands of extractions with no network, and how an
//! application can plug in its own HTTP stack, cache or proxy.
//!
//! This example walks through the three steps:
//!
//! 1. **Implement the trait.** Two required methods: [`Fetcher::fetch`] returns a whole page
//!    (HTML, JSON, a manifest) as a [`Response`]; [`Fetcher::open`] returns a streaming
//!    [`Stream`] for media. A non-2xx status is *not* an error at this level: return it as data and
//!    let the caller decide.
//! 2. **Serve a site.** Here: one HTML page that offers two MP4 links. One link is alive and
//!    one answers `403`, the way some CDNs refuse non-browser clients.
//! 3. **Extract.** [`telluride::app::extract_video`] picks the extractor (no site-specific one
//!    matches `videos.example.org`, so the generic one scrapes the page), then the **central
//!    dead-link probe** asks each link for its first bytes through `open` and drops the dead one.
//!    The fetcher records every request it served, so you can see exactly what Telluride asked for.
//!
//! The fetcher is `Sync` because the probe checks links in parallel threads: shared state
//! (the request log) therefore sits behind a `Mutex`.
//!
//! Everything is deterministic. The program asserts what it prints and exits non-zero if the
//! pipeline ever stops behaving this way.
//!
//! # Running
//!
//! ```text
//! cargo run --example custom_fetcher
//! ```

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Mutex;
use telluride::app::extract_video;
use telluride::error::{Error, Result};
use telluride::extractor::Context;
use telluride::http::{Fetcher, Request, Response, Stream};
use telluride::model::MAX_PLAYLIST_ENTRIES;

/// A stand-in for the web: pages by URL, and media by URL.
struct FakeWeb {
    /// `url -> (status, content type, body)` for [`Fetcher::fetch`].
    pages: BTreeMap<&'static str, (u16, &'static str, &'static str)>,
    /// `url -> (status, content type, first bytes)` for [`Fetcher::open`].
    media: BTreeMap<&'static str, (u16, &'static str, &'static [u8])>,
    /// Every request seen, as `"METHOD url"`, in arrival order.
    log: Mutex<Vec<String>>,
}

impl FakeWeb {
    /// Writes a line to the request log. A poisoned lock still holds the data we want.
    fn record(&self, req: &Request, kind: &str) {
        let mut log = self.log.lock().unwrap_or_else(|e| e.into_inner());
        log.push(format!("{kind} {}", req.url));
    }

    /// The log so far.
    fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Fetcher for FakeWeb {
    /// Pages: HTML, JSON, manifests. The whole body is returned at once.
    fn fetch(&self, req: &Request) -> Result<Response> {
        self.record(req, "FETCH");
        let (status, content_type, body) =
            self.pages
                .get(req.url.as_str())
                .copied()
                .unwrap_or((404, "text/plain", "not found"));
        Ok(Response {
            status,
            // After redirects. This fake never redirects, so it is the requested URL.
            final_url: req.url.clone(),
            // Header names are lower-cased in a Response.
            headers: BTreeMap::from([("content-type".to_string(), content_type.to_string())]),
            body: body.as_bytes().to_vec(),
        })
    }

    /// Media: a streaming reader. Telluride's probe reads only the first 256 bytes.
    fn open(&self, req: &Request) -> Result<Stream> {
        self.record(req, "OPEN ");
        match self.media.get(req.url.as_str()) {
            Some(&(status, content_type, bytes)) => Ok(Stream {
                status,
                headers: BTreeMap::from([("content-type".to_string(), content_type.to_string())]),
                reader: Box::new(Cursor::new(bytes.to_vec())),
            }),
            // A transport failure (as opposed to an HTTP status) is an `Error::Network`.
            None => Err(Error::Network(format!("connection refused: {}", req.url))),
        }
    }
}

/// The site: a page with two download links, one alive and one that answers 403.
fn site() -> FakeWeb {
    let page = r#"<!doctype html>
<html><head>
  <title>Sunset over the bay</title>
  <meta property="og:description" content="Ten seconds of waves.">
  <meta property="og:image" content="/thumbs/sunset.jpg">
</head><body>
  <video controls>
    <source src="https://cdn.example.org/sunset-720.mp4" type="video/mp4">
    <source src="https://cdn.example.org/sunset-1080.mp4" type="video/mp4">
  </video>
</body></html>"#;
    FakeWeb {
        pages: BTreeMap::from([(
            "https://videos.example.org/sunset",
            (200, "text/html", page),
        )]),
        media: BTreeMap::from([
            // The first bytes of a real MP4: a `ftyp` box.
            (
                "https://cdn.example.org/sunset-720.mp4",
                (
                    206,
                    "video/mp4",
                    &b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00"[..],
                ),
            ),
            // The CDN refuses this one: Telluride must not offer it.
            (
                "https://cdn.example.org/sunset-1080.mp4",
                (403, "text/html", &b"Forbidden"[..]),
            ),
        ]),
        log: Mutex::new(Vec::new()),
    }
}

fn main() {
    let web = site();
    let ctx = Context {
        fetcher: &web,
        max_entries: MAX_PLAYLIST_ENTRIES,
    };

    // --- 1. A successful extraction -------------------------------------------------------
    let info = extract_video(&ctx, "https://videos.example.org/sunset")
        .expect("the fake site serves this page");

    println!("title:       {}", info.title);
    println!("extractor:   {}", info.extractor_key);
    println!("description: {:?}", info.description);
    println!("thumbnail:   {:?}", info.thumbnail);
    println!("formats left after the dead-link check:");
    for format in &info.formats {
        println!("  {}  {}", format.format_id, format.url);
    }

    // The 403 link was dropped by the central probe; only the alive one remains.
    assert_eq!(info.title, "Sunset over the bay");
    assert_eq!(info.extractor_key, "Generic");
    assert_eq!(info.formats.len(), 1, "the 403 link must be dropped");
    assert_eq!(
        info.formats[0].url,
        "https://cdn.example.org/sunset-720.mp4"
    );
    // The relative thumbnail was resolved against the page URL.
    assert_eq!(
        info.thumbnail.as_deref(),
        Some("https://videos.example.org/thumbs/sunset.jpg")
    );

    // Because every request went through our trait, we can see exactly what was asked.
    // The probe checks the links in parallel threads, so the order of the `OPEN` lines varies from
    // run to run: sort everything after the first (sequential) page fetch to keep the output stable.
    let mut requests = web.requests();
    requests[1..].sort();
    println!("\nrequests Telluride made:");
    for line in &requests {
        println!("  {line}");
    }
    assert_eq!(requests[0], "FETCH https://videos.example.org/sunset");
    assert_eq!(requests.iter().filter(|r| r.starts_with("OPEN")).count(), 2);

    // --- 2. A failure is a typed error -----------------------------------------------------
    // The fake answers 404 to a page it does not know; the generic extractor turns it into an
    // `Error::Http`, and `Display` is the text that follows `ERROR: ` in FrostWire's output.
    match extract_video(&ctx, "https://videos.example.org/missing") {
        Err(error @ Error::Http { status: 404, .. }) => {
            println!("\nmissing page -> ERROR: {error}");
        }
        other => panic!("expected an HTTP 404, got {other:?}"),
    }

    // --- 3. The same fetcher drives the JSON API --------------------------------------------
    // `api::query_video_json` is what the Android app calls: JSON text, or `None`.
    let json = telluride::api::query_video_json(&web, "https://videos.example.org/sunset")
        .expect("same page, same answer");
    assert!(json.contains("sunset-720.mp4") && !json.contains("sunset-1080.mp4"));
    println!(
        "\nJSON: {} bytes, FrostWire-compatible keys included",
        json.len()
    );
}
