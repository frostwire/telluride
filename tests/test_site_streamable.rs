//! Streamable extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::streamable::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const API: &str = "https://ajax.streamable.com/videos/dnd1";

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
fn test_streamable_suitable_matrix() {
    for ok in [
        "https://streamable.com/dnd1",
        "http://streamable.com/e/dnd1",
        "https://streamable.com/s/okkqk/drxjds",
        "https://www.streamable.com/dnd1",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://streamable.com/",
        "https://notstreamable.com/dnd1",
        "https://streamable.com.evil.example/dnd1",
        "ftp://streamable.com/dnd1",
        "https://vimeo.com/123",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_streamable_extracts_formats_from_ajax_fixture() {
    let f = MockFetcher::new().page(API, &fixture("sites/streamable/dnd1.json"));
    let i = video(&f, "https://streamable.com/e/dnd1").unwrap();
    // FrostWire shows "Cloud:" + `extractor`: it must be yt-dlp's IE_NAME exactly.
    assert_eq!(i.extractor, "Streamable");
    assert_eq!(i.id, "dnd1");
    assert_eq!(
        i.title,
        "Mikel Oiarzabal scores to make it 0-3 for La Real against Espanyol"
    );
    assert_eq!(i.extractor_key, "Streamable");
    assert_eq!(i.webpage_url, "https://streamable.com/dnd1");
    assert_eq!(i.upload_date.as_deref(), Some("20160208"));
    assert_eq!(i.duration, Some(61));
    assert_eq!(i.view_count, Some(2091));
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://cdn-cf-west.streamable.com/image/dnd1.jpg"));
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["mp4-mobile", "mp4"]);
    let best = i.formats.last().unwrap();
    assert_eq!(
        (best.height, best.width, best.filesize),
        (Some(720), Some(1280), Some(19_286_494))
    );
    assert_eq!(best.vcodec, "h264");
    assert_eq!(best.ext, "mp4");
    assert_eq!(best.protocol.as_deref(), Some("https"));
    assert!(best
        .url
        .starts_with("https://cdn-cf-west.streamable.com/video/mp4/dnd1.mp4"));
    assert_eq!(best.vbr, Some(2374.146));
    assert_eq!(best.fps, Some(30.0));
    assert_eq!(i.ext, "mp4");
}

#[test]
fn test_streamable_processing_video_is_unavailable() {
    let f = MockFetcher::new().page(API, r#"{"status": 1, "title": "x", "files": {}}"#);
    let e = video(&f, "https://streamable.com/dnd1").unwrap_err();
    assert!(e.to_string().contains("currently unavailable"), "{e}");
}

#[test]
fn test_streamable_missing_video_is_http_404() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://streamable.com/dnd1"),
        Err(Error::Http { status: 404, .. })
    ));
}

#[test]
fn test_streamable_malformed_json_and_empty_formats_are_errors() {
    let f = MockFetcher::new().page(API, "<html>oops</html>");
    assert!(matches!(
        video(&f, "https://streamable.com/dnd1"),
        Err(Error::Parse(_))
    ));
    let f = MockFetcher::new().page(
        API,
        r#"{"status": 2, "title": "t", "files": {"mp4": {"url": ""}}}"#,
    );
    let e = video(&f, "https://streamable.com/dnd1").unwrap_err();
    assert!(e.to_string().contains("No video formats found"));
    let f = MockFetcher::new().page(API, r#"{"status": 2, "title": "", "files": {}}"#);
    assert!(video(&f, "https://streamable.com/dnd1").is_err());
    let f = MockFetcher::new().page(API, r#"{"status": 2, "title": "t"}"#);
    assert!(video(&f, "https://streamable.com/dnd1").is_err());
}

#[test]
fn test_streamable_reddit_title_wins_and_audio_codec_is_kept() {
    let f = MockFetcher::new().page(
        API,
        r#"{"status":2,"title":"plain","reddit_title":"from reddit","files":{"mp4":{"url":"//c.example/v.mp4","input_metadata":{"audio_codec_name":"aac"}}}}"#,
    );
    let i = video(&f, "https://streamable.com/dnd1").unwrap();
    assert_eq!(i.title, "from reddit");
    assert_eq!(i.formats[0].acodec, "aac");
    assert_eq!(i.formats[0].url, "https://c.example/v.mp4");
}

#[test]
fn test_streamable_unsupported_url_is_rejected_by_extract() {
    let f = MockFetcher::new();
    let ctx = Context {
        fetcher: &f,
        max_entries: 1,
    };
    let u = Url::parse("https://example.com/x").unwrap();
    assert!(EXTRACTOR.extract(&ctx, &u).is_err());
}

#[test]
#[ignore = "live network"]
fn test_streamable_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://streamable.com/dnd1").unwrap();
    assert_eq!(i.id, "dnd1");
    assert!(i.formats.iter().any(|x| x.height == Some(720)));
    eprintln!(
        "{:#?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height, f.filesize))
            .collect::<Vec<_>>()
    );
}
