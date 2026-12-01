//! Wikimedia Commons extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::wikimedia::{file_name, EXTRACTOR, USER_AGENT};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::{percent_encode, Url};

const PAGE: &str = "https://commons.wikimedia.org/wiki/File:Die_Temperaturkurve_der_Erde_(ZDF,_Terra_X)_720p_HD_50FPS.webm";

fn api(title: &str) -> String {
    format!(
        "https://commons.wikimedia.org/w/api.php?action=query&format=json&titles={}&prop=videoinfo&viprop={}",
        percent_encode(&format!("File:{title}")),
        percent_encode("timestamp|user|url|size|derivatives|timedtext|extmetadata")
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
fn test_wikimedia_suitable_matrix() {
    for ok in [
        PAGE,
        "https://commons.wikimedia.org/wiki/File:Two-toed_sloth_rail_walking_%E4%BA%8C_(HD).webm",
        "https://commons.wikimedia.org/wiki/File:Song.ogg?uselang=de",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://commons.wikimedia.org/wiki/Category:Videos",
        "https://commons.wikimedia.org/wiki/Main_Page",
        "https://en.wikipedia.org/wiki/File:Song.ogg",
        "https://commons.wikimedia.org/",
        "https://example.com/commons.wikimedia.org/wiki/File:x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        file_name(&Url::parse("https://commons.wikimedia.org/wiki/File:A_b.webm#x").unwrap())
            .as_deref(),
        Some("A_b.webm")
    );
}

#[test]
fn test_wikimedia_video_from_fixture() {
    let name = "Die_Temperaturkurve_der_Erde_(ZDF,_Terra_X)_720p_HD_50FPS.webm";
    let f = MockFetcher::new().page(&api(name), &fixture("sites/wikimedia/temperature.json"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "83227919");
    assert_eq!(
        i.title,
        "Die Temperaturkurve der Erde (ZDF, Terra X) 720p HD 50FPS"
    );
    assert_eq!(i.uploader.as_deref(), Some("ZDF Terra X Redaktion"));
    assert_eq!(i.upload_date.as_deref(), Some("20200819"));
    assert_eq!(i.duration, Some(45));
    let src = i.formats.iter().find(|f| f.format_id == "source").unwrap();
    assert_eq!(
        (src.height, src.width, src.filesize, src.ext.as_str()),
        (Some(1080), Some(1920), Some(48_727_669), "webm")
    );
    assert_eq!(
        src.http_headers.get("User-Agent").map(String::as_str),
        Some(USER_AGENT)
    );
    let d240 = i.formats.iter().find(|f| f.height == Some(240)).unwrap();
    assert_eq!(
        (
            d240.vcodec.as_str(),
            d240.acodec.as_str(),
            d240.ext.as_str()
        ),
        ("vp9", "opus", "webm")
    );
    assert_eq!(d240.tbr, Some(264.024));
    let mov = i.formats.iter().find(|f| f.ext == "mov").unwrap();
    assert_eq!((mov.vcodec.as_str(), mov.height), ("mp4v", Some(360)));
    assert!(i
        .formats
        .iter()
        .all(|f| !f.format_id.is_empty() && f.http_headers.contains_key("User-Agent")));
    assert_eq!(i.formats.last().unwrap().height, Some(1080));
    assert!(i.description.is_some());
}

#[test]
fn test_wikimedia_audio_files_and_missing_pages() {
    let body = r#"{"query":{"pages":{"-1":{"title":"File:Nope.ogg","missing":""}}}}"#;
    let f = MockFetcher::new().page(&api("Nope.ogg"), body);
    assert!(
        video(&f, "https://commons.wikimedia.org/wiki/File:Nope.ogg")
            .unwrap_err()
            .to_string()
            .contains("No video info")
    );
    let f = MockFetcher::new().page(&api("Nope.ogg"), r#"{"query":{}}"#);
    assert!(
        video(&f, "https://commons.wikimedia.org/wiki/File:Nope.ogg")
            .unwrap_err()
            .to_string()
            .contains("find the page")
    );
    let body = r#"{"query":{"pages":{"5":{"pageid":5,"videoinfo":[{"url":"https://upload.example/a.ogg","size":3,"derivatives":[{"src":"https://upload.example/a.mp3","type":"audio/mpeg"},{"src":"nope"}]}]}}}}"#;
    let f = MockFetcher::new().page(&api("A_b.ogg"), body);
    let i = video(&f, "https://commons.wikimedia.org/wiki/File:A_b.ogg").unwrap();
    assert_eq!(i.title, "A_b.ogg");
    assert_eq!(i.id, "5");
    assert!(i.formats.iter().any(|f| f.ext == "mp3"));
}

#[test]
fn test_wikimedia_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    let name = "Die_Temperaturkurve_der_Erde_(ZDF,_Terra_X)_720p_HD_50FPS.webm";
    let f = MockFetcher::new().page(&api(name), "<html>");
    assert!(matches!(video(&f, PAGE), Err(Error::Parse(_))));
    let f = MockFetcher::new().page(
        &api(name),
        r#"{"query":{"pages":{"1":{"videoinfo":[{"derivatives":[]}]}}}}"#,
    );
    assert!(video(&f, PAGE).unwrap_err().to_string().contains("page id"));
    let f = MockFetcher::new().page(
        &api(name),
        r#"{"query":{"pages":{"1":{"pageid":1,"videoinfo":[{}]}}}}"#,
    );
    assert!(video(&f, PAGE)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
}

#[test]
fn test_wikimedia_rejects_foreign_url() {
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
fn test_wikimedia_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "83227919");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height, &f.ext))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.height == Some(1080)));
}
