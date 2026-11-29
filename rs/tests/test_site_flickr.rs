//! Flickr extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::flickr::{photo_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str =
    "http://www.flickr.com/photos/forestwander-nature-pictures/5645318632/in/photostream/";
const KEY: &str = "0123456789abcdef0123456789abcdef";
const BEACON: &str = "https://www.flickr.com/hermes_error_beacon.gne";

fn api(method: &str, secret: Option<&str>) -> String {
    let mut u = format!(
        "https://api.flickr.com/services/rest?photo_id=5645318632&method=flickr.{method}&api_key={KEY}&format=json&nojsoncallback=1"
    );
    if let Some(s) = secret {
        u.push_str(&format!("&secret={s}"));
    }
    u
}

fn video(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Info, Error> {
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

fn site() -> MockFetcher {
    MockFetcher::new()
        .page(BEACON, &format!(r#"{{"site_key":"{KEY}"}}"#))
        .page(
            &api("photos.getInfo", None),
            &fixture("sites/flickr/info.json"),
        )
        .page(
            &api("video.getStreamInfo", Some("09ff5eef3b")),
            &fixture("sites/flickr/streams.json"),
        )
}

#[test]
fn test_flickr_suitable_matrix() {
    for ok in [
        PAGE,
        "https://www.flickr.com/photos/forestwander/5645318632",
        "https://secure.flickr.com/photos/12345@N03/5645318632/",
        "https://flickr.com/photos/a_b-c/1",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.flickr.com/",
        "https://www.flickr.com/photos/forestwander/",
        "https://www.flickr.com/photos/forestwander/albums/72157",
        "https://www.flickr.com/people/x/123",
        "https://notflickr.com/photos/a/1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        photo_id(&Url::parse(PAGE).unwrap()).as_deref(),
        Some("5645318632")
    );
}

#[test]
fn test_flickr_video_from_fixtures() {
    let f = site().page(
        "https://live.staticflickr.com/stream/5645318632/09ff5eef3b/master.m3u8?s=SIG",
        "nope",
    );
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "5645318632");
    assert_eq!(i.title, "Dark Hollow Waterfalls");
    assert_eq!(i.uploader.as_deref(), Some("Forest Wander"));
    assert_eq!(i.duration, Some(19));
    assert_eq!(i.upload_date.as_deref(), Some("20110423"));
    assert_eq!(i.view_count, Some(24988));
    assert_eq!(i.webpage_url, PAGE);
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(
        ids,
        ["hls", "iphone_wifi", "700", "appletv"],
        "worst to best by yt-dlp's preference list"
    );
    assert_eq!(i.formats[0].protocol.as_deref(), Some("m3u8_native"));
    assert_eq!(
        i.formats[3].url,
        "https://live.staticflickr.com/video/5645318632/09ff5eef3b/appletv.mp4?s=SIG"
    );
    assert_eq!(i.formats[3].ext, "mp4");
}

#[test]
fn test_flickr_hls_master_is_expanded() {
    let f = site().page(
        "https://live.staticflickr.com/stream/5645318632/09ff5eef3b/master.m3u8?s=SIG",
        &fixture("formats/mux_bbb_master.m3u8"),
    );
    let i = video(&f, PAGE).unwrap();
    assert!(
        i.formats
            .iter()
            .filter(|f| f.format_id.starts_with("hls"))
            .count()
            > 1
    );
}

#[test]
fn test_flickr_photos_are_rejected_and_api_errors_surface() {
    let f = MockFetcher::new()
        .page(BEACON, &format!(r#"{{"site_key":"{KEY}"}}"#))
        .page(
            &api("photos.getInfo", None),
            r#"{"stat":"ok","photo":{"media":"photo","secret":"s"}}"#,
        );
    assert_eq!(
        video(&f, PAGE).unwrap_err().to_string(),
        "[Flickr] not a video"
    );
    let f = MockFetcher::new()
        .page(BEACON, &format!(r#"{{"site_key":"{KEY}"}}"#))
        .page(
            &api("photos.getInfo", None),
            r#"{"stat":"fail","message":"Photo not found"}"#,
        );
    assert_eq!(
        video(&f, PAGE).unwrap_err().to_string(),
        "[Flickr] Photo not found"
    );
    let f = MockFetcher::new()
        .page(BEACON, &format!(r#"{{"site_key":"{KEY}"}}"#))
        .page(&api("photos.getInfo", None), r#"{"stat":"fail"}"#);
    assert!(video(&f, PAGE).is_err());
}

#[test]
fn test_flickr_malformed_answers_are_errors() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(BEACON, "{}");
    assert!(video(&f, PAGE).unwrap_err().to_string().contains("API key"));
    let f = MockFetcher::new()
        .page(BEACON, &format!(r#"{{"site_key":"{KEY}"}}"#))
        .page(&api("photos.getInfo", None), r#"{"stat":"ok"}"#);
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("photo info"));
    let f = MockFetcher::new()
        .page(BEACON, &format!(r#"{{"site_key":"{KEY}"}}"#))
        .page(
            &api("photos.getInfo", None),
            r#"{"stat":"ok","photo":{"media":"video"}}"#,
        );
    assert!(video(&f, PAGE).unwrap_err().to_string().contains("secret"));
    let f = MockFetcher::new()
        .page(BEACON, &format!(r#"{{"site_key":"{KEY}"}}"#))
        .page(&api("photos.getInfo", None), r#"{"stat":"ok","photo":{"media":"video","secret":"s"}}"#)
        .page(&api("video.getStreamInfo", Some("s")), r#"{"stat":"ok","streams":{"stream":[{"type":null,"_content":"nope"},{"type":288,"_content":"https://v.example/a.mp4"}]}}"#);
    let i = video(&f, PAGE).unwrap();
    assert_eq!((i.title.as_str(), i.formats.len()), ("5645318632", 1));
}

#[test]
fn test_flickr_rejects_foreign_url() {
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
fn test_flickr_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "Dark Hollow Waterfalls");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.format_id == "700"));
}
