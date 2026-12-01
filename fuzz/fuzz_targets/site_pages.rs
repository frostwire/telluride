#![no_main]
//! Every site extractor against arbitrary page and API bodies: whatever the
//! "server" answers (for any URL, any method) the extractor must return, not
//! panic or hang. One sample URL per extractor comes from `SAMPLE_URLS`.
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeMap;
use std::io::Cursor;
use telluride::error::Result;
use telluride::extractor::{find, Context};
use telluride::http::{Fetcher, Request, Response, Stream};
use telluride::scrape::SAMPLE_URLS;
use telluride::url::Url;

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
    let stub = Stub(data.to_vec());
    let ctx = Context {
        fetcher: &stub,
        max_entries: 50,
    };
    for sample in SAMPLE_URLS {
        let Ok(url) = Url::parse(sample) else { continue };
        if let Some(extractor) = find(&url) {
            let _ = extractor.extract(&ctx, &url);
        }
    }
});
