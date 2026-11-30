//! XNXX extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::xnxx::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://www.xnxx.com/video-55awb78/skyrim_test_video";
const HLS: &str = "https://hls-cdn77.xnxx-cdn.com/TWjkP4z-oko-hQRuAsCgjg==,1796027063/606b175b-da7c-4e2b-8f4e-cde799a0d59b/0/hls.m3u8";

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

fn mock() -> MockFetcher {
    MockFetcher::new()
        .page(PAGE, &fixture("sites/xnxx/page.html"))
        .page(HLS, &fixture("sites/xnxx/master.m3u8"))
}

#[test]
fn test_xnxx_suitable_matrix() {
    for ok in [
        PAGE,
        "http://www.xnxx.com/video-55awb78/",
        "http://video.xnxx.com/video1135332/lida_naked_funny_actress_5_",
        "http://www.xnxx3.com/video-55awb78/",
        "https://video.xnxx3.com/video-55awb78/x",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.xnxx.com/",
        "https://www.xnxx.com/search/milf",
        "https://www.xnxx.com/video-55awb78",
        "https://xnxx.com/video-55awb78/x",
        "https://www.xnxx.com.evil.example/video-55awb78/x",
        "https://evilxnxx.com/video-55awb78/x",
        "https://www.xvideos.com/video.olutcti3fd3/x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_xnxx_extracts_metadata() {
    let i = video(&mock(), PAGE).unwrap();
    assert_eq!(i.id, "55awb78");
    assert_eq!(i.title, "Skyrim Test Video");
    assert_eq!(i.extractor, "XNXX");
    assert_eq!(i.extractor_key, "XNXX");
    assert_eq!(i.duration, Some(469));
    assert!(i.thumbnail.as_deref().unwrap().ends_with("xn_12_t.jpg"));
    assert_eq!(i.webpage_url, PAGE);
}

#[test]
fn test_xnxx_formats_are_two_mp4s_and_the_hls_ladder() {
    let i = video(&mock(), PAGE).unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert!(ids.contains(&"low") && ids.contains(&"high"), "{ids:?}");
    let low = i.formats.iter().find(|f| f.format_id == "low").unwrap();
    assert!(low.url.contains("video_240p.mp4"));
    let heights: Vec<u32> = i
        .formats
        .iter()
        .filter(|f| f.protocol.as_deref() == Some("m3u8_native"))
        .filter_map(|f| f.height)
        .collect();
    for h in [250, 360, 480, 720, 1080] {
        assert!(heights.contains(&h), "{heights:?}");
    }
    assert_eq!(i.formats.last().unwrap().height, Some(1080));
    let at = |id: &str| i.formats.iter().position(|f| f.format_id == id).unwrap();
    assert!(at("low") < at("high"));
}

#[test]
fn test_xnxx_protocol_relative_urls_view_count_and_title_fallback() {
    let page = r#"<title>x - XNXX.COM</title><span id="nb-views-number" class="x">1,234,567</span>
        <script>
        html5player.setVideoTitle("Script title");
        html5player.setThumbUrl('https://t.example.com/a.jpg');
        html5player.setVideoUrlHigh('//cdn.example.com/v/hi.mp4');
        </script>"#;
    let f = MockFetcher::new().page(PAGE, page);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "Script title");
    assert_eq!(i.view_count, Some(1_234_567));
    assert_eq!(i.thumbnail.as_deref(), Some("https://t.example.com/a.jpg"));
    assert_eq!(i.formats.len(), 1);
    assert_eq!(i.formats[0].url, "https://cdn.example.com/v/hi.mp4");
    assert_eq!(i.duration, None);
}

#[test]
fn test_xnxx_unreachable_hls_still_leaves_the_mp4s() {
    let f = MockFetcher::new().page(PAGE, &fixture("sites/xnxx/page.html"));
    let i = video(&f, PAGE).unwrap();
    assert!(i.formats.iter().any(|f| f.format_id == "high"));
}

#[test]
fn test_xnxx_failures() {
    assert!(matches!(
        video(&MockFetcher::new(), PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), PAGE),
        Err(Error::Network(_))
    ));
    let f = MockFetcher::new().page(PAGE, "<html><body>Deleted</body></html>");
    assert!(matches!(video(&f, PAGE), Err(Error::Extractor { .. })));
    let f = MockFetcher::new().page(
        PAGE,
        r#"<meta property="og:title" content="Has title only">"#,
    );
    assert!(matches!(video(&f, PAGE), Err(Error::Extractor { .. })));
}

#[test]
#[ignore = "network"]
fn test_xnxx_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "55awb78");
    assert!(i.formats.iter().any(|f| f.height == Some(1080)));
}
