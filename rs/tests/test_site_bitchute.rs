//! BitChute extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::bitchute::{candidate_urls, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const MEDIA: &str = "https://api.bitchute.com/api/beta/video/media";
const VIDEO: &str = "https://api.bitchute.com/api/beta/video";
const CHANNEL: &str = "https://api.bitchute.com/api/beta/channel";
const MP4: &str = "https://zbbb278hfll091.bitchute.com/1VBwRfyNcKdX/UGlrF9o9b-Q.mp4";
const PAGE: &str = "https://www.bitchute.com/video/UGlrF9o9b-Q/";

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

fn mock() -> MockFetcher {
    MockFetcher::new()
        .post_json(MEDIA, &fixture("sites/bitchute/media.json"))
        .post_json(VIDEO, &fixture("sites/bitchute/video.json"))
        .post_json(CHANNEL, &fixture("sites/bitchute/channel.json"))
        .route(MP4, 200, "video/mp4", Vec::new())
}

#[test]
fn test_bitchute_suitable_matrix() {
    for ok in [
        "https://www.bitchute.com/video/UGlrF9o9b-Q/",
        "https://bitchute.com/video/UGlrF9o9b-Q",
        "https://old.bitchute.com/embed/UGlrF9o9b-Q/",
        "https://www.bitchute.com/torrent/abc/UGlrF9o9b-Q/",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.bitchute.com/channel/bitchute/",
        "https://www.bitchute.com/",
        "https://evilbitchute.com/video/x/",
        "https://bitchute.com.evil.example/video/x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_bitchute_extracts_metadata_and_probed_format() {
    let f = mock();
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "UGlrF9o9b-Q");
    assert_eq!(i.title, "This is the first video on #BitChute !");
    assert_eq!(i.duration, Some(16));
    assert_eq!(i.upload_date.as_deref(), Some("20170103"));
    assert_eq!(i.uploader.as_deref(), Some("BitChute"));
    assert_eq!(i.view_count, Some(59746));
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .ends_with("UGlrF9o9b-Q_640x360.jpg"));
    assert_eq!(i.formats.len(), 1);
    assert_eq!(i.formats[0].url, MP4);
    assert_eq!(i.formats[0].ext, "mp4");
    assert!(f.requested().contains(&MP4.to_string()));
}

#[test]
fn test_bitchute_seed_hosts_are_probed_until_one_answers() {
    let urls = candidate_urls("https://seed311.bitchute.com/a/b.mp4");
    assert_eq!(urls[0], "https://seed311.bitchute.com/a/b.mp4");
    assert_eq!(urls.len(), 17);
    assert_eq!(urls[1], "https://seed122.bitchute.com/a/b.mp4");
    assert_eq!(
        candidate_urls("https://seed122.bitchute.com/a.mp4").len(),
        16
    );
    assert_eq!(candidate_urls(MP4), [MP4]);
    let body = r#"{"video_id":"x","media_url":"https://seed311.bitchute.com/a/b.mp4"}"#;
    let f = MockFetcher::new().post_json(MEDIA, body).route(
        "https://seed125.bitchute.com/a/b.mp4",
        200,
        "video/mp4",
        Vec::new(),
    );
    let i = video(&f, "https://www.bitchute.com/video/x/").unwrap();
    assert_eq!(i.formats[0].url, "https://seed125.bitchute.com/a/b.mp4");
    assert_eq!(i.title, "x");
}

#[test]
fn test_bitchute_hls_media_url_is_one_manifest_format() {
    let body = r#"{"media_url":"https://cdn.example/live/index.m3u8"}"#;
    let f = MockFetcher::new().post_json(MEDIA, body);
    let i = video(&f, "https://www.bitchute.com/video/x/").unwrap();
    assert_eq!(i.formats[0].protocol.as_deref(), Some("m3u8_native"));
}

#[test]
fn test_bitchute_no_reachable_host_is_unavailable() {
    let f = MockFetcher::new().post_json(MEDIA, r#"{"media_url":"https://cdn.example/a.mp4"}"#);
    let e = video(&f, "https://www.bitchute.com/video/x/").unwrap_err();
    assert!(e.to_string().contains("Video is unavailable"), "{e}");
}

#[test]
fn test_bitchute_geo_block_and_missing_video() {
    let geo = br#"{"errors":[{"context":"reason","message":"Not available in your location"}]}"#;
    let f = MockFetcher::new().route(
        &format!("POST {MEDIA}"),
        403,
        "application/json",
        geo.to_vec(),
    );
    // MockFetcher keys POST routes as "POST <url>", but `route` stores raw keys.
    let e = video(&f, "https://www.bitchute.com/video/x/").unwrap_err();
    assert!(e.to_string().contains("geo-restricted"), "{e}");
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://www.bitchute.com/video/x/"),
        Err(Error::Http { status: 404, .. })
    ));
}

#[test]
fn test_bitchute_forbidden_without_reason_is_http_error_and_bad_json_is_parse_error() {
    let f = MockFetcher::new().route(
        &format!("POST {MEDIA}"),
        403,
        "application/json",
        b"{}".to_vec(),
    );
    assert!(matches!(
        video(&f, "https://www.bitchute.com/video/x/"),
        Err(Error::Http { status: 403, .. })
    ));
    let f = MockFetcher::new().post_json(MEDIA, "not json");
    assert!(matches!(
        video(&f, "https://www.bitchute.com/video/x/"),
        Err(Error::Parse(_))
    ));
    let f = MockFetcher::new().post_json(MEDIA, "{}");
    assert!(video(&f, "https://www.bitchute.com/video/x/").is_err());
}

#[test]
fn test_bitchute_rejects_foreign_url() {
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
fn test_bitchute_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "This is the first video on #BitChute !");
    assert_eq!(i.formats[0].filesize, Some(1_170_388));
    eprintln!("{:?}", i.formats[0]);
}

#[test]
fn test_bitchute_hls_master_is_expanded_as_live() {
    let f = MockFetcher::new()
        .post_json(
            MEDIA,
            r#"{"media_url":"https://cdn.example/live/index.m3u8"}"#,
        )
        .page(
            "https://cdn.example/live/index.m3u8",
            &fixture("formats/mux_bbb_master.m3u8"),
        );
    let i = video(&f, "https://www.bitchute.com/video/x/").unwrap();
    assert!(i.formats.len() > 1);
    assert!(
        i.formats.iter().all(|f| f.format_id.starts_with("hls")),
        "live playlists keep the bare id (numbered when repeated)"
    );
}
