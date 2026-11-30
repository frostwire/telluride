#![no_main]
//! What the Android JNI layer runs: `api::query_video_answer` and `query_playlist_json` on an
//! arbitrary URL string (the app passes whatever a user pasted), against a server that answers
//! with the other half of the input. Never a panic; a failure is a reason, not a hang.
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeMap;
use std::io::Cursor;
use telluride::error::Result;
use telluride::http::{Fetcher, Request, Response, Stream};

struct Stub(Vec<u8>);

impl Fetcher for Stub {
    fn fetch(&self, req: &Request) -> Result<Response> {
        Ok(Response {
            status: 200,
            final_url: req.url.clone(),
            headers: BTreeMap::from([("content-type".to_string(), "text/html".to_string())]),
            body: self.0.clone(),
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
    let split = (data.first().copied().unwrap_or(0) as usize).min(data.len().saturating_sub(1));
    let rest = data.get(1..).unwrap_or(&[]);
    let (url, body) = rest.split_at(split.min(rest.len()));
    let url = String::from_utf8_lossy(url);
    let stub = Stub(body.to_vec());
    let _ = telluride::api::query_video_answer(&stub, &url);
    let _ = telluride::api::query_video_json(&stub, &url);
    let _ = telluride::api::query_playlist_json(&stub, &url);
});
