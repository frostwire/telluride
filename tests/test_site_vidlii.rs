//! VidLii extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::vidlii::{page_sources, video_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::http::Fetcher;
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const WATCH: &str = "https://www.vidlii.com/watch?v=tJluaH4BJ3v";
const MP4: &str = "https://www.vidlii.com/usfi/v/tJluaH4BJ3v.C635OrYmdoSaispDcEi9q1LXCPpam_rhEZpdXuBI-ANAy_br8915ylU14TPjuI_ifMLHhh4ul2ZOielJ.mp4";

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
fn test_vidlii_suitable_matrix() {
    for ok in [
        WATCH,
        "https://vidlii.com/watch?v=tJluaH4BJ3v",
        "https://www.vidlii.com/embed?v=tJluaH4BJ3v&a=0",
        "https://www.vidlii.com/watch?feature=x&v=tJluaH4BJ3v",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.vidlii.com/watch?v=short",
        "https://www.vidlii.com/watch",
        "https://www.vidlii.com/user/abc",
        "https://notvidlii.com/watch?v=tJluaH4BJ3v",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        video_id(&Url::parse(WATCH).unwrap()).as_deref(),
        Some("tJluaH4BJ3v")
    );
}

#[test]
fn test_vidlii_watch_page_from_fixture() {
    let f = MockFetcher::new().page(WATCH, &fixture("sites/vidlii/tJluaH4BJ3v.html"));
    let result = video(&f, "https://www.vidlii.com/embed?v=tJluaH4BJ3v");
    assert_eq!(f.requested(), [WATCH]);
    let i = result.unwrap();
    // FrostWire shows "Cloud:" + `extractor`: it must be yt-dlp's IE_NAME exactly.
    assert_eq!(i.extractor, "VidLii");
    assert_eq!(i.id, "tJluaH4BJ3v");
    assert_eq!(i.title, "Vidlii is against me");
    assert_eq!(i.uploader.as_deref(), Some("APPle5auc31995"));
    assert_eq!(i.upload_date.as_deref(), Some("20171107"));
    assert_eq!(i.duration, Some(212));
    assert_eq!(i.view_count, Some(718));
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://www.vidlii.com/usfi/thmp/tJluaH4BJ3v.jpg")
    );
    assert!(i
        .description
        .as_deref()
        .unwrap()
        .starts_with("I have HAD it."));
    assert_eq!(i.formats.len(), 1);
    let f0 = &i.formats[0];
    assert_eq!(
        (
            f0.format_id.as_str(),
            f0.height,
            f0.ext.as_str(),
            f0.url.as_str()
        ),
        ("360p", Some(360), "mp4", MP4)
    );
}

fn checked_video(status: u16) -> Result<Info, Error> {
    let f = MockFetcher::new()
        .page(WATCH, &fixture("sites/vidlii/tJluaH4BJ3v.html"))
        .route(MP4, status, "video/mp4", Vec::new());
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    telluride::app::extract_video(&ctx, WATCH)
}

#[test]
fn test_vidlii_keeps_media_on_503() {
    let i = checked_video(503).unwrap();
    assert_eq!(i.formats.len(), 1);
    assert_eq!(i.formats[0].format_id, "360p");
    assert_eq!(i.formats[0].url, MP4);
}

#[test]
fn test_vidlii_reports_unavailable_media_on_404() {
    assert_eq!(
        checked_video(404).unwrap_err().to_string(),
        "Requested format is not available"
    );
}

#[test]
fn test_vidlii_page_sources_quote_styles_and_height_from_name() {
    let page =
        r#"var a = { src: "/v/a.mp4", hdsrc: '/v/720.mp4', src: "https://c.example/x.mp4" }"#;
    assert_eq!(
        page_sources(page),
        ["/v/a.mp4", "/v/720.mp4", "https://c.example/x.mp4"]
    );
    assert!(page_sources("nothing").is_empty());
    let f = MockFetcher::new()
        .page(
            WATCH,
            r#"<title>Name - VidLii</title><script>src: "/v/a.mp4", src: '/v/720.mp4'</script><meta property="video:duration" content="9"><date>Jan 02, 2020</date>"#,
        );
    let i = video(&f, WATCH).unwrap();
    assert_eq!(i.title, "Name");
    assert_eq!(i.duration, Some(9));
    assert_eq!(i.upload_date.as_deref(), Some("20200102"));
    let heights: Vec<Option<u32>> = i.formats.iter().map(|f| f.height).collect();
    assert_eq!(heights, [Some(360), Some(720)]);
}

#[test]
fn test_vidlii_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, WATCH),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(WATCH, "<html>nothing</html>");
    assert!(video(&f, WATCH).unwrap_err().to_string().contains("title"));
    let f = MockFetcher::new().page(WATCH, "<h1>T</h1>");
    assert!(video(&f, WATCH)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::offline();
    assert!(matches!(video(&f, WATCH), Err(Error::Network(_))));
}

#[test]
fn test_vidlii_rejects_foreign_url() {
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
fn test_vidlii_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, WATCH).unwrap();
    assert_eq!(i.title, "Vidlii is against me");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(!i.formats.is_empty());
}
