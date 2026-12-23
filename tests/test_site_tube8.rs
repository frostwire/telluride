//! Tube8 extractor: matching, extraction through the engine's `/media/...` endpoints, failures.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::tube8::{video_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::Extracted;
use telluride::url::Url;

const PAGE: &str = "https://www.tube8.com/porn-video/79004711/";
const HLS_LIST: &str = "https://www.tube8.com/media/hls/?s=aaa";
const MP4_LIST: &str = "https://www.tube8.com/media/mp4/?s=bbb";
const MASTER: &str = "https://cdn.example.com/hls/480/master.m3u8?t=1";
const MP4_480: &str = "https://cdn.example.com/videos/480P_2000K_1.mp4?x=1";
const MP4_240: &str = "https://cdn.example.com/videos/240P_1000K_1.mp4?x=1";

fn page(definitions: &str) -> String {
    format!(
        r#"<html><head><meta property="og:title" content="A title - Tube8" />
<meta property="og:image" content="https://cdn.example.com/t.jpg" /></head>
<body><script>var f = {{"mediaDefinitions":{definitions},"x":1}};</script></body></html>"#
    )
}

fn mock(definitions: &str) -> MockFetcher {
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=805000,RESOLUTION=854x480\nhttps://cdn.example.com/hls/480/index.m3u8\n";
    MockFetcher::new()
        .page(PAGE, &page(definitions))
        .route(
            HLS_LIST,
            200,
            "application/json",
            format!(r#"[{{"format":"hls","videoUrl":"{MASTER}"}}]"#).into_bytes(),
        )
        .route(
            MP4_LIST,
            200,
            "application/json",
            format!(
                r#"[{{"format":"mp4","quality":"480","videoUrl":"{MP4_480}"}},{{"format":"mp4","quality":"240","videoUrl":"{MP4_240}"}}]"#
            )
            .into_bytes(),
        )
        .route(MASTER, 200, "application/vnd.apple.mpegurl", master.as_bytes().to_vec())
        .route(MP4_480, 206, "video/mp4", vec![0])
        .route(MP4_240, 206, "video/mp4", vec![0])
}

fn defs() -> String {
    format!(
        r#"[{{"format":"hls","videoUrl":"{HLS_LIST}"}},{{"format":"mp4","videoUrl":"{MP4_LIST}"}}]"#
    )
}

#[test]
fn test_matches_watch_urls_only() {
    for ok in [
        "https://www.tube8.com/porn-video/79004711/",
        "https://tube8.com/teen/some-slug/12345/",
    ] {
        assert!(EXTRACTOR.suitable(&Url::parse(ok).unwrap()), "{ok}");
    }
    for no in [
        "https://www.tube8.com/",
        "https://www.tube8.com/cat/teen/",
        "https://www.example.com/porn-video/79004711/",
    ] {
        assert!(!EXTRACTOR.suitable(&Url::parse(no).unwrap()), "{no}");
    }
    assert_eq!(
        video_id(&Url::parse(PAGE).unwrap()).as_deref(),
        Some("79004711")
    );
}

#[test]
fn test_extracts_hls_and_mp4_formats() {
    let f = mock(&defs());
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    let Extracted::Video(info) = extract(&ctx, PAGE).unwrap() else {
        panic!("not a video")
    };
    assert_eq!(info.extractor_key, "Tube8");
    assert_eq!(info.id, "79004711");
    assert_eq!(info.title, "A title");
    assert_eq!(
        info.thumbnail.as_deref(),
        Some("https://cdn.example.com/t.jpg")
    );
    let mp4: Vec<u32> = info
        .formats
        .iter()
        .filter(|f| f.protocol.as_deref() != Some("m3u8_native"))
        .filter_map(|f| f.height)
        .collect();
    assert_eq!(mp4, vec![240, 480]);
    assert!(info
        .formats
        .iter()
        .any(|f| f.protocol.as_deref() == Some("m3u8_native")));
}

#[test]
fn test_a_page_without_media_is_an_extractor_error() {
    let f = MockFetcher::new().page(PAGE, "<html>gone</html>");
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    match extract(&ctx, PAGE) {
        Err(Error::Extractor { .. }) => {}
        other => panic!("{other:?}"),
    }
}

/// The sibling engine's area wall says so, not "no media".
#[test]
fn test_tube8_area_wall_is_a_geo_error() {
    let walled = MockFetcher::new().page(PAGE, &fixture("sites/youporn/area_blocked.html"));
    let ctx = Context {
        fetcher: &walled,
        max_entries: 50,
    };
    let e = extract(&ctx, PAGE).unwrap_err().to_string();
    assert!(e.contains("due to geo restriction"), "{e}");
}
