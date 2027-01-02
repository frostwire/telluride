//! Vimeo extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::vimeo::{video_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const CONFIG: &str = "https://player.vimeo.com/video/76979871/config";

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

fn id_of(u: &str) -> Option<(String, Option<String>)> {
    video_id(&Url::parse(u).unwrap())
}

#[test]
fn test_vimeo_suitable_matrix() {
    for ok in [
        "https://vimeo.com/76979871",
        "https://www.vimeo.com/76979871",
        "https://player.vimeo.com/video/76979871?h=abc",
        "https://vimeo.com/channels/staffpicks/76979871",
        "https://vimeo.com/groups/name/videos/76979871",
        "https://vimeo.com/video/76979871",
        "https://vimeo.com/76979871/0123456789",
        "https://vimeo.com/76979871?foo=bar",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://vimeo.com/",
        "https://vimeo.com/channels/staffpicks",
        "https://vimeo.com/album/123/",
        "https://vimeo.com/showcase/123",
        "https://vimeo.com/ondemand/name/123",
        "https://vimeo.com/event/123",
        "https://vimeo.com/123/review/456/abc",
        "https://vimeo.com/staff",
        "https://notvimeo.com/123",
        "https://vimeo.com.evil.example/123",
        "ftp://vimeo.com/123",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        id_of("https://vimeo.com/76979871/0123456789"),
        Some(("76979871".into(), Some("0123456789".into())))
    );
    assert_eq!(
        id_of("https://player.vimeo.com/video/5?h=abc"),
        Some(("5".into(), None))
    );
}

#[test]
fn test_vimeo_manifests_from_player_config_fixture() {
    let f = MockFetcher::new().page(CONFIG, &fixture("sites/vimeo/76979871.config.json"));
    let i = video(&f, "https://vimeo.com/76979871").unwrap();
    assert_eq!(i.id, "76979871");
    assert_eq!(i.title, "The New Vimeo Player (You Know, For Videos)");
    assert_eq!(i.uploader.as_deref(), Some("Vimeo"));
    assert_eq!(i.duration, Some(62));
    assert_eq!(i.webpage_url, "https://vimeo.com/76979871");
    let mut ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    ids.sort();
    assert!(
        ids.contains(&"hls-akfire_interconnect_quic") && ids.contains(&"hls-fastly_skyfire"),
        "{ids:?}"
    );
    assert!(ids.iter().any(|i| i.starts_with("dash-")), "{ids:?}");
    let hls = i
        .formats
        .iter()
        .find(|f| f.format_id == "hls-fastly_skyfire")
        .unwrap();
    assert_eq!(hls.protocol.as_deref(), Some("m3u8_native"));
    assert!(hls.url.contains("skyfire.vimeocdn.com"));
    let dash = i
        .formats
        .iter()
        .find(|f| f.format_id.starts_with("dash-"))
        .unwrap();
    assert_eq!(dash.protocol.as_deref(), Some("http_dash_segments"));
}

#[test]
fn test_vimeo_unlisted_hash_goes_into_the_config_request() {
    let f = MockFetcher::new().page(
        "https://player.vimeo.com/video/5/config?h=0123456789",
        r#"{"video":{"id":5,"title":"U"},"request":{"files":{"progressive":[{"url":"https://v.example/a.mp4","quality":"360p","height":360,"width":640,"fps":29.97,"bitrate":900}]}}}"#,
    );
    let i = video(&f, "https://vimeo.com/5/0123456789").unwrap();
    assert_eq!(i.formats[0].format_id, "http-360p");
    assert_eq!(
        (i.formats[0].height, i.formats[0].fps, i.formats[0].tbr),
        (Some(360), Some(29.0), Some(900.0))
    );
}

#[test]
fn test_vimeo_progressive_sorted_after_manifests_and_sep_variants() {
    let body = r#"{"video":{"id":"7","title":"T","files":{"progressive":[{"url":"https://v.example/hd.mp4","quality":"720p","height":720},{"url":"https://v.example/sd.mp4","quality":"360p","height":360},{"quality":"x"}],
        "hls":{"cdns":{"a":{"url":"https://h.example/sep/video/x/master.m3u8"},"b":{}}},
        "dash":{"cdns":{"a":{"url":"https://d.example/x/master.json?json=1"},"c":{"url":"https://d.example/y/master.json"}}}},
        "live_event":{"archive":{"status":"done","source_url":"https://v.example/live.mp4"}},"thumbs":{"640":"https://t.example/640.jpg","960":"https://t.example/960.jpg"}}}"#;
    let f = MockFetcher::new()
        .page("https://player.vimeo.com/video/7/config", body)
        .page(
            "https://d.example/x/master.json?json=1",
            r#"{"url":"https://d.example/real/master.json"}"#,
        );
    let i = video(&f, "https://player.vimeo.com/video/7").unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        [
            "dash-a",
            "dash-c",
            "hls-a",
            "hls-a_sep",
            "http-360p",
            "http-720p",
            "live-archive-source"
        ]
    );
    let url = |id: &str| {
        i.formats
            .iter()
            .find(|f| f.format_id == id)
            .unwrap()
            .url
            .clone()
    };
    assert_eq!(url("dash-a"), "https://d.example/real/master.mpd");
    assert_eq!(url("hls-a"), "https://h.example/video/x/master.m3u8");
    assert_eq!(
        url("hls-a_sep"),
        "https://h.example/sep/video/x/master.m3u8"
    );
    assert_eq!(i.thumbnail.as_deref(), Some("https://t.example/960.jpg"));
    assert_eq!(i.ext, "mp4");
}

#[test]
fn test_vimeo_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://vimeo.com/76979871"),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().route(
        CONFIG,
        403,
        "application/json",
        br#"{"message":"Private video"}"#.to_vec(),
    );
    assert_eq!(
        video(&f, "https://vimeo.com/76979871")
            .unwrap_err()
            .to_string(),
        "[Vimeo] Private video"
    );
    let f = MockFetcher::new().route(CONFIG, 403, "text/html", b"<title>Sorry</title>".to_vec());
    assert!(matches!(
        video(&f, "https://vimeo.com/76979871"),
        Err(Error::Http { status: 403, .. })
    ));
    let f = MockFetcher::new().page(CONFIG, "<html>not json</html>");
    assert!(matches!(
        video(&f, "https://vimeo.com/76979871"),
        Err(Error::Parse(_))
    ));
    let f = MockFetcher::new().page(CONFIG, r#"{"request":{}}"#);
    assert!(video(&f, "https://vimeo.com/76979871")
        .unwrap_err()
        .to_string()
        .contains("player config"));
    let f = MockFetcher::new().page(CONFIG, r#"{"video":{"id":1}}"#);
    assert!(video(&f, "https://vimeo.com/76979871")
        .unwrap_err()
        .to_string()
        .contains("title"));
    let f = MockFetcher::new().page(CONFIG, r#"{"video":{"title":"T"}}"#);
    assert!(video(&f, "https://vimeo.com/76979871")
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
}

#[test]
fn test_vimeo_rejects_foreign_url() {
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
fn test_vimeo_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://vimeo.com/76979871").unwrap();
    assert_eq!(i.id, "76979871");
    eprintln!(
        "{:?}",
        i.formats.iter().map(|f| &f.format_id).collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.format_id.starts_with("hls-")));
}

#[test]
fn test_vimeo_hls_cdn_masters_are_expanded_with_the_cdn_in_the_id() {
    let body = r#"{"video":{"id":1,"title":"T"},"request":{"files":{"hls":{"cdns":{"fastly":{"url":"https://h.example/master.m3u8"}}}}}}"#;
    let f = MockFetcher::new()
        .page("https://player.vimeo.com/video/1/config", body)
        .page(
            "https://h.example/master.m3u8",
            &fixture("formats/mux_bbb_master.m3u8"),
        );
    let i = video(&f, "https://vimeo.com/1").unwrap();
    assert!(i.formats.len() > 1);
    assert!(
        i.formats
            .iter()
            .all(|f| f.format_id.starts_with("hls-fastly")),
        "{:?}",
        i.formats.iter().map(|f| &f.format_id).collect::<Vec<_>>()
    );
}

#[test]
fn test_vimeo_concurrent_manifests() {
    let config = fixture("sites/vimeo/76979871.config.json");
    let data: serde_json::Value = serde_json::from_str(&config).unwrap();
    let files = &data["request"]["files"];
    let mut mock = MockFetcher::new().page(CONFIG, &config);
    for cdn in files["hls"]["cdns"].as_object().unwrap().values() {
        mock = mock.page(
            cdn["url"].as_str().unwrap(),
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=68000\nv.m3u8\n",
        );
    }
    let dash = files["dash"]["cdns"]["fastly_skyfire"]["url"]
        .as_str()
        .unwrap();
    let f = common::ManifestFetcher::new(
        mock.page(dash, &fixture("sites/reddit/zv89llsvexdz_dash.mpd")),
        4,
    );
    let i = video(&f, "https://vimeo.com/76979871").unwrap();
    let ids: Vec<_> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "dash-fastly_skyfire-AUDIO-1",
            "dash-akfire_interconnect_quic",
            "hls-akfire_interconnect_quic-68",
            "hls-fastly_skyfire-68",
            "dash-fastly_skyfire-VIDEO-3",
            "dash-fastly_skyfire-VIDEO-2",
            "dash-fastly_skyfire-VIDEO-1"
        ]
    );
    f.assert_overlap();
}
