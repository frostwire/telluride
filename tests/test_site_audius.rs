//! Audius extractor: matching, fixture extraction, playlists, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::audius::{classify, prepare_url, Target, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::{percent_encode, Url};

const TRACK: &str = "https://audius.co/ZEVY/sweater-weather-zevy-remix";
const BASE: &str = "https://api.audius.co";

fn resolve(url: &str) -> String {
    format!("{BASE}/v1/resolve?url={}", percent_encode(url))
}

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

fn hosts() -> MockFetcher {
    MockFetcher::new().page(
        "https://api.audius.co/",
        r#"{"data":["https://api.audius.co"]}"#,
    )
}

#[test]
fn test_audius_suitable_matrix() {
    for ok in [
        TRACK,
        "https://audius.co/ZEVY/sweater-weather-zevy-remix?x=1",
        "https://audius.co/ZEVY/album/my-album-123",
        "https://audius.co/ZEVY/playlist/my-playlist-1",
        "https://audius.co/ZEVY",
        "https://audius.co/ZEVY/",
        "https://www.audius.co/ZEVY/track",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://audius.co/",
        "https://notaudius.co/a/b",
        "https://example.com/audius.co/a/b",
        "ftp://audius.co/a/b",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert!(matches!(
        classify(&Url::parse(TRACK).unwrap()),
        Some(Target::Track(_))
    ));
    assert!(matches!(
        classify(&Url::parse("https://audius.co/a/album/b").unwrap()),
        Some(Target::Playlist(_))
    ));
    assert_eq!(
        classify(&Url::parse("https://audius.co/ZEVY/").unwrap()),
        Some(Target::Profile("ZEVY".into()))
    );
}

#[test]
fn test_audius_prepare_url_turns_slashes_in_titles_into_backslash_escapes() {
    assert_eq!(
        prepare_url("https://audius.co/u/a%2Fb", "a%2Fb"),
        "https://audius.co/u/a%5Cb"
    );
    assert_eq!(
        prepare_url("https://audius.co/u/a/b", "a/b"),
        "https://audius.co/u/a%5Cb"
    );
    assert_eq!(
        prepare_url("https://audius.co/u/plain", "plain"),
        "https://audius.co/u/plain"
    );
}

#[test]
fn test_audius_track_from_fixture() {
    let f = hosts().page(&resolve(TRACK), &fixture("sites/audius/track.json"));
    let i = video(&f, TRACK).unwrap();
    assert_eq!(i.id, "3Rzoyb8");
    assert_eq!(i.title, "Sweater Weather (ZEVY Remix)");
    assert_eq!(i.uploader.as_deref(), Some("ZEVY"));
    assert_eq!(i.duration, Some(171));
    assert!(i.thumbnail.as_deref().unwrap().ends_with("/1000x1000.jpg"));
    assert_eq!(i.formats.len(), 1);
    let f0 = &i.formats[0];
    assert_eq!(
        (f0.url.as_str(), f0.ext.as_str(), f0.vcodec.as_str()),
        (
            "https://api.audius.co/v1/tracks/3Rzoyb8/stream",
            "mp3",
            "none"
        )
    );
}

#[test]
fn test_audius_playlist_and_profile_entries() {
    let tracks =
        r#"{"data":[{"id":"a1","permalink":"/ZEVY/one","title":"One"},{"id":"b2","title":"Two"}]}"#;
    let f = hosts()
        .page(
            &resolve("https://audius.co/ZEVY/album/al"),
            r#"{"data":[{"id":"P1","playlist_name":"The Album"}]}"#,
        )
        .page(&format!("{BASE}/v1/playlists/P1/tracks"), tracks);
    let Extracted::Playlist(p) = run(&f, "https://audius.co/ZEVY/album/al").unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "The Album");
    assert_eq!(p.entries[0].url, "https://audius.co/ZEVY/one");
    assert_eq!(p.entries[1].url, "https://audius.co/b2");
    let f = hosts()
        .page(
            &format!("{BASE}/v1/full/users/handle/ZEVY"),
            &fixture("sites/audius/profile.json"),
        )
        .page(
            &format!("{BASE}/v1/full/users/handle/ZEVY/tracks"),
            &fixture("sites/audius/profile_tracks.json"),
        );
    let Extracted::Playlist(p) = run(&f, "https://audius.co/ZEVY").unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "ZEVY");
    assert_eq!(p.entries.len(), 2);
    assert_eq!(
        p.entries[0].url,
        "https://audius.co/ZEVY/sweater-weather-zevy-remix"
    );
}

#[test]
fn test_audius_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, TRACK),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page("https://api.audius.co/", r#"{"data":[]}"#);
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("API hosts"));
    let f = hosts().page(&resolve(TRACK), r#"{"message":"Not found"}"#);
    assert_eq!(
        video(&f, TRACK).unwrap_err().to_string(),
        "[Audius] API error: Not found"
    );
    let f = hosts().page(&resolve(TRACK), r#"{"other":1}"#);
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("Unexpected API response"));
    let f = hosts().page(&resolve(TRACK), r#"{"data":[1]}"#);
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("Unexpected API response"));
    let f = hosts().page(&resolve(TRACK), r#"{"data":{"title":"T"}}"#);
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("ID of the track"));
    let f = hosts().page(&resolve(TRACK), r#"{"data":{"id":"x"}}"#);
    assert!(video(&f, TRACK).unwrap_err().to_string().contains("title"));
    let f = hosts().page(&resolve("https://audius.co/u/playlist/p"), r#"{"data":[]}"#);
    assert!(run(&f, "https://audius.co/u/playlist/p").is_err());
    let f = hosts().page(
        &resolve("https://audius.co/u/playlist/p"),
        r#"{"data":[{"name":"no id"}]}"#,
    );
    assert!(run(&f, "https://audius.co/u/playlist/p")
        .unwrap_err()
        .to_string()
        .contains("playlist ID"));
    let f = hosts()
        .page(
            &resolve("https://audius.co/u/playlist/p"),
            r#"{"data":[{"id":"P"}]}"#,
        )
        .page(
            &format!("{BASE}/v1/playlists/P/tracks"),
            r#"{"data":[{"title":"no id"}]}"#,
        );
    assert!(run(&f, "https://audius.co/u/playlist/p")
        .unwrap_err()
        .to_string()
        .contains("track ID"));
    let f = hosts()
        .page(
            &resolve("https://audius.co/u/playlist/p"),
            r#"{"data":[{"id":"P"}]}"#,
        )
        .page(&format!("{BASE}/v1/playlists/P/tracks"), r#"{"data":{}}"#);
    assert!(run(&f, "https://audius.co/u/playlist/p").is_err());
    let f = hosts();
    assert!(run(&f, "https://audius.co/nobody")
        .unwrap_err()
        .to_string()
        .contains("profile info"));
    let f = hosts().page(&format!("{BASE}/v1/full/users/handle/x"), r#"{"data":[]}"#);
    assert!(run(&f, "https://audius.co/x")
        .unwrap_err()
        .to_string()
        .contains("profile info"));
}

#[test]
fn test_audius_rejects_foreign_url() {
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
fn test_audius_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, TRACK).unwrap();
    assert_eq!(i.id, "3Rzoyb8");
    eprintln!("{}", i.formats[0].url);
    let Extracted::Playlist(p) = run(&f, "https://audius.co/ZEVY").unwrap() else {
        panic!()
    };
    assert!(!p.entries.is_empty());
}

#[test]
fn test_audius_moves_to_the_next_host_when_the_first_is_down_but_not_on_a_real_answer() {
    let second = "https://api2.audius.example";
    let directory = format!(r#"{{"data":["{BASE}","{second}"]}}"#);
    let track = fixture("sites/audius/track.json");
    let resolve_on = |base: &str| format!("{base}/v1/resolve?url={}", percent_encode(TRACK));

    // First host answers 503: the second one serves the track.
    let f = MockFetcher::new()
        .page("https://api.audius.co/", &directory)
        .route(&resolve_on(BASE), 503, "text/plain", b"down".to_vec())
        .page(&resolve_on(second), &track);
    let i = video(&f, TRACK).unwrap();
    assert_eq!(i.id, "3Rzoyb8");
    assert!(
        i.formats[0].url.starts_with(second),
        "the stream link must come from the host that answered: {}",
        i.formats[0].url
    );

    // First host says "not found": that is the answer, the second host is never asked.
    let f = MockFetcher::new()
        .page("https://api.audius.co/", &directory)
        .page(&resolve_on(BASE), r#"{"message":"Not found"}"#)
        .page(&resolve_on(second), &track);
    assert_eq!(
        video(&f, TRACK).unwrap_err().to_string(),
        "[Audius] API error: Not found"
    );
    assert!(!f.requested().iter().any(|u| u.starts_with(second)));

    // Every host down: the last failure is reported.
    let f = MockFetcher::new()
        .page("https://api.audius.co/", &directory)
        .route(&resolve_on(BASE), 503, "text/plain", b"down".to_vec())
        .route(&resolve_on(second), 502, "text/plain", b"down".to_vec());
    assert!(matches!(
        video(&f, TRACK),
        Err(Error::Http { status: 502, .. })
    ));
}
