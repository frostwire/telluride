//! Rumble extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::rumble::{classify, embed_id_from_page, RumbleId, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const API: &str = "https://rumble.com/embedJS/u3/?request=video&ver=2&v=v2e7kjc";
const PAGE: &str = "https://rumble.com/v2gszuq-augustine-college-faith-seeking-understanding-interview-with-todd-anderson.html";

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
fn test_rumble_suitable_matrix() {
    for ok in [
        "https://rumble.com/embed/v2e7kjc/",
        "https://rumble.com/embed/u3.v2e7kjc",
        "https://www.rumble.com/embed/v2e7kjc",
        PAGE,
        "https://rumble.com/v6abc12-title.html?mref=x",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://rumble.com/videos?sort=views",
        "https://rumble.com/c/SomeChannel",
        "https://rumble.com/user/someone",
        "https://rumble.com/",
        "https://rumble.com/v2abc/extra/path.html",
        "https://notrumble.com/embed/v2e7kjc",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        classify(&Url::parse("https://rumble.com/embed/v2e7kjc/").unwrap()),
        Some(RumbleId::Embed("v2e7kjc".into()))
    );
}

#[test]
fn test_rumble_embed_formats_from_api_fixture() {
    let f = MockFetcher::new().page(API, &fixture("sites/rumble/v2e7kjc.embedjs.json"));
    let i = video(&f, "https://rumble.com/embed/v2e7kjc/").unwrap();
    // FrostWire shows "Cloud:" + `extractor`: it must be yt-dlp's IE_NAME exactly.
    assert_eq!(i.extractor, "Rumble");
    assert_eq!(i.id, "v2e7kjc");
    assert_eq!(
        i.title,
        "Augustine College: Faith Seeking Understanding - Interview With Todd Anderson"
    );
    assert_eq!(i.uploader.as_deref(), Some("Freedom Feature"));
    assert_eq!(i.upload_date.as_deref(), Some("20230407"));
    assert_eq!(i.duration, Some(636));
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .ends_with("small-Augustine-College-Faith-See.jpg"));
    let mp4: Vec<(&str, Option<u32>)> = i
        .formats
        .iter()
        .filter(|f| f.format_id.starts_with("mp4"))
        .map(|f| (f.format_id.as_str(), f.height))
        .collect();
    assert_eq!(
        mp4,
        [
            ("mp4-360p-0", Some(360)),
            ("mp4-360p-1", Some(360)),
            ("mp4-480p", Some(480)),
            ("mp4-720p", Some(720)),
            ("mp4-1080p", Some(1080))
        ]
    );
    let best = i.formats.last().unwrap();
    assert_eq!(best.format_id, "mp4-1080p");
    assert_eq!(
        (best.width, best.filesize, best.tbr, best.fps),
        (Some(1920), Some(214_255_033), Some(2693.0), Some(23.98))
    );
    assert_eq!(best.ext, "mp4");
    let tl = i
        .formats
        .iter()
        .find(|f| f.format_id == "timeline-180p")
        .unwrap();
    assert_eq!(
        (tl.acodec.as_str(), tl.format_note.as_deref(), tl.fps),
        ("none", Some("Timeline"), None)
    );
}

#[test]
fn test_rumble_page_resolves_embed_and_adds_page_metadata() {
    let f = MockFetcher::new()
        .page(PAGE, &fixture("sites/rumble/v2gszuq.html"))
        .page(API, &fixture("sites/rumble/v2e7kjc.embedjs.json"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "v2e7kjc");
    assert_eq!(i.view_count, Some(139));
    assert_eq!(i.webpage_url, PAGE);
    assert!(i
        .description
        .as_deref()
        .unwrap()
        .starts_with("Augustine College"));
    assert_eq!(f.requested(), [PAGE.to_string(), API.to_string()]);
}

#[test]
fn test_rumble_embed_id_scraping_variants() {
    assert_eq!(
        embed_id_from_page(
            r#"<iframe class="x" src="https://rumble.com/embed/v1abc/?pub=4"></iframe>"#
        )
        .as_deref(),
        Some("v1abc")
    );
    assert_eq!(
        embed_id_from_page(r#"{"embedUrl":"https://rumble.com/embed/u3.v2xyz/"}"#).as_deref(),
        Some("v2xyz")
    );
    assert_eq!(
        embed_id_from_page(r#"<script>Rumble("play", {"video":"v9q","div":"p"});</script>"#)
            .as_deref(),
        Some("v9q")
    );
    assert_eq!(embed_id_from_page("<html>nothing</html>"), None);
}

#[test]
fn test_rumble_hls_audio_array_and_tar_formats() {
    let body = r#"{"title":"A &amp; B","live":2,"duration":5,"ua":{"hls":{"auto":{"url":"https://c.example/x.m3u8","meta":{}}},"tar":[{"url":"https://c.example/x.tar"}],"audio":[{"url":"https://c.example/a.m4a","meta":{"bitrate":128}}],"mp4":"junk"},"i":"https://c.example/t.jpg"}"#;
    let f = MockFetcher::new().page(API, body);
    let i = video(&f, "https://rumble.com/embed/v2e7kjc/").unwrap();
    assert_eq!(i.title, "A & B");
    assert_eq!(i.duration, None, "live streams have no duration");
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["audio", "hls"]);
    assert_eq!(i.formats[1].protocol.as_deref(), Some("m3u8_native"));
    assert_eq!(i.formats[0].vcodec, "none");
    assert_eq!(i.thumbnail.as_deref(), Some("https://c.example/t.jpg"));
}

#[test]
fn test_rumble_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, "https://rumble.com/embed/v2e7kjc/"),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(API, "<html>");
    assert!(matches!(
        video(&f, "https://rumble.com/embed/v2e7kjc/"),
        Err(Error::Parse(_))
    ));
    let f = MockFetcher::new().page(API, r#"{"ua":{}}"#);
    assert!(video(&f, "https://rumble.com/embed/v2e7kjc/").is_err());
    let f = MockFetcher::new().page(API, r#"{"title":"t","ua":{"mp4":{"720":{"url":""}}}}"#);
    assert!(video(&f, "https://rumble.com/embed/v2e7kjc/")
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new().page(PAGE, "<html>no player here</html>");
    assert!(matches!(video(&f, PAGE), Err(Error::Unsupported(_))));
    let f = MockFetcher::new();
    assert!(video(&f, PAGE).is_err());
}

#[test]
fn test_rumble_rejects_foreign_url() {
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
fn test_rumble_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "v2e7kjc");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height, f.filesize))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.height == Some(1080)));
}

#[test]
fn test_rumble_hls_master_is_expanded_into_renditions() {
    let body =
        r#"{"title":"T","ua":{"hls":{"auto":{"url":"https://c.example/x.m3u8","meta":{}}}}}"#;
    let f = MockFetcher::new().page(API, body).page(
        "https://c.example/x.m3u8",
        &fixture("formats/mux_bbb_master.m3u8"),
    );
    let i = video(&f, "https://rumble.com/embed/v2e7kjc/").unwrap();
    assert!(i.formats.len() > 1);
    assert!(i.formats.iter().all(|f| f.format_id.starts_with("hls")));
    assert!(
        i.formats.last().unwrap().height.is_some(),
        "the best rendition sorts last"
    );
}
