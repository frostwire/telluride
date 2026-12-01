//! SoundCloud extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::soundcloud::{classify, scrape_client_id, Target, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const CID: &str = "abcdefghijklmnopqrstuvwxyzABCDEF";
const T160: &str = "https://api-v2.soundcloud.com/media/soundcloud:tracks:293/fa250033-f3ae-45f5-a97d-5f743bced495/stream/hls";
const T96: &str = "https://api-v2.soundcloud.com/media/soundcloud:tracks:293/f5da7ef8-a128-4514-8fa8-e178ceea2814/stream/hls";

fn run(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract(&ctx, url)
}

fn video(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Info, Error> {
    match run(f, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

fn site() -> MockFetcher {
    MockFetcher::new()
        .page(
            "https://soundcloud.com/",
            &fixture("sites/soundcloud/home.html"),
        )
        .page(
            "https://a-v2.sndcdn.com/assets/0-aaaaaaaa.js",
            &fixture("sites/soundcloud/0.js"),
        )
        .page(
            "https://a-v2.sndcdn.com/assets/55-bbbbbbbb.js",
            &fixture("sites/soundcloud/55.js"),
        )
}

fn track_site() -> MockFetcher {
    site()
        .page(
            &format!("https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/forss/flickermood&client_id={CID}"),
            &fixture("sites/soundcloud/flickermood.json"),
        )
        .page(&format!("{T160}?client_id={CID}"), r#"{"url":"https://cf.example/160/playlist.m3u8"}"#)
        .page(&format!("{T96}?client_id={CID}"), r#"{"url":"https://cf.example/96/playlist.m3u8"}"#)
}

#[test]
fn test_soundcloud_suitable_matrix() {
    for ok in [
        "https://soundcloud.com/forss/flickermood",
        "http://soundcloud.com/ethmusic/lostin-powers-she-so-heavy",
        "https://m.soundcloud.com/forss/flickermood",
        "https://soundcloud.com/forss/flickermood/s-AbCdEf?si=1",
        "https://soundcloud.com/the-concept-band/sets/the-royal-concept-ep",
        "https://soundcloud.com/forss",
        "https://soundcloud.com/forss/tracks",
        "https://soundcloud.com/forss/albums/",
        "https://soundcloud.com/forss/likes?x=1",
        "https://soundcloud.com/forss/reposts",
        "https://api.soundcloud.com/tracks/293",
        "https://api-v2.soundcloud.com/tracks/soundcloud%3Atracks%3A293?secret_token=s-x",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://soundcloud.com/",
        "https://soundcloud.com/stations/track/forss/x",
        "https://soundcloud.com/forss/flickermood/recommended",
        "https://soundcloud.com/forss/flickermood/sets/x",
        "https://notsoundcloud.com/a/b",
        "https://example.com/soundcloud.com/a/b",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        classify(&Url::parse("https://soundcloud.com/a/b/s-tok").unwrap()),
        Some(Target::Track {
            path: "a/b/s-tok".into(),
            token: Some("s-tok".into())
        })
    );
    assert!(matches!(
        classify(&Url::parse("https://soundcloud.com/a/sets/x/s-tok").unwrap()),
        Some(Target::Set { token: Some(_), .. })
    ));
}

#[test]
fn test_soundcloud_client_id_is_scraped_from_the_last_script_that_has_one() {
    assert_eq!(scrape_client_id(&site()).unwrap(), CID);
    let f = MockFetcher::new()
        .page(
            "https://soundcloud.com/",
            "<script src=\"https://x.example/a.js\"></script>",
        )
        .page("https://x.example/a.js", "nothing");
    assert!(scrape_client_id(&f)
        .unwrap_err()
        .to_string()
        .contains("client id"));
    assert!(scrape_client_id(&MockFetcher::new()).is_err());
}

#[test]
fn test_soundcloud_track_from_fixture() {
    let f = track_site();
    let i = video(&f, "https://soundcloud.com/forss/flickermood").unwrap();
    assert_eq!(i.id, "293");
    assert_eq!(i.title, "Flickermood");
    assert_eq!(i.uploader.as_deref(), Some("Forss"));
    assert_eq!(i.duration, Some(213));
    assert_eq!(i.upload_date.as_deref(), Some("20070922"));
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://i1.sndcdn.com/artworks-000067273316-smsiqx-t500x500.jpg")
    );
    let mut ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        ["hls_aac_160k", "hls_aac_96k"],
        "the broken abr preset is skipped"
    );
    let best = i.formats.last().unwrap();
    assert_eq!(
        (
            best.format_id.as_str(),
            best.abr,
            best.ext.as_str(),
            best.vcodec.as_str()
        ),
        ("hls_aac_160k", Some(160.0), "m4a", "none")
    );
    assert_eq!(best.acodec, "mp4a.40.2");
    assert_eq!(best.protocol.as_deref(), Some("m3u8_native"));
    assert_eq!(best.url, "https://cf.example/160/playlist.m3u8");
}

#[test]
fn test_soundcloud_set_is_a_playlist() {
    let set = r#"{"id":99,"title":"The EP","tracks":[{"id":1,"title":"A","permalink_url":"https://soundcloud.com/u/a","duration":61000},{"id":2,"title":"B"}]}"#;
    let f = site().page(&format!("https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/u/sets/ep&client_id={CID}"), set);
    let Extracted::Playlist(p) = run(&f, "https://soundcloud.com/u/sets/ep").unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "The EP");
    assert_eq!(p.entries[0].url, "https://soundcloud.com/u/a");
    assert_eq!(p.entries[0].duration, Some(61));
    assert_eq!(p.entries[1].url, "https://api-v2.soundcloud.com/tracks/2");
}

#[test]
fn test_soundcloud_private_set_fetches_full_tracks_with_the_token() {
    let set = r#"{"id":99,"title":"P","tracks":[{"id":1},{"id":2}]}"#;
    let tracks = r#"[{"id":1,"title":"A","permalink_url":"https://soundcloud.com/u/a"},{"id":2,"title":"B","permalink_url":"https://soundcloud.com/u/b"}]"#;
    let f = site()
        .page(&format!("https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/u/sets/p/s-tok&client_id={CID}"), set)
        .page(&format!("https://api-v2.soundcloud.com/tracks?ids=1%2C2&playlistId=99&playlistSecretToken=s-tok&client_id={CID}"), tracks);
    let Extracted::Playlist(p) = run(&f, "https://soundcloud.com/u/sets/p/s-tok").unwrap() else {
        panic!()
    };
    assert_eq!(
        p.entries
            .iter()
            .map(|e| e.title.as_str())
            .collect::<Vec<_>>(),
        ["A", "B"]
    );
}

#[test]
fn test_soundcloud_api_track_url_and_secret_token() {
    let f = site().page(
        &format!("https://api-v2.soundcloud.com/tracks/293?secret_token=s-x&client_id={CID}"),
        r#"{"id":293,"title":"T","media":{"transcodings":[]}}"#,
    );
    let e = video(&f, "https://api.soundcloud.com/tracks/293?secret_token=s-x").unwrap_err();
    assert!(e.to_string().contains("No video formats"), "{e}");
}

#[test]
fn test_soundcloud_stale_client_id_is_refreshed_once() {
    // The API says 401 for the stale id; the page scrape yields the same fixture id again,
    // so the second attempt fails with the HTTP error rather than looping.
    let f = site().route(
        &format!(
            "https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/a/b&client_id={CID}"
        ),
        401,
        "application/json",
        b"{}".to_vec(),
    );
    assert!(matches!(
        video(&f, "https://soundcloud.com/a/b"),
        Err(Error::Http { status: 401, .. })
    ));
    assert_eq!(
        f.requested()
            .iter()
            .filter(|u| u.as_str() == "https://soundcloud.com/")
            .count(),
        2
    );
}

#[test]
fn test_soundcloud_drm_geo_and_error_paths() {
    let resolve = |p: &str| {
        format!(
            "https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/{p}&client_id={CID}"
        )
    };
    let drm = r#"{"id":1,"media":{"transcodings":[{"url":"https://api-v2.soundcloud.com/x","preset":"aac_160k","format":{"protocol":"ctr-encrypted-hls"}}]}}"#;
    let f = site().page(&resolve("a/b"), drm);
    assert!(video(&f, "https://soundcloud.com/a/b")
        .unwrap_err()
        .to_string()
        .contains("DRM"));
    let f = site().page(
        &resolve("a/b"),
        r#"{"id":1,"policy":"BLOCK","media":{"transcodings":[]}}"#,
    );
    assert!(video(&f, "https://soundcloud.com/a/b")
        .unwrap_err()
        .to_string()
        .contains("geo restriction"));
    let f = site().page(&resolve("a/b"), r#"{"title":"no id"}"#);
    assert!(video(&f, "https://soundcloud.com/a/b")
        .unwrap_err()
        .to_string()
        .contains("track id"));
    let f = site().page(
        &resolve("a/sets/x"),
        r#"{"errors":[{"error_message":"404 - Not Found"}]}"#,
    );
    assert!(run(&f, "https://soundcloud.com/a/sets/x")
        .unwrap_err()
        .to_string()
        .contains("404 - Not Found"));
    let f = site().page(&resolve("a/b"), "not json");
    assert!(matches!(
        video(&f, "https://soundcloud.com/a/b"),
        Err(Error::Parse(_))
    ));
    let f = MockFetcher::new();
    assert!(video(&f, "https://soundcloud.com/a/b").is_err());
}

#[test]
fn test_soundcloud_preview_progressive_and_premium_transcodings() {
    let body = r#"{"id":5,"title":"T","media":{"transcodings":[
        {"url":"https://api-v2.soundcloud.com/m/p/stream/progressive","preset":"mp3_0_1","format":{"protocol":"progressive","mime_type":"audio/mpeg"},"snipped":true},
        {"url":"https://api-v2.soundcloud.com/m/h/stream/hls","preset":"aac_256k","quality":"hq","format":{"protocol":"hls","mime_type":"audio/mp4; codecs=\"mp4a.40.2\""}},
        {"url":"https://api-v2.soundcloud.com/m/o/stream/progressive","preset":"opus_0_0","format":{"protocol":"hls","mime_type":"audio/ogg; codecs=\"opus\""}}]}}"#;
    let f = site()
        .page(&format!("https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/a/b&client_id={CID}"), body)
        .page(&format!("https://api-v2.soundcloud.com/m/p/stream/progressive?client_id={CID}"), r#"{"url":"https://cf.example/p.128.mp3?x=1"}"#)
        .page(&format!("https://api-v2.soundcloud.com/m/h/stream/hls?client_id={CID}"), r#"{"url":"https://cf.example/h.m3u8"}"#)
        .page(&format!("https://api-v2.soundcloud.com/m/o/stream/progressive?client_id={CID}"), r#"{"url":"https://cf.example/o.m3u8"}"#);
    let i = video(&f, "https://soundcloud.com/a/b").unwrap();
    let by = |id: &str| {
        i.formats
            .iter()
            .find(|f| f.format_id == id)
            .unwrap_or_else(|| {
                panic!(
                    "{id}: {:?}",
                    i.formats.iter().map(|f| &f.format_id).collect::<Vec<_>>()
                )
            })
    };
    let prog = by("http_mp3_0_1_preview");
    assert_eq!(
        (prog.protocol.as_deref(), prog.ext.as_str(), prog.abr),
        (Some("http"), "mp3", Some(128.0))
    );
    let hq = by("hls_aac_256k");
    assert_eq!(
        (hq.abr, hq.format_note.as_deref()),
        (Some(256.0), Some("Premium"))
    );
    assert_eq!(by("hls_opus_0_0").ext, "opus");
}

#[test]
fn test_soundcloud_rejects_foreign_url() {
    let f = MockFetcher::new();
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
fn test_soundcloud_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://soundcloud.com/forss/flickermood").unwrap();
    assert_eq!(i.id, "293");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.abr, &f.protocol))
            .collect::<Vec<_>>()
    );
    assert!(!i.formats.is_empty());
    let Extracted::Playlist(p) = run(&f, "https://soundcloud.com/forss/tracks").unwrap() else {
        panic!()
    };
    eprintln!("{} entries: {}", p.entries.len(), p.title);
    assert!(!p.entries.is_empty());
}

#[test]
fn test_soundcloud_user_pages_are_paged_playlists() {
    let resolve = format!(
        "https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/forss&client_id={CID}"
    );
    let first = format!("https://api-v2.soundcloud.com/users/183/tracks?limit=200&linked_partitioning=1&offset=0&client_id={CID}");
    let second = format!(
        "https://api-v2.soundcloud.com/users/183/tracks?offset=2&limit=200&client_id={CID}"
    );
    let f = site()
        .page(&resolve, r#"{"id":183,"username":"Forss"}"#)
        .page(&first, &fixture("sites/soundcloud/user_tracks.json"))
        .page(&second, r#"{"collection":[{"track":{"id":9,"title":"Nested","permalink_url":"https://soundcloud.com/forss/nested"}},{"playlist":{"id":10,"permalink_url":"https://soundcloud.com/forss/sets/p"}},{"nothing":1}]}"#);
    let Extracted::Playlist(p) = run(&f, "https://soundcloud.com/forss/tracks").unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "Forss (Tracks)");
    assert_eq!(
        p.entries.len(),
        4,
        "3 + nested track + nested playlist; the empty item is skipped"
    );
    assert!(p.entries[0]
        .url
        .starts_with("https://soundcloud.com/forss/"));
    assert_eq!(p.entries[2].title, "Nested");
    let ctx = Context {
        fetcher: &f,
        max_entries: 2,
    };
    let Extracted::Playlist(p) = extract(&ctx, "https://soundcloud.com/forss/tracks").unwrap()
    else {
        panic!()
    };
    assert_eq!(p.entries.len(), 2);
}

#[test]
fn test_soundcloud_user_page_failures_and_endpoints() {
    let resolve = format!(
        "https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/u&client_id={CID}"
    );
    let f = site().page(&resolve, r#"{"username":"x"}"#);
    assert!(run(&f, "https://soundcloud.com/u")
        .unwrap_err()
        .to_string()
        .contains("resolve the user"));
    let f = site().page(&resolve, r#"{"id":"5","username":"U"}"#).page(
        &format!("https://api-v2.soundcloud.com/stream/users/5?limit=200&linked_partitioning=1&offset=0&client_id={CID}"),
        r#"{"collection":[]}"#,
    );
    let Extracted::Playlist(p) = run(&f, "https://soundcloud.com/u").unwrap() else {
        panic!()
    };
    assert_eq!((p.title.as_str(), p.entries.len()), ("U (All)", 0));
    let f = site().page(&resolve, r#"{"id":5}"#);
    assert!(run(&f, "https://soundcloud.com/u/likes").is_err());
}

/// A fetcher that, like the real network, lets answers be kept on disk between runs.
#[cfg(feature = "js")]
struct Persisting<'a>(&'a MockFetcher);

#[cfg(feature = "js")]
impl telluride::http::Fetcher for Persisting<'_> {
    fn fetch(
        &self,
        req: &telluride::http::Request,
    ) -> telluride::error::Result<telluride::http::Response> {
        self.0.fetch(req)
    }

    fn open(
        &self,
        req: &telluride::http::Request,
    ) -> telluride::error::Result<telluride::http::Stream> {
        self.0.open(req)
    }

    fn persist_cache(&self) -> bool {
        true
    }
}

#[cfg(feature = "js")]
fn scrapes(f: &MockFetcher) -> usize {
    f.requested()
        .iter()
        .filter(|u| u.as_str() == "https://soundcloud.com/")
        .count()
}

#[cfg(feature = "js")]
#[test]
fn test_soundcloud_keeps_the_client_id_between_runs_and_replaces_a_refused_one() {
    let dir = std::env::temp_dir().join(format!("telluride-sc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    telluride::js::set_cache_dir(&dir);
    let run = |f: &MockFetcher| {
        let ctx = Context {
            fetcher: &Persisting(f),
            max_entries: 50,
        };
        extract(&ctx, "https://soundcloud.com/forss/flickermood")
    };
    // first run: no kept id, the home page and its script are read
    let first = track_site();
    assert!(run(&first).is_ok());
    assert_eq!(scrapes(&first), 1);
    // second run: the id comes from disk, no scrape at all
    let second = track_site();
    assert!(run(&second).is_ok());
    assert_eq!(scrapes(&second), 0, "{:?}", second.requested());
    // a kept id the API refuses is replaced once, from a fresh scrape
    let refused = site().route(
        &format!("https://api-v2.soundcloud.com/resolve?url=https://soundcloud.com/forss/flickermood&client_id={CID}"),
        401,
        "application/json",
        b"{}".to_vec(),
    );
    assert!(run(&refused).is_err());
    assert_eq!(scrapes(&refused), 1);
    let _ = std::fs::remove_dir_all(&dir);
    telluride::js::set_cache_dir("");
}
