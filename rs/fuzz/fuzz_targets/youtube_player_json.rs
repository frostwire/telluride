#![no_main]
//! Arbitrary bytes as the watch page and as every InnerTube answer: the
//! whole `-m` path must return Ok or Err and never panic.
use libfuzzer_sys::fuzz_target;
use telluride::error::Result;
use telluride::extractor::youtube::challenges::Cache;
use telluride::extractor::youtube::extract_video;
use telluride::extractor::youtube::player::parse_player_response;
use telluride::http::{Fetcher, Request, Response, Stream};

struct Canned(Vec<u8>);

impl Fetcher for Canned {
    fn fetch(&self, _req: &Request) -> Result<Response> {
        Ok(Response {
            status: 200,
            final_url: String::new(),
            headers: Default::default(),
            body: self.0.clone(),
        })
    }
    fn open(&self, req: &Request) -> Result<Stream> {
        let r = self.fetch(req)?;
        Ok(Stream { status: r.status, headers: r.headers, reader: Box::new(std::io::Cursor::new(r.body)) })
    }
}

fuzz_target!(|data: &[u8]| {
    let _ = parse_player_response(data);
    let _ = extract_video(&Canned(data.to_vec()), "jNQXAC9IVRw", &Cache::disabled());
});
