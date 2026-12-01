//! BandLab extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::bandlab::{classify, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const POST_ID: &str = "04b37e88dba24967b9dac8eb8567ff39_07d7f906fc96ee11b75e000d3a428fff";
const REV_ID: &str = "02d7f906-fc96-ee11-b75e-000d3a428fff";
const PAGE: &str = "https://www.bandlab.com/track/04b37e88dba24967b9dac8eb8567ff39_07d7f906fc96ee11b75e000d3a428fff";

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

fn post_api(id: &str) -> String {
    format!("https://www.bandlab.com/api/v1.3/posts/{id}")
}

fn rev_api(id: &str) -> String {
    format!("https://www.bandlab.com/api/v1.3/revisions/{id}?edit=false")
}

#[test]
fn test_bandlab_suitable_matrix() {
    for ok in [
        PAGE,
        "https://bandlab.com/post/04b37e88dba24967b9dac8eb8567ff39_07d7f906fc96ee11b75e000d3a428fff?sharedKey=abc",
        "https://www.bandlab.com/revision/02d7f906-fc96-ee11-b75e-000d3a428fff",
        "https://www.bandlab.com/embed/?id=02d7f906-fc96-ee11-b75e-000d3a428fff&blur=false",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.bandlab.com/",
        "https://www.bandlab.com/someartist",
        "https://www.bandlab.com/album/abc",
        "https://notbandlab.com/track/abc",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        classify(&Url::parse("https://www.bandlab.com/embed/?x=1&id=abc-1").unwrap()),
        Some(("abc-1".into(), "embed".into()))
    );
}

#[test]
fn test_bandlab_track_goes_through_post_and_revision() {
    let f = MockFetcher::new()
        .page(&post_api(POST_ID), &fixture("sites/bandlab/post.json"))
        .page(&rev_api(REV_ID), &fixture("sites/bandlab/revision.json"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, REV_ID);
    assert_eq!(i.title, "sweet black");
    assert_eq!(i.uploader.as_deref(), Some("ender milze"));
    assert_eq!(i.duration, Some(54));
    assert_eq!(i.upload_date.as_deref(), Some("20231210"));
    let f0 = &i.formats[0];
    assert_eq!((f0.ext.as_str(), f0.vcodec.as_str()), ("m4a", "none"));
    assert!(f0
        .url
        .starts_with("https://static.bandlab.com/revisions-formatted/338e0033"));
}

#[test]
fn test_bandlab_revision_urls_skip_the_post_call() {
    let f = MockFetcher::new().page(&rev_api(REV_ID), &fixture("sites/bandlab/revision.json"));
    assert_eq!(
        video(&f, &format!("https://www.bandlab.com/revision/{REV_ID}"))
            .unwrap()
            .id,
        REV_ID
    );
    assert_eq!(f.requested().len(), 1);
    let f = MockFetcher::new().page(&rev_api(REV_ID), &fixture("sites/bandlab/revision.json"));
    assert!(video(
        &f,
        &format!("https://www.bandlab.com/post/{POST_ID}?revId={REV_ID}")
    )
    .is_ok());
    assert_eq!(f.requested().len(), 1);
}

#[test]
fn test_bandlab_post_without_revision_uses_track_or_video_data() {
    let track = r#"{"id":"p1","type":"Track","caption":"cap","track":{"name":"Song","sample":{"audioUrl":"https://s.example/a.m4a","duration":3.5},"picture":{"url":"https://s.example/p.jpg"}},"creator":{"name":"Me"}}"#;
    let f = MockFetcher::new().page(&post_api("abc"), track);
    let i = video(&f, "https://www.bandlab.com/post/abc").unwrap();
    assert_eq!(
        (i.id.as_str(), i.title.as_str(), i.duration),
        ("p1", "Song", Some(3))
    );
    assert_eq!(i.thumbnail.as_deref(), Some("https://s.example/p.jpg"));
    let vid = format!(
        r#"{{"id":"v1","type":"Video","caption":"{}","video":{{"url":"https://s.example/v.mp4","duration":9}}}}"#,
        "word ".repeat(30)
    );
    let f = MockFetcher::new().page(&format!("{}?sharedKey=k", post_api("abc")), &vid);
    let i = video(&f, "https://www.bandlab.com/post/abc?sharedKey=k").unwrap();
    assert_eq!(i.title.chars().count(), 72);
    assert!(i.title.ends_with("..."));
    assert_eq!(i.formats[0].url, "https://s.example/v.mp4");
    assert!(f.requested()[0].ends_with("?sharedKey=k"));
}

#[test]
fn test_bandlab_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(&post_api(POST_ID), r#"{"id":"x","type":"Other"}"#);
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("post type"));
    let f = MockFetcher::new().page(&post_api(POST_ID), r#"{"type":"Track"}"#);
    assert!(video(&f, PAGE).unwrap_err().to_string().contains("post id"));
    let f = MockFetcher::new().page(
        &post_api(POST_ID),
        r#"{"id":"x","type":"Track","track":{"name":"T"}}"#,
    );
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new().page(&post_api(POST_ID), r#"{"id":"x","type":"Video"}"#);
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new()
        .page(&post_api(POST_ID), r#"{"revisionId":"r1"}"#)
        .page(&rev_api("r1"), r#"{"song":{"name":"S"}}"#);
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("revision id"));
    let f = MockFetcher::new()
        .page(&post_api(POST_ID), r#"{"revisionId":"r1"}"#)
        .page(&rev_api("r1"), r#"{"id":"r1"}"#);
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new().page(&post_api(POST_ID), "<html>");
    assert!(matches!(video(&f, PAGE), Err(Error::Parse(_))));
    let f = MockFetcher::new().page(&post_api("abc"), r#"{"revision":{"id":"r9","song":{"name":"Inline"},"mixdown":{"file":"https://s.example/m.m4a"}}}"#);
    assert_eq!(
        video(&f, "https://www.bandlab.com/post/abc").unwrap().title,
        "Inline"
    );
}

#[test]
fn test_bandlab_rejects_foreign_url() {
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
fn test_bandlab_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "sweet black");
    eprintln!("{}", i.formats[0].url);
}
