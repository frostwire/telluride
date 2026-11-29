//! Pinterest extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::pinterest::{pin_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::{percent_encode, Url};

const PIN: &str = "https://www.pinterest.com/pin/664281013778109217/";

fn api(id: &str) -> String {
    let data = format!(r#"{{"options":{{"field_set_key":"unauth_react_main_pin","id":"{id}"}}}}"#);
    format!(
        "https://www.pinterest.com/resource/PinResource/get/?data={}",
        percent_encode(&data)
    )
}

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
fn test_pinterest_suitable_matrix() {
    for ok in [
        PIN,
        "https://pinterest.com/pin/664281013778109217",
        "https://www.pinterest.co.uk/pin/some-title--664281013778109217/",
        "https://fr.pinterest.com/pin/664281013778109217/",
        "https://www.pinterest.de/pin/1/",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.pinterest.com/",
        "https://www.pinterest.com/someone/board/",
        "https://www.pinterest.com/pin/abc/",
        "https://www.pinterest.invalid/pin/1/",
        "https://notpinterest.com/pin/1/",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        pin_id(&Url::parse("https://www.pinterest.com/pin/t-x--12/").unwrap()).as_deref(),
        Some("12")
    );
}

#[test]
fn test_pinterest_video_pin_from_fixture() {
    let f = MockFetcher::new().page(
        &api("664281013778109217"),
        &fixture("sites/pinterest/664281013778109217.json"),
    );
    let i = video(&f, PIN).unwrap();
    assert_eq!(i.id, "664281013778109217");
    assert_eq!(i.title, "Origami");
    assert_eq!(i.duration, Some(57));
    assert_eq!(i.upload_date.as_deref(), Some("20200625"));
    assert_eq!(i.webpage_url, PIN);
    let mp4 = i.formats.iter().find(|f| f.format_id == "V_720P").unwrap();
    assert_eq!(
        (mp4.height, mp4.width, mp4.ext.as_str()),
        (Some(1920), Some(1080), "mp4")
    );
    assert_eq!(
        mp4.url,
        "https://v1.pinimg.com/videos/mc/720p/12/83/f0/1283f06c1c8fa040011cd7231f33f069.mp4"
    );
    let hls: Vec<&str> = i
        .formats
        .iter()
        .filter(|f| f.protocol.as_deref() == Some("m3u8_native"))
        .map(|f| f.url.as_str())
        .collect();
    assert_eq!(
        hls.len(),
        1,
        "the two HLS entries share one URL, which is listed once"
    );
}

#[test]
fn test_pinterest_hls_playlist_is_expanded_and_story_pins_work() {
    let body = r#"{"resource_response":{"data":{"id":"5","domain":"Uploaded by user","story_pin_data":{"pages":[{"blocks":[{"x":1},{"video":{"video_list":{"V_HLSV4":{"url":"https://v.example/a.m3u8","duration":2000},"V_EXP":{"url":"https://v.example/b.mp4","width":10,"height":20}}}}]}]}}}}"#;
    let f = MockFetcher::new().page(&api("5"), body).page(
        "https://v.example/a.m3u8",
        &fixture("formats/mux_bbb_master.m3u8"),
    );
    let i = video(&f, "https://www.pinterest.com/pin/5/").unwrap();
    assert_eq!(i.duration, Some(2));
    assert!(
        i.formats
            .iter()
            .filter(|f| f.format_id.starts_with("V_HLSV4"))
            .count()
            > 1
    );
    assert!(i
        .formats
        .iter()
        .any(|f| f.format_id == "V_EXP" && f.height == Some(20)));
    assert_eq!(i.title, "5", "untitled pins use their id");
}

#[test]
fn test_pinterest_external_embeds_are_delegated() {
    let body = r#"{"resource_response":{"data":{"id":"6","domain":"youtube.com","embed":{"src":"https://other.example/clip.mp4"}}}}"#;
    let f = MockFetcher::new().page(&api("6"), body);
    let i = video(&f, "https://www.pinterest.com/pin/6/").unwrap();
    assert_eq!(i.formats[0].url, "https://other.example/clip.mp4");
}

#[test]
fn test_pinterest_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, PIN),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(&api("664281013778109217"), "<html>");
    assert!(matches!(video(&f, PIN), Err(Error::Parse(_))));
    let f = MockFetcher::new().page(&api("664281013778109217"), r#"{"resource_response":{}}"#);
    assert!(video(&f, PIN).unwrap_err().to_string().contains("pin data"));
    let f = MockFetcher::new().page(
        &api("664281013778109217"),
        r#"{"resource_response":{"data":{"id":"1","title":"T","domain":"Uploaded by user"}}}"#,
    );
    assert!(video(&f, PIN)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
}

#[test]
fn test_pinterest_rejects_foreign_url() {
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
fn test_pinterest_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PIN).unwrap();
    assert_eq!(i.title, "Origami");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.format_id == "V_720P"));
}
