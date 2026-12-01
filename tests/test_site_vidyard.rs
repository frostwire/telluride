//! Vidyard extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::vidyard::{video_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const ID: &str = "PaQzDAT1h8JqB8ivEu2j6Y";
const PLAYER: &str = "https://play.vidyard.com/player/PaQzDAT1h8JqB8ivEu2j6Y.json";
const VIDEO: &str = "https://play.vidyard.com/video/PaQzDAT1h8JqB8ivEu2j6Y";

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
fn test_vidyard_suitable_matrix() {
    for ok in [
        "https://share.vidyard.com/watch/PaQzDAT1h8JqB8ivEu2j6Y?",
        "https://vyexample03.hubs.vidyard.com/watch/oTDMPlUv--51Th455G5u7Q",
        "https://embed.vidyard.com/share/PaQzDAT1h8JqB8ivEu2j6Y",
        "https://play.vidyard.com/PaQzDAT1h8JqB8ivEu2j6Y",
        "https://play.vidyard.com/player/PaQzDAT1h8JqB8ivEu2j6Y.json",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.vidyard.com/",
        "https://share.vidyard.com/",
        "https://notvidyard.com/watch/abc",
        "https://example.com/play.vidyard.com/abc",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        video_id(&Url::parse("https://play.vidyard.com/player/abc-DEF_1.json").unwrap()).as_deref(),
        Some("abc-DEF_1")
    );
}

fn site() -> MockFetcher {
    MockFetcher::new()
        .page(PLAYER, &fixture("sites/vidyard/player.json"))
        .page(VIDEO, &fixture("sites/vidyard/video.json"))
}

#[test]
fn test_vidyard_video_from_fixtures() {
    let i = video(
        &site(),
        "https://share.vidyard.com/watch/PaQzDAT1h8JqB8ivEu2j6Y",
    )
    .unwrap();
    assert_eq!(i.id, ID);
    assert_eq!(i.title, "Inline Embed");
    assert_eq!(i.duration, Some(41));
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .ends_with("PaQzDAT1h8JqB8ivEu2j6Y.jpg"));
    let mp4: Vec<(&str, Option<u32>)> = i
        .formats
        .iter()
        .filter(|f| f.protocol.as_deref() == Some("https"))
        .map(|f| (f.format_id.as_str(), f.height))
        .collect();
    assert_eq!(
        mp4,
        [
            ("http-mp4-360p", Some(360)),
            ("http-mp4-480p", Some(480)),
            ("http-mp4-720p", Some(720)),
            ("http-mp4-1080p", Some(1080))
        ]
    );
    assert!(i
        .formats
        .iter()
        .any(|f| f.protocol.as_deref() == Some("m3u8_native")));
    assert!(i
        .formats
        .iter()
        .all(|f| f.http_headers.get("Referer").map(String::as_str)
            == Some("https://play.vidyard.com/")));
}

#[test]
fn test_vidyard_hls_without_auto_lists_every_variant_and_dedups_urls() {
    let body = r#"{"payload":{"chapters":[{"facadeUuid":"abc","name":"N","milliseconds":2500,"sources":{"hls":[{"profile":"720p","url":"https://h.example/720.m3u8"},{"profile":"360p","url":"https://h.example/360.m3u8"}],"webm":[{"url":"https://h.example/a.webm","mimeType":"video/webm"},{"url":"https://h.example/a.webm"}]}}]}}"#;
    let f = MockFetcher::new().page("https://play.vidyard.com/player/abc.json", body);
    let i = video(&f, "https://play.vidyard.com/abc").unwrap();
    assert_eq!(i.title, "N");
    assert_eq!(i.duration, Some(2));
    assert_eq!(
        i.formats.iter().filter(|f| f.url.contains("m3u8")).count(),
        2
    );
    assert_eq!(
        i.formats
            .iter()
            .filter(|f| f.url.ends_with("a.webm"))
            .count(),
        1
    );
}

#[test]
fn test_vidyard_hls_master_with_referer_is_expanded() {
    let body = r#"{"payload":{"chapters":[{"facadeUuid":"abc","name":"N","sources":{"hls":[{"profile":"auto","url":"https://h.example/auto.m3u8"}]}}]}}"#;
    let f = MockFetcher::new()
        .page("https://play.vidyard.com/player/abc.json", body)
        .page(
            "https://h.example/auto.m3u8",
            &fixture("formats/mux_bbb_master.m3u8"),
        );
    let i = video(&f, "https://play.vidyard.com/abc").unwrap();
    assert!(
        i.formats
            .iter()
            .filter(|f| f.format_id.starts_with("hls"))
            .count()
            > 1
    );
}

#[test]
fn test_vidyard_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, &format!("https://play.vidyard.com/{ID}")),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(PLAYER, "<html>");
    assert!(matches!(
        video(&f, &format!("https://play.vidyard.com/{ID}")),
        Err(Error::Parse(_))
    ));
    let f = MockFetcher::new().page(PLAYER, r#"{"payload":{"chapters":[]}}"#);
    assert!(video(&f, &format!("https://play.vidyard.com/{ID}"))
        .unwrap_err()
        .to_string()
        .contains("player data"));
    let f = MockFetcher::new().page(
        PLAYER,
        r#"{"payload":{"chapters":[{"facadeUuid":"x","name":"N","sources":{}}]}}"#,
    );
    assert!(video(&f, &format!("https://play.vidyard.com/{ID}"))
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
}

#[test]
fn test_vidyard_rejects_foreign_url() {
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
fn test_vidyard_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, &format!("https://share.vidyard.com/watch/{ID}")).unwrap();
    assert_eq!(i.title, "Inline Embed");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.height == Some(1080)));
}
