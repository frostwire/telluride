//! Simplecast extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::simplecast::{episode_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const ID: &str = "b6dc49a2-9404-4853-9aa9-9cfc097be876";
const API: &str = "https://api.simplecast.com/episodes/b6dc49a2-9404-4853-9aa9-9cfc097be876";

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
fn test_simplecast_suitable_matrix() {
    for ok in [
        API,
        "https://player.simplecast.com/b6dc49a2-9404-4853-9aa9-9cfc097be876",
        "https://player.simplecast.com/b6dc49a2-9404-4853-9aa9-9cfc097be876?dark=true",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://api.simplecast.com/episodes/not-a-uuid",
        "https://the-re-bind-io-podcast.simplecast.com/episodes/errant-signal-UID8jZvg",
        "https://simplecast.com/",
        "https://example.com/player.simplecast.com/b6dc49a2-9404-4853-9aa9-9cfc097be876",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(episode_id(&Url::parse(API).unwrap()).as_deref(), Some(ID));
}

#[test]
fn test_simplecast_episode_from_fixture() {
    let f = MockFetcher::new().page(API, &fixture("sites/simplecast/episode.json"));
    let i = video(&f, API).unwrap();
    assert_eq!(i.id, ID);
    assert_eq!(
        i.title,
        "Errant Signal - Chris Franklin & New Wave Video Essays"
    );
    assert_eq!(i.duration, Some(5343));
    assert_eq!(i.uploader.as_deref(), Some("The RE:BIND.io Podcast"));
    assert!(i
        .description
        .as_deref()
        .unwrap()
        .starts_with("We sit down with Errant Signal"));
    let f0 = &i.formats[0];
    assert_eq!(
        (f0.ext.as_str(), f0.filesize, f0.vcodec.as_str()),
        ("mp3", Some(85_491_562), "none")
    );
    assert!(f0
        .url
        .starts_with("https://cdn.simplecast.com/audio/07d28d/"));
    assert_eq!(i.webpage_url, "https://the-re-bind-io-podcast.simplecast.com/episodes/errant-signal-chris-franklin-new-wave-video-essays-UID8jZvg");
}

#[test]
fn test_simplecast_analytics_prefix_is_removed_and_fallbacks_work() {
    let body = r#"{"title":" T ","enclosure_url":"https://dts.podtrac.com/redirect.mp3/cdn.example/a.mp3","audio_file_size":9}"#;
    let f = MockFetcher::new().page(API, body);
    let i = video(
        &f,
        "https://player.simplecast.com/b6dc49a2-9404-4853-9aa9-9cfc097be876",
    )
    .unwrap();
    assert_eq!(i.title, "T");
    assert_eq!(
        (i.formats[0].url.as_str(), i.formats[0].filesize),
        ("https://cdn.example/a.mp3", Some(9))
    );
}

#[test]
fn test_simplecast_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, API),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(API, "<html>");
    assert!(matches!(video(&f, API), Err(Error::Parse(_))));
    let f = MockFetcher::new().page(API, r#"{"enclosure_url":"https://c.example/a.mp3"}"#);
    assert!(video(&f, API).unwrap_err().to_string().contains("title"));
    let f = MockFetcher::new().page(API, r#"{"title":"T"}"#);
    assert!(video(&f, API)
        .unwrap_err()
        .to_string()
        .contains("audio url"));
}

#[test]
fn test_simplecast_rejects_foreign_url() {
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
fn test_simplecast_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, API).unwrap();
    assert_eq!(i.duration, Some(5343));
    eprintln!("{}", i.formats[0].url);
}
