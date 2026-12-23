//! RedTube extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::redtube::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::http::Fetcher;
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://www.redtube.com/38864951";
const MEDIA_HLS: &str = "https://www.redtube.com/media/hls?s=abcdef";
const MEDIA_MP4: &str = "https://www.redtube.com/media/mp4?s=ghijkl";
const MASTER: &str = "https://cdn.example.com/hls/38864951/master.m3u8?t=1";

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

fn json(body: String) -> Vec<u8> {
    body.into_bytes()
}

#[test]
fn test_redtube_suitable_matrix() {
    for ok in [
        PAGE,
        "http://it.redtube.com/66418",
        "https://redtube.com/66418",
        "https://www.redtube.com.br/103224331",
        "http://embed.redtube.com/?bgcolor=000000&id=1443286",
        "https://embed.redtube.com/?id=1443286",
        "https://www.redtube.com/38864951?utm=1",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.redtube.com/",
        "https://www.redtube.com/redtube/blowjob",
        "https://www.redtube.com/pornstar/abc",
        "https://embed.redtube.com/",
        "https://embed.redtube.com/?bgcolor=000000",
        "https://www.notredtube.com/38864951",
        "https://www.redtube.com.evil.example/38864951",
        "https://example.com/38864951",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

fn full_mock() -> MockFetcher {
    MockFetcher::new()
        .page(PAGE, &fixture("sites/redtube/video.html"))
        .route(
            MEDIA_HLS,
            200,
            "application/json",
            json(fixture("sites/redtube/media_hls.json")),
        )
        .route(
            MEDIA_MP4,
            200,
            "application/json",
            json(fixture("sites/redtube/media_mp4.json")),
        )
        .route(
            MASTER,
            200,
            "application/vnd.apple.mpegurl",
            json(fixture("sites/redtube/master.m3u8")),
        )
}

#[test]
fn test_redtube_video_from_fixture() {
    let f = full_mock();
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.extractor, "RedTube");
    assert_eq!(i.extractor_key, "RedTube");
    assert_eq!(i.id, "38864951");
    assert_eq!(i.title, "A Sample Redtube Clip");
    assert_eq!(i.upload_date.as_deref(), Some("20210111"));
    assert_eq!(i.duration, Some(646));
    assert_eq!(i.view_count, Some(1234));
    assert_eq!(i.thumbnail.as_deref(), Some("https://ei.rdtcdn.com/ld.jpg"));
    assert_eq!(i.description.as_deref(), Some("Watch this on Redtube"));
    assert_eq!(i.ext, "mp4");
    let ids: Vec<&str> = i.formats.iter().map(|x| x.format_id.as_str()).collect();
    assert!(ids.contains(&"720"), "{ids:?}");
    assert!(ids.contains(&"480"), "{ids:?}");
    assert!(
        !ids.contains(&"240"),
        "an empty videoUrl is skipped: {ids:?}"
    );
    assert!(ids.iter().any(|x| x.starts_with("hls-")), "{ids:?}");
    let p720 = i.formats.iter().find(|x| x.format_id == "720").unwrap();
    assert_eq!(p720.height, Some(720));
    assert_eq!(
        p720.url,
        "https://cdn.example.com/videos/38864951_720p.mp4?t=2"
    );
}

#[test]
fn test_redtube_embed_and_regional_urls_load_the_main_page() {
    let f = full_mock();
    let i = video(&f, "http://embed.redtube.com/?bgcolor=000000&id=38864951").unwrap();
    assert_eq!(i.id, "38864951");
    assert_eq!(f.requested()[0], PAGE);

    let f = full_mock();
    video(&f, "https://www.redtube.com.br/38864951").unwrap();
    assert_eq!(f.requested()[0], PAGE);
}

#[test]
fn test_redtube_old_sources_layout() {
    let f = MockFetcher::new().page(PAGE, &fixture("sites/redtube/sources.html"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "Old Layout");
    let urls: Vec<(&str, Option<u32>)> = i
        .formats
        .iter()
        .map(|x| (x.url.as_str(), x.height))
        .collect();
    assert!(
        urls.contains(&("https://cdn.example.com/old/720.mp4", Some(720))),
        "{urls:?}"
    );
    assert!(
        urls.contains(&("https://cdn.example.com/old/480.mp4", Some(480))),
        "{urls:?}"
    );
    assert_eq!(urls.len(), 2, "the empty 240 entry is dropped");
    assert_eq!(i.upload_date.as_deref(), Some("20210111"));
}

#[test]
fn test_redtube_source_tag_is_the_last_resort() {
    let f = MockFetcher::new().page(PAGE, &fixture("sites/redtube/source_tag.html"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.formats.len(), 1);
    assert_eq!(i.formats[0].url, "https://cdn.example.com/fallback.mp4");
    assert_eq!(i.formats[0].ext, "mp4");
}

#[test]
fn test_redtube_failure_pages() {
    let deleted = MockFetcher::new().page(PAGE, &fixture("sites/redtube/deleted.html"));
    match video(&deleted, PAGE) {
        Err(Error::Extractor { extractor, message }) => {
            assert_eq!(extractor, "RedTube");
            assert_eq!(message, "Video 38864951 has been removed");
        }
        other => panic!("{other:?}"),
    }
    let private = MockFetcher::new().page(PAGE, &fixture("sites/redtube/private.html"));
    let e = video(&private, PAGE).unwrap_err().to_string();
    assert!(e.contains("Video 38864951 is private"), "{e}");

    let nothing = MockFetcher::new().page(PAGE, &fixture("sites/redtube/nothing.html"));
    let e = video(&nothing, PAGE).unwrap_err().to_string();
    assert!(e.contains("Unable to extract video URL"), "{e}");

    assert!(matches!(
        video(&MockFetcher::new(), PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), PAGE),
        Err(Error::Network(_))
    ));
}

#[test]
fn test_redtube_a_failing_media_endpoint_leaves_the_other_formats() {
    // the hls endpoint is down: the mp4 list still yields formats
    let f = MockFetcher::new()
        .page(PAGE, &fixture("sites/redtube/video.html"))
        .route(
            MEDIA_MP4,
            200,
            "application/json",
            json(fixture("sites/redtube/media_mp4.json")),
        );
    let i = video(&f, PAGE).unwrap();
    assert!(i.formats.iter().all(|x| !x.format_id.starts_with("hls")));
    assert_eq!(i.formats.len(), 2);
}

/// Live: a video linked from the home page is extracted.
#[test]
#[ignore = "network"]
fn test_redtube_live_front_page_video() {
    use telluride::http::{Request, UreqFetcher};
    let f = UreqFetcher::new(false);
    let home = f
        .fetch(&Request::get("https://www.redtube.com/"))
        .unwrap()
        .text();
    let id = regex::Regex::new(r#"href="/(\d{5,})""#)
        .unwrap()
        .captures(&home)
        .map(|c| c[1].to_string())
        .expect("a video on the front page");
    let i = video(&f, &format!("https://www.redtube.com/{id}")).unwrap();
    assert_eq!(i.id, id);
    assert!(!i.title.is_empty());
    assert!(!i.formats.is_empty());
}

/// The same company's wall, as recorded on its sibling: not observed on this site itself.
#[test]
fn test_redtube_area_wall_is_a_geo_error() {
    let walled = MockFetcher::new().page(PAGE, &fixture("sites/youporn/area_blocked.html"));
    let e = video(&walled, PAGE).unwrap_err().to_string();
    assert!(e.contains("due to geo restriction"), "{e}");
}
