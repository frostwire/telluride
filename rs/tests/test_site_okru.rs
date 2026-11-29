//! OK.ru extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::okru::{player_options, video_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://ok.ru/video/20079905452";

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

fn page_for(id: &str, metadata: &str) -> String {
    let opts =
        format!(r#"{{"flashvars":{{"metadata":{metadata}}},"id":"{id}"}}"#).replace('"', "&quot;");
    format!(r#"<div data-options="{opts}"></div>"#)
}

#[test]
fn test_okru_suitable_matrix() {
    for ok in [
        PAGE,
        "https://www.ok.ru/video/20079905452",
        "http://odnoklassniki.ru/video/5791150498",
        "https://ok.ru/videoembed/62036049272859-0",
        "https://ok.ru/live/12345",
        "https://ok.ru/web-api/video/moviePlayer/20079905452",
        "https://ok.ru/dk?st.cmd=movieLayer&st.mvId=20079905452",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://ok.ru/",
        "https://ok.ru/profile/123",
        "https://ok.ru/video/abc",
        "https://notok.ru/video/123",
        "https://ok.ru.evil.example/video/123",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        video_id(&Url::parse("https://ok.ru/videoembed/9").unwrap()),
        Some(("9".into(), true))
    );
}

#[test]
fn test_okru_extracts_qualities_from_fixture() {
    let f = MockFetcher::new().page(PAGE, &fixture("sites/okru/20079905452.html"));
    let i = video(&f, "https://ok.ru/video/20079905452").unwrap();
    // FrostWire shows "Cloud:" + `extractor`: it must be yt-dlp's IE_NAME exactly.
    assert_eq!(i.extractor, "Odnoklassniki");
    assert_eq!(i.id, "20079905452");
    assert_eq!(i.title, "Культура меняет нас (прекрасный ролик!))");
    assert_eq!(i.duration, Some(100));
    assert_eq!(i.upload_date.as_deref(), Some("20141207"));
    assert!(i.thumbnail.is_some());
    let mp4: Vec<(&str, Option<u32>)> = i
        .formats
        .iter()
        .filter(|f| f.protocol.as_deref() == Some("https"))
        .map(|f| (f.format_id.as_str(), f.height))
        .collect();
    assert_eq!(
        mp4,
        [
            ("mobile", Some(144)),
            ("lowest", Some(240)),
            ("low", Some(360)),
            ("sd", Some(480)),
            ("hd", Some(720))
        ]
    );
    assert!(i
        .formats
        .iter()
        .any(|f| f.format_id == "hls" && f.protocol.as_deref() == Some("m3u8_native")));
    assert!(i
        .formats
        .iter()
        .any(|f| f.format_id == "webm" && f.protocol.as_deref() == Some("http_dash_segments")));
    assert_eq!(i.formats.last().unwrap().format_id, "hd");
}

#[test]
fn test_okru_embed_url_uses_the_videoembed_page() {
    let f = MockFetcher::new().page(
        "https://ok.ru/videoembed/77",
        &page_for(
            "77",
            r#"{"movie":{"title":"E"},"videos":[{"name":"sd","url":"https://v.example/a.mp4"}]}"#,
        ),
    );
    let i = video(&f, "https://ok.ru/videoembed/77").unwrap();
    assert_eq!(i.title, "E");
}

#[test]
fn test_okru_metadata_url_is_posted_when_not_inlined() {
    let opts = r#"{"flashvars":{"metadataUrl":"https%3A%2F%2Fmeta.example%2Fm","location":"a b"},"id":"88"}"#.replace('"', "&quot;");
    let page = format!(r#"<div data-options="{opts}"></div>"#);
    let f = MockFetcher::new()
        .page("https://ok.ru/video/88", &page)
        .post_json("https://meta.example/m", r#"{"movie":{"title":"P"},"author":{"name":"Zed"},"rtmpUrl":"rtmp://live.example/app","ondemandHls":"https://h.example/x.m3u8","videos":[{"name":"full","url":"https://v.example/f.mp4"},{"name":"weird","url":"nope"}]}"#);
    let i = video(&f, "https://ok.ru/video/88").unwrap();
    assert_eq!(i.title, "P");
    assert_eq!(i.uploader.as_deref(), Some("Zed"));
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["rtmp", "hls", "full"]);
    assert_eq!(i.formats[0].ext, "flv");
    assert_eq!(i.formats[2].height, Some(1080));
}

#[test]
fn test_okru_external_players_are_delegated() {
    let opts = r#"{"isExternalPlayer":true,"url":"https://other.example/video.mp4","id":"5"}"#
        .replace('"', "&quot;");
    let f = MockFetcher::new().page(
        "https://ok.ru/video/5",
        &format!(r#"<div data-options="{opts}">"#),
    );
    let i = video(&f, "https://ok.ru/video/5").unwrap();
    assert_eq!(i.formats[0].url, "https://other.example/video.mp4");
    let f = MockFetcher::new().page(
        "https://ok.ru/video/6",
        &page_for(
            "6",
            r#"{"provider":"USER_YOUTUBE","movie":{"contentId":"abc123"}}"#,
        ),
    );
    let _ = video(&f, "https://ok.ru/video/6");
    assert!(f
        .requested()
        .contains(&"https://www.youtube.com/watch?v=abc123".to_string()));
}

#[test]
fn test_okru_site_errors_are_reported() {
    let f = MockFetcher::new().page(
        PAGE,
        r#"<div class="vp_video_stub_txt">The video was blocked <b>by</b> the owner</div>"#,
    );
    assert_eq!(
        video(&f, PAGE).unwrap_err().to_string(),
        "[Odnoklassniki] The video was blocked by the owner"
    );
    let f = MockFetcher::new().page(PAGE, "<div>Access to this video is restricted</div>");
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("authentication is required"));
    let f = MockFetcher::new().page(PAGE, "<html></html>");
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("Unable to extract player"));
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, PAGE),
        Err(Error::Http { status: 404, .. })
    ));
}

#[test]
fn test_okru_metadata_and_format_failures() {
    let f = MockFetcher::new().page(PAGE, &page_for("20079905452", r#"{"movie":{}}"#));
    assert!(video(&f, PAGE).unwrap_err().to_string().contains("title"));
    let f = MockFetcher::new().page(
        PAGE,
        &page_for(
            "20079905452",
            r#"{"movie":{"title":"T"},"paymentInfo":{"price":1}}"#,
        ),
    );
    assert!(video(&f, PAGE).unwrap_err().to_string().contains("paid"));
    let f = MockFetcher::new().page(PAGE, &page_for("20079905452", r#"{"movie":{"title":"T"}}"#));
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let opts = r#"{"flashvars":{},"id":"20079905452"}"#.replace('"', "&quot;");
    let f = MockFetcher::new().page(PAGE, &format!(r#"<div data-options="{opts}">"#));
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("player metadata"));
    assert!(player_options("<div data-options='{bad 1}'>", "1").is_none());
    assert!(player_options(r#"<div data-options='{"id":"1"}'>"#, "1").is_some());
}

#[test]
fn test_okru_rejects_foreign_url() {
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
fn test_okru_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://ok.ru/video/20079905452").unwrap();
    assert_eq!(i.id, "20079905452");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(i
        .formats
        .iter()
        .any(|f| f.ext == "mp4" && f.protocol.as_deref() == Some("https")));
}

#[test]
fn test_okru_hls_and_dash_manifests_are_expanded() {
    let meta = r#"{"movie":{"title":"M"},"ondemandHls":"https://h.example/x.m3u8","ondemandDash":"https://h.example/x.mpd"}"#;
    let f = MockFetcher::new()
        .page("https://ok.ru/video/9", &page_for("9", meta))
        .page(
            "https://h.example/x.m3u8",
            &fixture("formats/mux_bbb_master.m3u8"),
        )
        .page("https://h.example/x.mpd", &fixture("formats/bbb_30fps.mpd"));
    let i = video(&f, "https://ok.ru/video/9").unwrap();
    assert!(
        i.formats
            .iter()
            .filter(|f| f.format_id.starts_with("hls"))
            .count()
            > 1
    );
    assert!(
        i.formats
            .iter()
            .filter(|f| f.format_id.starts_with("dash"))
            .count()
            > 1
    );
}
