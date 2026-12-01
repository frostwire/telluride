//! Imgur extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::imgur::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const API: &str =
    "https://api.imgur.com/post/v1/media/A61SaA1?client_id=546c25a59c58ad7&include=media,account";
const API2: &str =
    "https://api.imgur.com/post/v1/media/zV03bd5?client_id=546c25a59c58ad7&include=media,account";
const GIFV: &str = "https://i.imgur.com/A61SaA1.gifv";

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
fn test_imgur_suitable_matrix() {
    for ok in [
        "https://imgur.com/A61SaA1",
        "https://imgur.com/mrw-gifv-is-up-running-without-any-bugs-A61SaA1",
        "https://i.imgur.com/A61SaA1.gifv",
        "https://i.imgur.com/crGpqCV.mp4",
        "http://imgur.com/zV03bd5",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://imgur.com/a/abcdef",
        "https://imgur.com/gallery/a5Lu4Ye",
        "https://imgur.com/t/funny/abc",
        "https://imgur.com/topic/Funny",
        "https://imgur.com/r/aww/abc",
        "https://imgur.com/",
        "https://www.imgur.com/A61SaA1",
        "https://notimgur.com/A61SaA1",
        "https://example.com/imgur.com/A61SaA1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_imgur_gifv_page_gives_gif_mp4_and_dedups_twitter_stream() {
    let f = MockFetcher::new()
        .page(API, &fixture("sites/imgur/A61SaA1.api.json"))
        .page(GIFV, &fixture("sites/imgur/A61SaA1.gifv.html"));
    let i = video(&f, "https://imgur.com/A61SaA1").unwrap();
    // FrostWire shows "Cloud:" + `extractor`: it must be yt-dlp's IE_NAME exactly.
    assert_eq!(i.extractor, "Imgur");
    assert_eq!(i.id, "A61SaA1");
    assert_eq!(i.title, "MRW gifv is up and running without any bugs");
    assert_eq!(i.upload_date.as_deref(), Some("20141120"));
    assert_eq!(i.view_count, Some(731_426));
    assert_eq!(i.description, None);
    assert_eq!(
        i.http_headers.get("Accept").map(String::as_str),
        Some("*/*")
    );
    let ids: Vec<(&str, &str)> = i
        .formats
        .iter()
        .map(|f| (f.format_id.as_str(), f.ext.as_str()))
        .collect();
    assert_eq!(ids, [("gif", "gif"), ("mp4", "mp4")]);
    let gif = &i.formats[0];
    assert_eq!(
        (gif.vcodec.as_str(), gif.acodec.as_str(), gif.filesize),
        ("gif", "none", Some(47_551_124))
    );
    assert_eq!(gif.url, "https://i.imgur.com/A61SaA1.gif");
    let mp4 = &i.formats[1];
    assert_eq!(
        (mp4.url.as_str(), mp4.width, mp4.height),
        ("https://i.imgur.com/A61SaA1.mp4", Some(916), Some(390))
    );
    assert_eq!(i.ext, "mp4");
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://i.imgur.com/A61SaA1h.jpg")
    );
}

#[test]
fn test_imgur_video_post_works_without_the_player_page() {
    let f = MockFetcher::new().page(API2, &fixture("sites/imgur/zV03bd5.api.json"));
    let i = video(&f, "https://imgur.com/zV03bd5").unwrap();
    assert_eq!(i.title, "Ive - Liz");
    assert_eq!(i.duration, Some(56));
    assert_eq!(i.formats.len(), 1);
    let m = &i.formats[0];
    assert_eq!(
        (m.ext.as_str(), m.height, m.width, m.filesize),
        ("mp4", Some(854), Some(480), Some(12_881_440))
    );
    assert_eq!(m.acodec, "none");
    assert_eq!(m.url, "https://i.imgur.com/zV03bd5.mp4");
}

#[test]
fn test_imgur_twitter_meta_is_a_format_when_the_page_has_no_player() {
    let page = r#"<meta property="og:title" content="T"><meta name="twitter:player:stream" content="https://i.imgur.com/x.mp4"><meta name="twitter:player:stream:content_type" content="video/mp4"><meta name="twitter:width" content="10"><meta name="twitter:height" content="20"><meta property="og:description" content="Desc">"#;
    let api = r#"{"media":[{"type":"video","url":"","metadata":{}}]}"#;
    let f = MockFetcher::new()
        .page(
            "https://api.imgur.com/post/v1/media/x?client_id=546c25a59c58ad7&include=media,account",
            api,
        )
        .page("https://i.imgur.com/x.gifv", page);
    let i = video(&f, "https://imgur.com/x").unwrap();
    assert_eq!(i.title, "T");
    assert_eq!(i.description.as_deref(), Some("Desc"));
    assert_eq!(
        (i.formats[0].format_id.as_str(), i.formats[0].height),
        ("twitter", Some(20))
    );
}

#[test]
fn test_imgur_plain_image_is_rejected() {
    let api = r#"{"media":[{"type":"image","url":"https://i.imgur.com/p.jpg","metadata":{"is_animated":false}}]}"#;
    let f = MockFetcher::new().page(
        "https://api.imgur.com/post/v1/media/p?client_id=546c25a59c58ad7&include=media,account",
        api,
    );
    let e = video(&f, "https://imgur.com/p").unwrap_err();
    assert_eq!(e.to_string(), "[Imgur] p is not a video or animated image");
}

#[test]
fn test_imgur_missing_post_and_no_sources_are_errors() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://imgur.com/zzzz"),
        Err(Error::Http { status: 404, .. })
    ));
    let api = r#"{"media":[{"type":"video","metadata":{}}]}"#;
    let f = MockFetcher::new().page(
        "https://api.imgur.com/post/v1/media/v?client_id=546c25a59c58ad7&include=media,account",
        api,
    );
    assert!(video(&f, "https://imgur.com/v")
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new().page(
        "https://api.imgur.com/post/v1/media/v?client_id=546c25a59c58ad7&include=media,account",
        "[]",
    );
    assert!(video(&f, "https://imgur.com/v").is_err());
}

#[test]
fn test_imgur_api_mime_type_gives_ext_and_malformed_page_is_ignored() {
    let api = r#"{"media":[{"type":"video","url":"https://i.imgur.com/m","mime_type":"video/webm","metadata":{"has_sound":true}}]}"#;
    let page = r#"<div class="video-elements"><source src="//i.imgur.com/a.mp4" type="video/mp4"><source src="x" type="video/mp4"></div>var videoItem = { gifUrl: 'nope' }"#;
    let f = MockFetcher::new()
        .page(
            "https://api.imgur.com/post/v1/media/m?client_id=546c25a59c58ad7&include=media,account",
            api,
        )
        .page("https://i.imgur.com/m.gifv", page);
    let i = video(&f, "https://imgur.com/m").unwrap();
    assert_eq!(i.formats.len(), 1, "the player page replaces the API entry");
    assert_eq!(i.formats[0].url, "https://i.imgur.com/a.mp4");
    let f = MockFetcher::new().page(
        "https://api.imgur.com/post/v1/media/m?client_id=546c25a59c58ad7&include=media,account",
        api,
    );
    let i = video(&f, "https://imgur.com/m").unwrap();
    assert_eq!(
        (i.formats[0].ext.as_str(), i.formats[0].acodec.as_str()),
        ("webm", "unknown")
    );
}

#[test]
fn test_imgur_rejects_foreign_url() {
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
fn test_imgur_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://imgur.com/zV03bd5").unwrap();
    assert_eq!(i.title, "Ive - Liz");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, &f.ext, f.height))
            .collect::<Vec<_>>()
    );
    let i = video(&f, "https://imgur.com/A61SaA1").unwrap();
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, &f.ext, f.height))
            .collect::<Vec<_>>()
    );
}
