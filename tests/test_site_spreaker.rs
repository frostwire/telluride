//! Spreaker extractor: matching, fixture extraction, shows, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::spreaker::{classify, Target, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const API: &str = "https://api.spreaker.com/v2/episodes/12534508";

fn run(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract(&ctx, url)
}

fn video(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Info, Error> {
    match run(f, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

#[test]
fn test_spreaker_suitable_matrix() {
    for ok in [
        "https://api.spreaker.com/episode/12534508",
        "https://api.spreaker.com/download/episode/12534508/x.mp3",
        "https://api.spreaker.com/v2/episodes/12534508?key=k",
        "https://www.spreaker.com/episode/ep-15-music-marketing-likes-part-2--12534508",
        "https://api.spreaker.com/show/4652058",
        "https://www.spreaker.com/podcast/success-with-music--4652058",
        "https://www.spreaker.com/show/4652058/episodes/feed",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.spreaker.com/",
        "https://www.spreaker.com/user/someone",
        "https://www.spreaker.com/episode/no-id-here",
        "https://notspreaker.com/episode/1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        classify(&Url::parse("https://api.spreaker.com/v2/episodes/9?key=abc").unwrap()),
        Some(Target::Episode("9".into(), Some("abc".into())))
    );
}

#[test]
fn test_spreaker_episode_from_fixture() {
    let f = MockFetcher::new().page(API, &fixture("sites/spreaker/12534508.json"));
    let i = video(&f, "https://api.spreaker.com/episode/12534508").unwrap();
    assert_eq!(i.id, "12534508");
    assert_eq!(i.title, "EP:15 | Music Marketing (Likes) - Part 2");
    assert_eq!(i.uploader.as_deref(), Some("SWM"));
    assert_eq!(i.duration, Some(1063));
    assert_eq!(i.upload_date.as_deref(), Some("20170809"));
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .contains("images.spreaker.com/original/"));
    let f0 = &i.formats[0];
    assert_eq!(
        (f0.format_id.as_str(), f0.ext.as_str(), f0.vcodec.as_str()),
        ("mp3", "mp3", "none")
    );
    assert_eq!(
        f0.url,
        "https://api.spreaker.com/v2/episodes/12534508/download.mp3"
    );
    assert_eq!(
        i.webpage_url,
        "https://www.spreaker.com/episode/ep-15-music-marketing-likes-part-2--12534508"
    );
}

#[test]
fn test_spreaker_private_key_is_forwarded() {
    let f = MockFetcher::new().page(&format!("{API}?key=sec%20ret"), r#"{"response":{"episode":{"title":"T","download_url":"https://d.example/a.mp3","length":5000}}}"#);
    let i = video(
        &f,
        "https://api.spreaker.com/episode/12534508?key=sec%20ret",
    )
    .unwrap();
    assert_eq!(i.duration, Some(5), "falls back to `length`");
    assert_eq!(i.webpage_url, "https://www.spreaker.com/episode/12534508");
}

#[test]
fn test_spreaker_show_is_paged() {
    let base = "https://api.spreaker.com/show/4652058/episodes";
    let f = MockFetcher::new()
        .page(
            &format!("{base}?page=1&max_per_page=100"),
            &fixture("sites/spreaker/show1.json"),
        )
        .page(
            &format!("{base}?page=2&max_per_page=100"),
            &fixture("sites/spreaker/show2.json"),
        );
    let Extracted::Playlist(p) = run(&f, "https://api.spreaker.com/show/4652058").unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "4652058");
    assert_eq!(p.entries.len(), 3, "two pages: 2 + 1 episodes");
    assert!(
        p.entries[0]
            .url
            .starts_with("https://www.spreaker.com/episode/"),
        "{}",
        p.entries[0].url
    );
    let ctx = Context {
        fetcher: &f,
        max_entries: 1,
    };
    let Extracted::Playlist(p) = extract(&ctx, "https://api.spreaker.com/show/4652058").unwrap()
    else {
        panic!()
    };
    assert_eq!(p.entries.len(), 1);
}

#[test]
fn test_spreaker_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://api.spreaker.com/episode/12534508"),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(API, r#"{"response":{}}"#);
    assert!(video(&f, "https://api.spreaker.com/episode/12534508")
        .unwrap_err()
        .to_string()
        .contains("find the episode"));
    let f = MockFetcher::new().page(
        API,
        r#"{"response":{"episode":{"download_url":"https://d.example/a.mp3"}}}"#,
    );
    assert!(video(&f, "https://api.spreaker.com/episode/12534508")
        .unwrap_err()
        .to_string()
        .contains("title"));
    let f = MockFetcher::new().page(API, r#"{"response":{"episode":{"title":"T"}}}"#);
    assert!(video(&f, "https://api.spreaker.com/episode/12534508")
        .unwrap_err()
        .to_string()
        .contains("download url"));
    let f = MockFetcher::new().page(
        "https://api.spreaker.com/show/1/episodes?page=1&max_per_page=100",
        r#"{"response":{}}"#,
    );
    let Extracted::Playlist(p) = run(&f, "https://api.spreaker.com/show/1").unwrap() else {
        panic!()
    };
    assert!(p.entries.is_empty());
    let f = MockFetcher::new().page(
        "https://api.spreaker.com/show/1/episodes?page=1&max_per_page=100",
        r#"{"response":{"pager":{"results":[1,{"title":"no download"}],"last_page":1}}}"#,
    );
    let Extracted::Playlist(p) = run(&f, "https://api.spreaker.com/show/1").unwrap() else {
        panic!()
    };
    assert!(p.entries.is_empty());
}

#[test]
fn test_spreaker_rejects_foreign_url() {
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
fn test_spreaker_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://api.spreaker.com/episode/12534508").unwrap();
    assert_eq!(i.id, "12534508");
    let Extracted::Playlist(p) = run(&f, "https://api.spreaker.com/show/4652058").unwrap() else {
        panic!()
    };
    eprintln!("{} entries", p.entries.len());
    assert!(!p.entries.is_empty());
}
