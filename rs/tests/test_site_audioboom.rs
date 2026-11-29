//! Audioboom extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::audioboom::{post_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://audioboom.com/posts/7398103";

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
fn test_audioboom_suitable_matrix() {
    for ok in [
        PAGE,
        "https://audioboom.com/posts/7398103-asim-chaudhry",
        "https://www.audioboom.com/boos/7398103",
        "http://audioboom.com/posts/1?x=y",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://audioboom.com/",
        "https://audioboom.com/channels/5004289",
        "https://audioboom.com/posts/abc",
        "https://notaudioboom.com/posts/1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        post_id(&Url::parse("https://audioboom.com/boos/12-x").unwrap()).as_deref(),
        Some("12")
    );
}

#[test]
fn test_audioboom_post_from_fixture() {
    let f = MockFetcher::new().page(PAGE, &fixture("sites/audioboom/7398103.html"));
    let i = video(&f, "https://audioboom.com/posts/7398103-asim-chaudhry").unwrap();
    assert_eq!(i.id, "7398103");
    assert_eq!(i.title, "Asim Chaudhry");
    assert_eq!(
        i.uploader.as_deref(),
        Some("Sue Perkins: An hour or so with...")
    );
    assert_eq!(i.duration, Some(4000));
    assert!(i
        .description
        .as_deref()
        .unwrap()
        .starts_with("Asim Chaudhry is best known"));
    assert!(!i.description.as_deref().unwrap().contains('<'));
    let f0 = &i.formats[0];
    assert_eq!((f0.ext.as_str(), f0.vcodec.as_str()), ("mp3", "none"));
    assert!(f0
        .url
        .starts_with("https://dts.podtrac.com/redirect.mp3/audioboom.com/posts/7398103.mp3"));
}

#[test]
fn test_audioboom_falls_back_to_open_graph_tags() {
    let page = r#"<meta property="og:audio" content="https://a.example/x.mp3"><meta property="og:title" content="OG"><meta property="og:description" content="D"><meta property="og:audio:artist" content="Who"><meta property="weibo:audio:duration" content="61.5">"#;
    let f = MockFetcher::new().page(PAGE, page);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(
        (i.title.as_str(), i.uploader.as_deref(), i.duration),
        ("OG", Some("Who"), Some(61))
    );
    assert_eq!(i.description.as_deref(), Some("D"));
    assert_eq!(i.formats[0].url, "https://a.example/x.mp3");
}

#[test]
fn test_audioboom_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(PAGE, "<html></html>");
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("audio url"));
    let f = MockFetcher::new().page(
        PAGE,
        r#"<meta property="og:audio" content="https://a.example/x.mp3">"#,
    );
    assert!(video(&f, PAGE).unwrap_err().to_string().contains("title"));
}

#[test]
fn test_audioboom_rejects_foreign_url() {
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
fn test_audioboom_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "Asim Chaudhry");
    eprintln!("{}", i.formats[0].url);
    assert_eq!(i.duration, Some(4000));
}
