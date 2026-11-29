//! Twitch VOD and channel-video extractor: matching, fixtures, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::error::Result;
use telluride::extractor::twitch_vod::{classify, usher_url, Target, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::http::{Fetcher, Request, Response, Stream};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const VOD: &str = "https://www.twitch.tv/videos/2928653119";
const GQL: &str = "https://gql.twitch.tv/gql";

/// GraphQL answers chosen by what the POST body asks for; everything else goes to the mock.
struct Site {
    mock: MockFetcher,
    meta: String,
    token: String,
    lists: Vec<String>,
    calls: std::sync::atomic::AtomicUsize,
}

impl Fetcher for Site {
    fn fetch(&self, req: &Request) -> Result<Response> {
        if req.url == GQL {
            let body = String::from_utf8_lossy(&req.body).into_owned();
            let answer = if body.contains("\"VideoMetadata\"") {
                Some(self.meta.clone())
            } else if body.contains("videoPlaybackAccessToken") {
                Some(self.token.clone())
            } else if body.contains("FilterableVideoTower_Videos") {
                let page = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.lists.get(page).cloned().or(Some("[]".into()))
            } else {
                None
            };
            if let Some(a) = answer {
                return Ok(Response {
                    status: 200,
                    final_url: GQL.into(),
                    headers: Default::default(),
                    body: a.into_bytes(),
                });
            }
        }
        self.mock.fetch(req)
    }

    fn open(&self, req: &Request) -> Result<Stream> {
        self.mock.open(req)
    }
}

fn site(mock: MockFetcher) -> Site {
    Site {
        mock,
        meta: fixture("sites/twitch_vod/meta.json"),
        token: fixture("sites/twitch_vod/token.json"),
        lists: vec![fixture("sites/twitch_vod/list.json")],
        calls: Default::default(),
    }
}

fn usher() -> String {
    usher_url(
        "2928653119",
        r#"{"authorization":{"forbidden":false}}"#,
        "abc123sig",
    )
}

fn run(f: &dyn Fetcher, url: &str) -> std::result::Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract(&ctx, url)
}

fn video(f: &dyn Fetcher, url: &str) -> std::result::Result<Info, Error> {
    match run(f, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

#[test]
fn test_twitch_vod_suitable_matrix() {
    for ok in [
        VOD,
        "https://m.twitch.tv/videos/2928653119?t=1h",
        "http://www.twitch.tv/riotgames/v/6528877?t=5m10s",
        "https://www.twitch.tv/riotgames/video/6528877",
        "https://player.twitch.tv/?video=v2928653119&parent=x",
        "https://www.twitch.tv/riotgames/schedule?vodID=2928653119",
        "https://www.twitch.tv/riotgames/videos",
        "https://www.twitch.tv/riotgames/videos?filter=archives&sort=views",
        "https://www.twitch.tv/riotgames/profile",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.twitch.tv/riotgames",
        "https://www.twitch.tv/riotgames/clips",
        "https://www.twitch.tv/riotgames/clip/Abc",
        "https://clips.twitch.tv/FaintLightGullWholeWheat",
        "https://www.twitch.tv/riotgames/videos?filter=clips",
        "https://www.twitch.tv/riotgames/videos?filter=collections",
        "https://www.twitch.tv/videos/abc",
        "https://nottwitch.tv/videos/1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        classify(&Url::parse("https://www.twitch.tv/x/videos?filter=highlights").unwrap()),
        Some(Target::Channel("x".into(), Some("HIGHLIGHT")))
    );
    assert_eq!(
        classify(&Url::parse(VOD).unwrap()),
        Some(Target::Vod("2928653119".into()))
    );
}

#[test]
fn test_twitch_vod_from_fixtures() {
    let f = site(MockFetcher::new().page(&usher(), &fixture("sites/twitch_vod/master.m3u8")));
    let i = video(&f, VOD).unwrap();
    assert_eq!(i.id, "v2928653119");
    assert_eq!(i.title, "GEN vs BLG | WORLDS 2026 | Finals");
    assert_eq!(i.uploader.as_deref(), Some("Riot Games"));
    assert_eq!(i.duration, Some(33077));
    assert_eq!(i.upload_date.as_deref(), Some("20261114"));
    assert_eq!(i.view_count, Some(3_066_695));
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    for want in [
        "1080p60",
        "720p60",
        "720p",
        "480p",
        "360p",
        "160p",
        "Audio_Only",
    ] {
        assert!(ids.contains(&want), "{want} in {ids:?}");
    }
    assert_eq!(
        i.formats.last().unwrap().format_id,
        "1080p60",
        "the source rendition sorts best"
    );
    assert!(i
        .formats
        .iter()
        .all(|f| f.protocol.as_deref() == Some("m3u8_native")));
}

#[test]
fn test_twitch_vod_failure_paths() {
    let u = usher();
    let f = site(MockFetcher::new().route(
        &u,
        403,
        "application/json",
        br#"[{"error_code":"vod_manifest_restricted"}]"#.to_vec(),
    ));
    assert!(video(&f, VOD)
        .unwrap_err()
        .to_string()
        .contains("subscriber-only"));
    let f = site(MockFetcher::new().route(
        &u,
        403,
        "application/json",
        br#"[{"error_code":"geoblocked","error":"nope"}]"#.to_vec(),
    ));
    assert_eq!(
        video(&f, VOD).unwrap_err().to_string(),
        "[TwitchVod] geoblocked: nope"
    );
    let f = site(MockFetcher::new().route(&u, 403, "text/html", b"<html>".to_vec()));
    assert!(matches!(
        video(&f, VOD),
        Err(Error::Http { status: 403, .. })
    ));
    let f = site(MockFetcher::new());
    assert!(matches!(
        video(&f, VOD),
        Err(Error::Http { status: 404, .. })
    ));
    let mut f = site(MockFetcher::new());
    f.meta = r#"[{"data":{"video":null}},{"data":{"video":null}}]"#.into();
    assert_eq!(
        video(&f, VOD).unwrap_err().to_string(),
        "[TwitchVod] Video 2928653119 does not exist"
    );
    let mut f = site(MockFetcher::new());
    f.token = r#"{"data":{}}"#.into();
    assert!(video(&f, VOD)
        .unwrap_err()
        .to_string()
        .contains("access token"));
    let f = site(MockFetcher::new().page(&u, "not a playlist"));
    assert!(video(&f, VOD).is_err());
    let mut f = site(MockFetcher::new().page(&u, &fixture("sites/twitch_vod/master.m3u8")));
    f.meta = r#"[{"data":{"video":{"id":"2928653119","previewThumbnailURL":"https://x/404_processing_90x60.png"}}}]"#.into();
    let i = video(&f, VOD).unwrap();
    assert_eq!(
        (i.title.as_str(), i.thumbnail),
        ("Untitled Broadcast", None)
    );
}

#[test]
fn test_twitch_channel_videos_are_a_playlist() {
    let f = site(MockFetcher::new());
    let Extracted::Playlist(p) = run(&f, "https://www.twitch.tv/riotgames/videos").unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "riotgames - All Videos sorted by Date");
    assert_eq!(p.entries.len(), 3);
    assert_eq!(p.entries[0].id, "v2928653119");
    assert_eq!(p.entries[0].url, "https://www.twitch.tv/videos/2928653119");
    assert_eq!(p.entries[0].duration, Some(33077));
    let Extracted::Playlist(p) = run(
        &f,
        "https://www.twitch.tv/riotgames/videos?filter=archives&sort=views",
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(p.title, "riotgames - Past Broadcasts sorted by Popular");
}

#[test]
fn test_twitch_channel_paging_and_errors() {
    let page = |ids: &[&str], cursor: &str| {
        let mut edges: Vec<String> = ids
            .iter()
            .map(|i| format!(r#"{{"__typename":"VideoEdge","cursor":"{cursor}","node":{{"__typename":"Video","id":"{i}","title":"T{i}"}}}}"#))
            .collect();
        edges.push(r#"{"__typename":"Other"}"#.into());
        edges.push(r#"{"__typename":"VideoEdge","node":{"__typename":"X"}}"#.into());
        format!(
            r#"[{{"data":{{"user":{{"id":"1","videos":{{"edges":[{}]}}}}}}}}]"#,
            edges.join(",")
        )
    };
    let mut f = site(MockFetcher::new());
    f.lists = vec![page(&["1", "2"], "c1"), page(&["3"], "c2"), page(&[], "")];
    let Extracted::Playlist(p) = run(&f, "https://www.twitch.tv/x/videos").unwrap() else {
        panic!()
    };
    assert_eq!(
        p.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["v1", "v2", "v3"]
    );
    let mut f = site(MockFetcher::new());
    f.lists = vec![page(&["1", "2"], "c1"), page(&["3"], "c2")];
    let ctx = Context {
        fetcher: &f,
        max_entries: 2,
    };
    let Extracted::Playlist(p) = extract(&ctx, "https://www.twitch.tv/x/videos").unwrap() else {
        panic!()
    };
    assert_eq!(p.entries.len(), 2);
    let mut f = site(MockFetcher::new());
    f.lists = vec![r#"[{"data":{"user":{"id":""}}}]"#.into()];
    assert!(run(&f, "https://www.twitch.tv/nobody/videos")
        .unwrap_err()
        .to_string()
        .contains("not found"));
    let mut f = site(MockFetcher::new());
    f.lists = vec![r#"[{"data":{"user":{"id":"1","videos":{"edges":[]}}}}]"#.into()];
    let Extracted::Playlist(p) = run(&f, "https://www.twitch.tv/x/videos").unwrap() else {
        panic!()
    };
    assert!(p.entries.is_empty());
}

#[test]
fn test_twitch_vod_rejects_foreign_url() {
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
fn test_twitch_vod_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let Extracted::Playlist(p) = run(&f, "https://www.twitch.tv/riotgames/videos").unwrap() else {
        panic!()
    };
    assert!(!p.entries.is_empty());
    eprintln!("{} entries, first {}", p.entries.len(), p.entries[0].url);
    let i = video(&f, &p.entries[0].url).unwrap();
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.height == Some(720)));
}
