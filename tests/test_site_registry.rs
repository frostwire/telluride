//! Cross-cutting checks of the site extractors: sample URLs, the registry,
//! and the replay of the `site_pages` fuzz target's inputs.

use std::collections::BTreeMap;
use std::io::Cursor;
use telluride::error::Result;
use telluride::extractor::{find, Context, REGISTRY};
use telluride::http::{Fetcher, Request, Response, Stream};
use telluride::scrape::SAMPLE_URLS;
use telluride::url::Url;

/// The extractor keys that ship with a sample URL in `SAMPLE_URLS`.
const SITE_KEYS: &[&str] = &[
    "Soundcloud",
    "Vocaroo",
    "simplecast",
    "Spreaker",
    "AudioBoom",
    "Bandlab",
    "Audius",
    "Jamendo",
    "Vidyard",
    "wikimedia.org",
    "TwitchVod",
    "Rutube",
    "Pinterest",
    "Flickr",
    "PeerTube",
    "ArchiveOrg",
    "Bandcamp",
    "BitChute",
    "Bluesky",
    "Coub",
    "Imgur",
    "MedalTV",
    "Mixcloud",
    "Odnoklassniki",
    "Rumble",
    "Streamable",
    "TedTalk",
    "TwitchClips",
    "Vimeo",
    "VidLii",
    "Instagram",
    "Twitter",
    "TwitterBroadcast",
    "Threads",
    "PornHub",
    "RedTube",
    "YouPorn",
    "Tube8",
];

#[test]
fn test_every_sample_url_is_claimed_by_a_specific_extractor() {
    for s in SAMPLE_URLS {
        let u = Url::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"));
        let e = find(&u).unwrap_or_else(|| panic!("{s}: nobody claims it"));
        assert_ne!(e.key(), "Generic", "{s} falls through to Generic");
    }
}

#[test]
fn test_every_ported_site_has_a_sample_url() {
    let mut per_key: BTreeMap<&str, usize> = BTreeMap::new();
    for s in SAMPLE_URLS {
        let u = Url::parse(s).unwrap();
        *per_key.entry(find(&u).unwrap().key()).or_default() += 1;
        eprintln!("{s} -> {}", find(&u).unwrap().key());
    }
    for key in SITE_KEYS {
        assert!(
            per_key.get(key).is_some_and(|n| *n >= 1),
            "{key} needs a sample URL"
        );
        assert!(
            REGISTRY.iter().any(|e| e.key() == *key),
            "{key} is not registered"
        );
    }
}

/// Answers every request, whatever the URL or method, with the same body.
struct Everywhere(Vec<u8>);

impl Fetcher for Everywhere {
    fn fetch(&self, req: &Request) -> Result<Response> {
        Ok(Response {
            status: 200,
            final_url: req.url.clone(),
            headers: BTreeMap::new(),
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

/// The same property the `site_pages` fuzz target checks, on hand-picked bodies.
#[test]
fn test_site_extractors_survive_empty_and_hostile_bodies() {
    let bodies: [&[u8]; 8] = [
        b"",
        b"{",
        b"[]",
        b"null",
        &[0xff, 0xfe, 0x00],
        b"<html><script>{\"a\":[}</script>",
        br#"{"status":2,"media":[{}],"data":{"clip":{}},"video":{"files":{"progressive":[{}]}}}"#,
        b"data-options='{\"flashvars\":{}}' data-tralbum='{}' __NEXT_DATA__",
    ];
    for body in bodies {
        let f = Everywhere(body.to_vec());
        let ctx = Context {
            fetcher: &f,
            max_entries: 50,
        };
        for s in SAMPLE_URLS {
            let u = Url::parse(s).unwrap();
            let _ = find(&u).unwrap().extract(&ctx, &u);
        }
    }
}
