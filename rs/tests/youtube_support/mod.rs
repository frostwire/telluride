//! Test support for the YouTube tests: a `Fetcher` that routes by URL *and*
//! request body (both InnerTube clients POST to the same URL), and loaders
//! for the recorded fixtures.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Mutex;
use telluride::error::{Error, Result};
use telluride::http::{Fetcher, Method, Request, Response, Stream};

type Matcher = Box<dyn Fn(&Request) -> bool + Send + Sync>;

/// Answers requests from an ordered list of `(matcher, response)` rules; the
/// first matching rule wins and unmatched requests get a 404.
#[derive(Default)]
pub struct RouteFetcher {
    rules: Vec<(Matcher, Response)>,
    seen: Mutex<Vec<(Method, String, String)>>,
    offline: bool,
}

pub fn response(status: u16, body: Vec<u8>) -> Response {
    Response {
        status,
        final_url: String::new(),
        headers: BTreeMap::new(),
        body,
    }
}

impl RouteFetcher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn offline() -> Self {
        RouteFetcher {
            offline: true,
            ..Self::default()
        }
    }

    /// Any request whose URL contains `needle` (and method matches).
    pub fn route(
        mut self,
        method: Method,
        needle: &str,
        body_needle: Option<&str>,
        status: u16,
        body: Vec<u8>,
    ) -> Self {
        let needle = needle.to_string();
        let body_needle = body_needle.map(str::to_string);
        self.rules.push((
            Box::new(move |r: &Request| {
                r.method == method
                    && r.url.contains(&needle)
                    && body_needle
                        .as_ref()
                        .is_none_or(|b| String::from_utf8_lossy(&r.body).contains(b.as_str()))
            }),
            response(status, body),
        ));
        self
    }

    pub fn get(self, needle: &str, status: u16, body: impl Into<Vec<u8>>) -> Self {
        self.route(Method::Get, needle, None, status, body.into())
    }

    /// A POST whose body contains `body_needle`.
    pub fn post(
        self,
        needle: &str,
        body_needle: &str,
        status: u16,
        body: impl Into<Vec<u8>>,
    ) -> Self {
        self.route(Method::Post, needle, Some(body_needle), status, body.into())
    }

    /// `(method, url, body)` of every request so far.
    pub fn requests(&self) -> Vec<(Method, String, String)> {
        self.seen.lock().unwrap().clone()
    }

    pub fn urls(&self) -> Vec<String> {
        self.requests().into_iter().map(|(_, u, _)| u).collect()
    }
}

impl Fetcher for RouteFetcher {
    fn fetch(&self, req: &Request) -> Result<Response> {
        self.seen.lock().unwrap().push((
            req.method,
            req.url.clone(),
            String::from_utf8_lossy(&req.body).into_owned(),
        ));
        if self.offline {
            return Err(Error::Network("connection reset by peer".into()));
        }
        for (matches, resp) in &self.rules {
            if matches(req) {
                return Ok(Response {
                    final_url: req.url.clone(),
                    ..resp.clone()
                });
            }
        }
        Ok(response(404, b"not found".to_vec()))
    }

    fn open(&self, req: &Request) -> Result<Stream> {
        let r = self.fetch(req)?;
        Ok(Stream {
            status: r.status,
            headers: r.headers,
            reader: Box::new(std::io::Cursor::new(r.body)),
        })
    }
}

/// The recorded real player (`player_es6` build b485e332), gunzipped.
pub fn real_player_js() -> String {
    let gz = super::common::fixture_bytes("js/player_es6_b485e332.js.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_string(&mut text)
        .expect("fixture is gzip text");
    text
}

pub const VIDEO_ID: &str = "jNQXAC9IVRw";
pub const PLAYER_URL_FRAGMENT: &str = "/s/player/b485e332/player_es6.vflset/en_US/base.js";

/// A fresh cache directory for one test.
pub fn temp_cache(
    name: &str,
) -> (
    telluride::extractor::youtube::challenges::Cache,
    std::path::PathBuf,
) {
    let dir = std::env::temp_dir().join(format!("telluride-yt-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    (
        telluride::extractor::youtube::challenges::Cache::at(&dir),
        dir,
    )
}

/// The happy-path fetcher: recorded watch page, both clients, real player.
pub fn full_fetcher() -> RouteFetcher {
    use super::common::fixture;
    RouteFetcher::new()
        .get(
            "/watch?v=jNQXAC9IVRw",
            200,
            fixture("youtube/watch_jNQXAC9IVRw.html"),
        )
        .post(
            "/youtubei/v1/player",
            "TVHTML5",
            200,
            fixture("youtube/player_tv_samsung_jNQXAC9IVRw.json"),
        )
        .post(
            "/youtubei/v1/player",
            "VISIONOS",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        )
        .get(PLAYER_URL_FRAGMENT, 200, real_player_js())
}
