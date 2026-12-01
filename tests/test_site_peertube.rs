//! PeerTube extractor: matching, fixture extraction, playlists, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::peertube::{classify, is_instance, Kind, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const VID: &str = "9c9de5e8-0a1e-484a-b099-e80766180a6d";
const API: &str = "https://framatube.org/api/v1/videos/9c9de5e8-0a1e-484a-b099-e80766180a6d";
const MASTER: &str = "https://framatube.org/static/streaming-playlists/hls/9c9de5e8-0a1e-484a-b099-e80766180a6d/c28d0633-b88d-44c0-a236-e5f40f7e2d35-master.m3u8";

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
fn test_peertube_suitable_matrix() {
    for ok in [
        "https://framatube.org/videos/watch/9c9de5e8-0a1e-484a-b099-e80766180a6d",
        "https://framatube.org/w/hFdJoTuyhNJVa1cDWd1d12",
        "https://framatube.org/videos/embed/9c9de5e8-0a1e-484a-b099-e80766180a6d?autoplay=1",
        "https://framatube.org/api/v1/videos/9c9de5e8-0a1e-484a-b099-e80766180a6d",
        "https://framatube.org/c/framasoft_channel/videos",
        "https://framatube.org/a/framasoft",
        "https://framatube.org/w/p/hFdJoTuyhNJVa1cDWd1d12",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://example.com/videos/watch/9c9de5e8-0a1e-484a-b099-e80766180a6d",
        "https://framatube.org/",
        "https://framatube.org/videos/watch/short",
        "https://framatube.org/about",
        "https://notframatube.org/w/hFdJoTuyhNJVa1cDWd1d12",
        "ftp://framatube.org/w/hFdJoTuyhNJVa1cDWd1d12",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert!(is_instance("FRAMATUBE.org") && !is_instance("youtube.com"));
    assert_eq!(
        classify(&Url::parse("https://framatube.org/w/p/abc").unwrap()),
        Some(Kind::List {
            host: "framatube.org".into(),
            collection: "video-playlists",
            name: "abc".into()
        })
    );
}

#[test]
fn test_peertube_video_from_fixture() {
    let f = MockFetcher::new()
        .page(API, &fixture("sites/peertube/9c9de5e8.json"))
        .page(MASTER, &fixture("sites/peertube/master.m3u8"))
        .page(
            &format!("{API}/description"),
            r#"{"description":"The full description."}"#,
        );
    let i = video(&f, &format!("https://framatube.org/w/{VID}")).unwrap();
    assert_eq!(i.id, VID);
    assert_eq!(i.title, "What is PeerTube?");
    assert_eq!(i.uploader.as_deref(), Some("Framasoft"));
    assert_eq!(i.upload_date.as_deref(), Some("20181001"));
    assert_eq!(i.duration, Some(113));
    assert_eq!(
        i.description.as_deref(),
        Some("The full description."),
        "long descriptions are re-fetched"
    );
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://framatube.org/lazy-static/"));
    assert_eq!(
        i.webpage_url,
        format!("https://framatube.org/videos/watch/{VID}")
    );
    let files: Vec<(&str, Option<u32>, Option<u64>)> = i
        .formats
        .iter()
        .filter(|f| f.protocol.as_deref() == Some("https"))
        .map(|f| (f.format_id.as_str(), f.height, f.filesize))
        .collect();
    assert!(
        files.contains(&("1080p", Some(1080), Some(16_815_344))),
        "{files:?}"
    );
    assert!(i
        .formats
        .iter()
        .any(|f| f.protocol.as_deref() == Some("m3u8_native") && f.height == Some(240)));
    assert_eq!(i.formats.last().unwrap().height, Some(1080));
    assert!(
        i.formats.iter().all(|f| !f.format_id.is_empty()),
        "unnamed live renditions are numbered"
    );
}

#[test]
fn test_peertube_audio_only_and_resolution_labels() {
    let body = r#"{"name":"T","files":[{"fileUrl":"https://i.example/a.mp3","resolution":{"label":"0p"},"size":5},{"fileUrl":"https://i.example/v.mp4","resolution":{"label":"1280x720"}},{"fileUrl":"https://i.example/n.mp4"},{"fileUrl":"nope"}]}"#;
    let f = MockFetcher::new().page(&format!("https://framatube.org/api/v1/videos/{VID}"), body);
    let i = video(&f, &format!("https://framatube.org/videos/watch/{VID}")).unwrap();
    let a = i.formats.iter().find(|f| f.format_id == "0p").unwrap();
    assert_eq!((a.vcodec.as_str(), a.filesize), ("none", Some(5)));
    let v = i
        .formats
        .iter()
        .find(|f| f.format_id == "1280x720")
        .unwrap();
    assert_eq!((v.width, v.height), (Some(1280), Some(720)));
    assert!(i
        .formats
        .iter()
        .any(|f| f.format_id == "0" && f.url == "https://i.example/n.mp4"));
    assert_eq!(i.formats.len(), 3);
}

#[test]
fn test_peertube_channel_is_a_paged_playlist() {
    let host = "https://framatube.org/api/v1/video-channels/chan";
    let mut first = Vec::new();
    for n in 0..30 {
        first.push(format!(
            r#"{{"shortUUID":"id{n:020}","name":"V{n}","duration":{n}}}"#
        ));
    }
    let f = MockFetcher::new()
        .page(host, r#"{"displayName":"The Channel"}"#)
        .page(&format!("{host}/videos?sort=-createdAt&start=0&count=30&nsfw=both"), &format!(r#"{{"data":[{}]}}"#, first.join(",")))
        .page(&format!("{host}/videos?sort=-createdAt&start=30&count=30&nsfw=both"), r#"{"data":[{"video":{"shortUUID":"zzzzzzzzzzzzzzzzzzzzzz","name":"Nested"}},{"name":"no id"}]}"#);
    let Extracted::Playlist(p) = run(&f, "https://framatube.org/c/chan/videos").unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "The Channel");
    assert_eq!(p.entries.len(), 31);
    assert_eq!(
        p.entries[0].url,
        "https://framatube.org/w/id00000000000000000000"
    );
    assert_eq!(p.entries[30].title, "Nested");
    let ctx = Context {
        fetcher: &f,
        max_entries: 5,
    };
    let Extracted::Playlist(p) = extract(&ctx, "https://framatube.org/c/chan").unwrap() else {
        panic!()
    };
    assert_eq!(p.entries.len(), 5);
}

#[test]
fn test_peertube_failure_paths() {
    let url = format!("https://framatube.org/videos/watch/{VID}");
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, &url),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(API, "<html>");
    assert!(matches!(video(&f, &url), Err(Error::Parse(_))));
    let f = MockFetcher::new().page(API, r#"{"files":[]}"#);
    assert!(video(&f, &url).unwrap_err().to_string().contains("title"));
    let f = MockFetcher::new().page(API, r#"{"name":"T"}"#);
    assert!(video(&f, &url)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new();
    assert!(run(&f, "https://framatube.org/a/someone").is_err());
}

#[test]
fn test_peertube_rejects_foreign_url() {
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
fn test_peertube_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, &format!("https://framatube.org/videos/watch/{VID}")).unwrap();
    assert_eq!(i.title, "What is PeerTube?");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.height == Some(1080)));
}
