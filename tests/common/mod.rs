//! Shared test helpers: a fixture-backed `Fetcher` so no test touches the network.
#![allow(dead_code)]

pub mod container;
pub mod loopback;

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Mutex;
use telluride::error::{Error, Result};
use telluride::http::{Fetcher, Method, Request, Response, Stream};

/// The `ffmpeg` on `PATH`, if any. Only tests use it, to make real media (Telluride itself never
/// looks for or starts ffmpeg).
pub fn find_ffmpeg() -> Option<PathBuf> {
    let name = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(&name))
        .find(|p| p.is_file())
}

/// Reads `tests/fixtures/<rel>` as text.
pub fn fixture(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
}

/// Reads `tests/fixtures/<rel>` as bytes.
pub fn fixture_bytes(rel: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(rel);
    std::fs::read(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
}

/// Serves canned answers and records every request it saw.
#[derive(Default)]
pub struct MockFetcher {
    routes: BTreeMap<String, Response>,
    seen: Mutex<Vec<(Method, String, Vec<u8>)>>,
    seen_headers: Mutex<Vec<(String, BTreeMap<String, String>)>>,
    fail_network: bool,
}

impl MockFetcher {
    /// An empty mock: every URL answers 404.
    pub fn new() -> Self {
        Self::default()
    }

    /// A mock whose every request fails like a dropped connection.
    pub fn offline() -> Self {
        MockFetcher {
            fail_network: true,
            ..Self::default()
        }
    }

    fn key(method: Method, url: &str) -> String {
        match method {
            Method::Post => format!("POST {url}"),
            _ => url.to_string(),
        }
    }

    /// Answers `url` with a 200 and `body`.
    pub fn page(self, url: &str, body: &str) -> Self {
        self.route(
            url,
            200,
            "text/html; charset=utf-8",
            body.as_bytes().to_vec(),
        )
    }

    /// Answers a POST to `url` with a 200 JSON `body`.
    pub fn post_json(mut self, url: &str, body: &str) -> Self {
        self.routes.insert(
            Self::key(Method::Post, url),
            Response {
                status: 200,
                final_url: url.to_string(),
                headers: BTreeMap::from([(
                    "content-type".to_string(),
                    "application/json".to_string(),
                )]),
                body: body.as_bytes().to_vec(),
            },
        );
        self
    }

    /// Answers `url` with a full custom response.
    pub fn route(mut self, url: &str, status: u16, content_type: &str, body: Vec<u8>) -> Self {
        self.routes.insert(
            url.to_string(),
            Response {
                status,
                final_url: url.to_string(),
                headers: BTreeMap::from([("content-type".to_string(), content_type.to_string())]),
                body,
            },
        );
        self
    }

    /// Makes `from` redirect (as `final_url`) to the content registered for `to`.
    pub fn redirect(mut self, from: &str, to: &str) -> Self {
        if let Some(r) = self.routes.get(to).cloned() {
            self.routes.insert(
                from.to_string(),
                Response {
                    final_url: to.to_string(),
                    ..r
                },
            );
        }
        self
    }

    /// Adds a response header to an already registered route (`Set-Cookie`
    /// lines are joined with `\n`, as `UreqFetcher` does).
    pub fn with_header(mut self, url: &str, name: &str, value: &str) -> Self {
        if let Some(r) = self.routes.get_mut(url) {
            r.headers
                .entry(name.to_ascii_lowercase())
                .and_modify(|old| {
                    old.push('\n');
                    old.push_str(value);
                })
                .or_insert_with(|| value.to_string());
        }
        self
    }

    /// The headers of every request made to exactly `url`, in order.
    pub fn request_headers(&self, url: &str) -> Vec<BTreeMap<String, String>> {
        self.seen_headers
            .lock()
            .unwrap()
            .iter()
            .filter(|(u, _)| u == url)
            .map(|(_, h)| h.clone())
            .collect()
    }

    /// URLs requested so far, in order.
    pub fn requested(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|(_, u, _)| u.clone())
            .collect()
    }
}

impl Fetcher for MockFetcher {
    fn fetch(&self, req: &Request) -> Result<Response> {
        self.seen
            .lock()
            .unwrap()
            .push((req.method, req.url.clone(), req.body.clone()));
        self.seen_headers
            .lock()
            .unwrap()
            .push((req.url.clone(), req.headers.clone()));
        if self.fail_network {
            return Err(Error::Network("connection reset by peer".into()));
        }
        Ok(self
            .routes
            .get(&Self::key(req.method, &req.url))
            .cloned()
            .unwrap_or(Response {
                status: 404,
                final_url: req.url.clone(),
                headers: BTreeMap::new(),
                body: b"not found".to_vec(),
            }))
    }

    fn open(&self, req: &Request) -> Result<Stream> {
        let r = self.fetch(req)?;
        Ok(Stream {
            status: r.status,
            headers: r.headers,
            reader: Box::new(Cursor::new(r.body)),
        })
    }
}

/// Holds manifest responses until the expected requests overlap or the wait expires.
pub struct ManifestFetcher {
    mock: MockFetcher,
    expected: usize,
    counts: Mutex<ManifestCounts>,
    ready: std::sync::Condvar,
}

#[derive(Default)]
struct ManifestCounts {
    total: usize,
    active: usize,
    peak: usize,
}

impl ManifestFetcher {
    /// Wraps a fixture without delaying page or API requests.
    pub fn new(mock: MockFetcher, expected: usize) -> Self {
        Self {
            mock,
            expected,
            counts: Mutex::default(),
            ready: std::sync::Condvar::new(),
        }
    }

    /// Checks both the request count and the maximum number waiting together.
    pub fn assert_overlap(&self) {
        let counts = self.counts.lock().unwrap();
        assert_eq!(counts.total, self.expected, "manifest requests");
        assert_eq!(counts.peak, self.expected, "concurrent manifest requests");
    }
}

impl Fetcher for ManifestFetcher {
    fn fetch(&self, req: &Request) -> Result<Response> {
        let path = req.url.split('?').next().unwrap();
        if path.ends_with(".m3u8") || path.ends_with(".mpd") {
            let mut counts = self.counts.lock().unwrap();
            counts.total += 1;
            counts.active += 1;
            counts.peak = counts.peak.max(counts.active);
            if counts.total == self.expected {
                self.ready.notify_all();
            }
            let (mut counts, _) = self
                .ready
                .wait_timeout_while(counts, std::time::Duration::from_secs(2), |c| {
                    c.total < self.expected
                })
                .unwrap();
            counts.active -= 1;
        }
        self.mock.fetch(req)
    }

    fn open(&self, req: &Request) -> Result<Stream> {
        self.mock.open(req)
    }
}
