//! Vocaroo extractor: matching, extraction, failure paths, live smoke.

mod common;
use std::collections::BTreeMap;
use std::io::Cursor;
use telluride::error::{Error, Result};
use telluride::extractor::vocaroo::{audio_id, media_subdomain, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::http::{Fetcher, Method, Request, Response, Stream};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

/// Answers HEAD requests with a status and an optional upload-timestamp header.
struct Head {
    status: u16,
    timestamp: Option<&'static str>,
    seen: std::sync::Mutex<Vec<(Method, String, Option<String>)>>,
}

impl Fetcher for Head {
    fn fetch(&self, req: &Request) -> Result<Response> {
        self.seen.lock().unwrap().push((
            req.method,
            req.url.clone(),
            req.headers.get("Referer").cloned(),
        ));
        let mut headers = BTreeMap::new();
        if let Some(t) = self.timestamp {
            headers.insert("x-bz-upload-timestamp".to_string(), t.to_string());
        }
        Ok(Response {
            status: self.status,
            final_url: req.url.clone(),
            headers,
            body: Vec::new(),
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

fn head(status: u16, timestamp: Option<&'static str>) -> Head {
    Head {
        status,
        timestamp,
        seen: Default::default(),
    }
}

fn video(f: &dyn Fetcher, url: &str) -> std::result::Result<Info, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    match extract(&ctx, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

#[test]
fn test_vocaroo_suitable_matrix() {
    for ok in [
        "https://vocaroo.com/1de8yA3LNe77",
        "https://www.vocaroo.com/embed/1de8yA3LNe77",
        "https://voca.ro/1de8yA3LNe77",
        "http://voca.ro/abc",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://vocaroo.com/",
        "https://notvocaroo.com/abc",
        "https://example.com/vocaroo.com/abc",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        audio_id(&Url::parse("https://voca.ro/embed/xyz?x=1").unwrap()).as_deref(),
        Some("xyz")
    );
}

#[test]
fn test_vocaroo_media_host_depends_on_the_id_shape() {
    assert_eq!(media_subdomain("1de8yA3LNe77"), "media1");
    assert_eq!(media_subdomain("abcdefghij"), "media1");
    assert_eq!(media_subdomain("abcdefghijkl"), "media");
    assert_eq!(media_subdomain("short"), "media");
}

#[test]
fn test_vocaroo_recording_with_referer_and_upload_time() {
    let f = head(200, Some("1675036800000"));
    let i = video(&f, "https://vocaroo.com/1de8yA3LNe77").unwrap();
    assert_eq!(i.id, "1de8yA3LNe77");
    assert_eq!(i.title, "Vocaroo video #1de8yA3LNe77");
    assert_eq!(i.upload_date.as_deref(), Some("20230130"));
    let f0 = &i.formats[0];
    assert_eq!(
        (f0.url.as_str(), f0.ext.as_str(), f0.vcodec.as_str()),
        ("https://media1.vocaroo.com/mp3/1de8yA3LNe77", "mp3", "none")
    );
    assert_eq!(
        f0.http_headers.get("Referer").map(String::as_str),
        Some("https://vocaroo.com/")
    );
    let seen = f.seen.lock().unwrap();
    assert_eq!(
        seen[0],
        (
            Method::Head,
            "https://media1.vocaroo.com/mp3/1de8yA3LNe77".to_string(),
            Some("https://vocaroo.com/".to_string())
        )
    );
}

#[test]
fn test_vocaroo_missing_recording_and_bad_headers() {
    assert!(matches!(
        video(&head(404, None), "https://voca.ro/gone"),
        Err(Error::Http { status: 404, .. })
    ));
    let i = video(&head(200, Some("not a number")), "https://voca.ro/abc").unwrap();
    assert_eq!(i.upload_date, None);
    assert!(video(&common::MockFetcher::offline(), "https://voca.ro/abc").is_err());
}

#[test]
fn test_vocaroo_rejects_foreign_url() {
    let f = head(200, None);
    let ctx = Context {
        fetcher: &f,
        max_entries: 1,
    };
    assert!(EXTRACTOR
        .extract(&ctx, &Url::parse("https://example.com/").unwrap())
        .is_err());
}

#[test]
#[ignore = "live network"]
fn test_vocaroo_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://vocaroo.com/1de8yA3LNe77").unwrap();
    eprintln!("{:?} {}", i.upload_date, i.formats[0].url);
    assert_eq!(i.upload_date.as_deref(), Some("20230130"));
}
