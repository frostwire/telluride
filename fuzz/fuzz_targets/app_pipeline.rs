#![no_main]
//! The whole pipeline of a query (`app::extract_video`: extractor, default Referer, dead-link
//! check with content sniffing, deferred playlists, Cloudflare detection) for every extractor's
//! sample URL, against a "server" that answers anything: any status, any content type, a media
//! link that serves a page or a playlist, a bot-check page. It must return, not panic or hang.
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeMap;
use std::io::Cursor;
use telluride::error::Result;
use telluride::extractor::Context;
use telluride::http::{Fetcher, Request, Response, Stream};
use telluride::scrape::SAMPLE_URLS;

struct Stub {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl Stub {
    fn from(data: &[u8]) -> Stub {
        let status = [200, 206, 403, 410, 429, 503, 404, 301][(data.first().copied().unwrap_or(0) % 8) as usize];
        let content_type = [
            "text/html",
            "video/mp4",
            "application/vnd.apple.mpegurl",
            "application/dash+xml",
            "application/json",
            "",
        ][(data.get(1).copied().unwrap_or(0) % 6) as usize];
        let mut headers = BTreeMap::new();
        if !content_type.is_empty() {
            headers.insert("content-type".to_string(), content_type.to_string());
        }
        if data.get(2).copied().unwrap_or(0) % 5 == 0 {
            headers.insert("cf-mitigated".to_string(), "challenge".to_string());
        }
        Stub {
            status,
            headers,
            body: data.get(3..).unwrap_or(&[]).to_vec(),
        }
    }
}

impl Fetcher for Stub {
    fn fetch(&self, req: &Request) -> Result<Response> {
        Ok(Response {
            status: self.status,
            final_url: req.url.clone(),
            headers: self.headers.clone(),
            body: self.body.clone(),
        })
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

fuzz_target!(|data: &[u8]| {
    let stub = Stub::from(data);
    let ctx = Context {
        fetcher: &stub,
        max_entries: 50,
    };
    for sample in SAMPLE_URLS {
        let _ = telluride::app::extract_video(&ctx, sample);
    }
});
