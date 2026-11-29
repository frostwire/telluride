//! Medal.tv extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::medal::{clip_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::http::Fetcher;
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://medal.tv/games/valorant/clips/jTBFnLKdLy15K";
const API: &str = "https://medal.tv/api/content/jTBFnLKdLy15K";

fn video(f: &dyn Fetcher, url: &str) -> Result<Info, Error> {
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
fn test_medal_suitable_matrix() {
    for ok in [
        PAGE,
        "https://www.medal.tv/games/cod-cold-war/clips/2um24TWdty0NA?invite=x",
        "http://medal.tv/games/valorant/clips/2WRj40tpY_EU9/",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://medal.tv/",
        "https://medal.tv/games/valorant",
        "https://medal.tv/users/123",
        "https://medal.tv/clips/abc",
        "https://notmedal.tv/games/valorant/clips/x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        clip_id(&Url::parse(PAGE).unwrap()).as_deref(),
        Some("jTBFnLKdLy15K")
    );
}

#[test]
fn test_medal_clip_from_fixture() {
    let f = MockFetcher::new().page(API, &fixture("sites/medal/jTBFnLKdLy15K.json"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "jTBFnLKdLy15K");
    assert_eq!(i.title, "Mornu's clutch");
    assert_eq!(i.uploader.as_deref(), Some("aciel"));
    assert_eq!(i.duration, Some(13));
    assert_eq!(i.view_count, Some(75_763));
    assert_eq!(i.upload_date.as_deref(), Some("20220504"));
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["hls", "http-source"]);
    assert_eq!(i.formats[0].protocol.as_deref(), Some("m3u8_native"));
    assert_eq!(i.formats[1].ext, "mp4");
    assert!(i.formats[1]
        .url
        .starts_with("https://cdn.medal.tv/mediap/WstUs58Q6H8J.mp4"));
}

#[test]
fn test_medal_guest_protected_urls_fall_back_to_the_social_video() {
    let body = r#"{"contentTitle":"T","contentUrl":"https://cdn.medal.tv/video/privacy-protected-guest/x.mp4"}"#;
    let f = MockFetcher::new().page(API, body);
    // No socialVideoUrl route: the fallback has nothing to offer.
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    assert!(f
        .requested()
        .contains(&"https://medal.tv/api/content/jTBFnLKdLy15K/socialVideoUrl".to_string()));
    let f = MockFetcher::new()
        .page(API, body)
        .page("https://cdn.medal.tv/social/x.mp4", "")
        .redirect(
            "https://medal.tv/api/content/jTBFnLKdLy15K/socialVideoUrl",
            "https://cdn.medal.tv/social/x.mp4",
        );
    let i = video(&f, PAGE).unwrap();
    assert_eq!(
        (i.formats[0].format_id.as_str(), i.formats[0].url.as_str()),
        ("social-video", "https://cdn.medal.tv/social/x.mp4")
    );
    assert_eq!(i.title, "T");
}

#[test]
fn test_medal_api_errors() {
    let f = MockFetcher::new().route(
        API,
        400,
        "application/json",
        br#"{"errorMessage":"Some input data was in an unexpected format","additionalInfo":["Invalid Id given"]}"#.to_vec(),
    );
    let e = video(&f, PAGE).unwrap_err();
    assert_eq!(
        e.to_string(),
        "[MedalTV] Some input data was in an unexpected format (Invalid Id given)"
    );
    let f = MockFetcher::new().route(API, 500, "application/json", b"{}".to_vec());
    assert!(matches!(
        video(&f, PAGE),
        Err(Error::Http { status: 500, .. })
    ));
    let f = MockFetcher::new().route(API, 502, "text/html", b"<html>".to_vec());
    assert!(matches!(
        video(&f, PAGE),
        Err(Error::Http { status: 502, .. })
    ));
    let f = MockFetcher::new().page(API, "not json");
    assert!(matches!(video(&f, PAGE), Err(Error::Parse(_))));
    let f = MockFetcher::offline();
    assert!(matches!(video(&f, PAGE), Err(Error::Network(_))));
}

#[test]
fn test_medal_rejects_foreign_url() {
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
fn test_medal_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "Mornu's clutch");
    eprintln!(
        "{:?}",
        i.formats.iter().map(|f| &f.format_id).collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.format_id == "http-source"));
}

#[test]
fn test_medal_hls_master_is_expanded() {
    let body = r#"{"contentTitle":"T","contentUrlHls":"https://m.example/master.m3u8","contentUrl":"https://cdn.medal.tv/a.mp4"}"#;
    let f = MockFetcher::new().page(API, body).page(
        "https://m.example/master.m3u8",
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
    assert!(i.formats.iter().any(|f| f.format_id == "http-source"));
}
