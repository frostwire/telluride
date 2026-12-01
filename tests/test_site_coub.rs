//! Coub extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::coub::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const API: &str = "https://coub.com/api/v2/coubs/5u5n1.json";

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

#[test]
fn test_coub_suitable_matrix() {
    for ok in [
        "http://coub.com/view/5u5n1",
        "https://coub.com/embed/5u5n1",
        "https://coub.com/coubs/5u5n1",
        "https://c-cdn.coub.com/fb-player.swf?bot_type=vk&coubID=5u5n1",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://coub.com/",
        "https://coub.com/user/profile",
        "https://coub.com/view/",
        "https://notcoub.com/view/5u5n1",
        "https://vimeo.com/5u5n1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_coub_extracts_video_and_audio_formats() {
    let f = MockFetcher::new().page(API, &fixture("sites/coub/5u5n1.json"));
    let i = video(&f, "https://coub.com/view/5u5n1").unwrap();
    // FrostWire shows "Cloud:" + `extractor`: it must be yt-dlp's IE_NAME exactly.
    assert_eq!(i.extractor, "Coub");
    assert_eq!(i.id, "5u5n1");
    assert_eq!(i.title, "The Matrix Moonwalk");
    assert_eq!(i.uploader.as_deref(), Some("Artem Loskutnikov"));
    assert_eq!(i.upload_date.as_deref(), Some("20150408"));
    assert_eq!(i.duration, Some(4));
    assert_eq!(i.view_count, Some(2_947_757));
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .ends_with("1428527937_00015.jpg"));
    let mut ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            "html5-audio-high",
            "html5-audio-med",
            "html5-video-high",
            "html5-video-med"
        ]
    );
    let vid = i
        .formats
        .iter()
        .find(|f| f.format_id == "html5-video-high")
        .unwrap();
    assert_eq!(
        (vid.ext.as_str(), vid.acodec.as_str(), vid.filesize),
        ("mp4", "none", Some(1_838_688))
    );
    let aud = i
        .formats
        .iter()
        .find(|f| f.format_id == "html5-audio-med")
        .unwrap();
    assert_eq!((aud.ext.as_str(), aud.vcodec.as_str()), ("mp3", "none"));
}

#[test]
fn test_coub_iphone_and_mobile_audio_formats() {
    let body = r#"{"title":"t","file_versions":{"iphone":{"url":"https://c.example/i.mp4"},"mobile":{"audio_url":"https://c.example/m.mp3"}},"created_at":"2020-01-02T03:04:05Z","views_increase_count":9}"#;
    let f = MockFetcher::new().page(API, body);
    let i = video(&f, "https://coub.com/view/5u5n1").unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert!(ids.contains(&"iphone") && ids.contains(&"mobile-audio"));
    assert_eq!(i.upload_date.as_deref(), Some("20200102"));
    assert_eq!(i.view_count, Some(9));
}

#[test]
fn test_coub_not_found_carries_the_site_message() {
    let f = MockFetcher::new().route(
        API,
        404,
        "application/json",
        br#"{"error":"Coub not found"}"#.to_vec(),
    );
    let e = video(&f, "https://coub.com/view/5u5n1").unwrap_err();
    assert_eq!(e.to_string(), "[Coub] coub said: Coub not found");
}

#[test]
fn test_coub_non_json_error_is_http_error() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://coub.com/view/5u5n1"),
        Err(Error::Http { status: 404, .. })
    ));
}

#[test]
fn test_coub_missing_title_and_empty_formats_are_errors() {
    let f = MockFetcher::new().page(API, r#"{"file_versions":{}}"#);
    assert!(video(&f, "https://coub.com/view/5u5n1").is_err());
    let f = MockFetcher::new().page(
        API,
        r#"{"title":"t","file_versions":{"html5":{"video":{"high":{"url":""},"low":5}}}}"#,
    );
    assert!(video(&f, "https://coub.com/view/5u5n1")
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new().page(API, r#"{"title":"t"}"#);
    assert!(video(&f, "https://coub.com/view/5u5n1").is_err());
}

#[test]
fn test_coub_extract_rejects_foreign_url() {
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
fn test_coub_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://coub.com/view/5u5n1").unwrap();
    assert_eq!(i.title, "The Matrix Moonwalk");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.filesize))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.len() >= 4);
}
