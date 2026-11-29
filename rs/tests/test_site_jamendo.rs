//! Jamendo extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::jamendo::{classify, jam_call, Target, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const TRACK: &str = "https://www.jamendo.com/track/196219/stories-from-emona-i";

fn api(resource: &str, id: &str) -> String {
    format!("https://www.jamendo.com/api/{resource}s?id%5B%5D={id}")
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

fn site() -> MockFetcher {
    MockFetcher::new()
        .page(
            &api("track", "196219"),
            &fixture("sites/jamendo/track.json"),
        )
        .page(
            &api("artist", "340652"),
            &fixture("sites/jamendo/artist.json"),
        )
        .page(&api("album", "29279"), &fixture("sites/jamendo/album.json"))
}

#[test]
fn test_jamendo_suitable_matrix() {
    for ok in [
        TRACK,
        "https://www.jamendo.com/track/196219",
        "https://jamendo.com/track/1/x?a=b",
        "https://licensing.jamendo.com/en/track/196219/stories",
        "https://www.jamendo.com/album/29279/between-two-worlds",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.jamendo.com/",
        "https://www.jamendo.com/artist/340652/x",
        "https://www.jamendo.com/track/abc",
        "https://notjamendo.com/track/1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        classify(&Url::parse(TRACK).unwrap()),
        Some(Target::Track("196219".into()))
    );
    assert_eq!(
        classify(&Url::parse("https://www.jamendo.com/album/29279").unwrap()),
        Some(Target::Album("29279".into()))
    );
}

#[test]
fn test_jamendo_signature_header_matches_the_site_scheme() {
    let expected = format!("${}*0.5~", telluride::scrape::sha1_hex(b"/api/tracks0.5"));
    assert_eq!(jam_call("/api/tracks", "0.5"), expected);
    assert!(
        jam_call("/api/tracks", "0.5").starts_with('$')
            && jam_call("/api/tracks", "0.5").ends_with("*0.5~")
    );
}

#[test]
fn test_jamendo_track_from_fixtures() {
    let i = video(&site(), TRACK).unwrap();
    assert_eq!(i.id, "196219");
    assert_eq!(i.title, "Stories from Emona I");
    assert_eq!(i.duration, Some(210));
    assert_eq!(i.upload_date.as_deref(), Some("20080730"));
    assert_eq!(i.view_count, Some(2_702_401));
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://usercontent.jamendo.com"));
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["mp31", "mp32", "ogg1", "flac"]);
    let flac = i.formats.last().unwrap();
    assert_eq!((flac.ext.as_str(), flac.vcodec.as_str()), ("flac", "none"));
    assert_eq!(
        flac.url,
        "https://flac.jamendo.com/?trackid=196219&format=flac&from=app-97dab294"
    );
    assert_eq!(i.ext, "flac");
}

#[test]
fn test_jamendo_album_is_a_playlist() {
    let Extracted::Playlist(p) = run(&site(), "https://www.jamendo.com/album/29279/x").unwrap()
    else {
        panic!()
    };
    assert_eq!(p.title, "Between two worlds");
    assert_eq!(p.entries.len(), 4);
    assert_eq!(
        p.entries[0].url,
        format!("https://www.jamendo.com/track/{}", p.entries[0].id)
    );
}

#[test]
fn test_jamendo_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, TRACK),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(&api("track", "196219"), "[]");
    assert!(video(&f, TRACK)
        .unwrap_err()
        .to_string()
        .contains("was not found"));
    let f = MockFetcher::new().page(&api("track", "196219"), "<html>");
    assert!(matches!(video(&f, TRACK), Err(Error::Parse(_))));
    let f = MockFetcher::new().page(&api("track", "196219"), r#"[{"id":196219}]"#);
    assert!(video(&f, TRACK).unwrap_err().to_string().contains("title"));
    let f = MockFetcher::new().page(&api("track", "196219"), r#"[{"id":196219,"name":"N"}]"#);
    let i = video(&f, TRACK).unwrap();
    assert_eq!(
        (i.uploader, i.thumbnail),
        (None, None),
        "artist and cover are optional"
    );
    let f = MockFetcher::new().page(
        &api("album", "5"),
        r#"[{"id":5,"tracks":[{},{"id":"7","name":"S"}]}]"#,
    );
    let Extracted::Playlist(p) = run(&f, "https://www.jamendo.com/album/5").unwrap() else {
        panic!()
    };
    assert_eq!((p.title.as_str(), p.entries.len()), ("5", 1));
}

#[test]
fn test_jamendo_rejects_foreign_url() {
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
fn test_jamendo_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, TRACK).unwrap();
    assert_eq!(i.title, "Stories from Emona I");
    eprintln!(
        "{:?} by {:?}",
        i.formats.iter().map(|f| &f.format_id).collect::<Vec<_>>(),
        i.uploader
    );
    assert_eq!(i.formats.len(), 4);
}
