//! Eporner extractor: matching, the hash calculation, fixture extraction, dead-link probing,
//! failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::eporner::{calc_hash, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::http::Fetcher;
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://www.eporner.com/video-YNSm41ldw8s/she-s-worth-the-stretch/";
const HASH: &str = "767def73b55517d120e3901004c0f204";
const XHR: &str = "https://www.eporner.com/xhr/video/YNSm41ldw8s?hash=wvkzg31eba18x94inm81bhedg&device=generic&domain=www.eporner.com&fallback=false";
const CDN: &str = "https://vid-s1-c50-ca-cdn.eporner.com/v4/J2giuGRcwS_NtNJJQx_BEQ/1796028415_203.0.113.7_1254/19040372";

fn run(f: &dyn Fetcher, url: &str) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract(&ctx, url)
}

fn video(f: &dyn Fetcher, url: &str) -> Result<Info, Error> {
    match run(f, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

fn bytes(name: &str) -> Vec<u8> {
    common::fixture_bytes(name)
}

/// The page, the xhr answer, and every MP4 (plain and AV1) answering 206.
fn working() -> MockFetcher {
    let mut f = MockFetcher::new()
        .page(PAGE, &fixture("sites/eporner/page.html"))
        .route(
            XHR,
            200,
            "application/json",
            bytes("sites/eporner/xhr.json"),
        );
    for q in ["1080p", "720p", "480p", "360p", "240p"] {
        f = f
            .route(&format!("{CDN}-{q}.mp4"), 206, "video/mp4", vec![0])
            .route(&format!("{CDN}-{q}-av1.mp4"), 206, "video/mp4", vec![0]);
    }
    f
}

#[test]
fn test_eporner_suitable_matrix() {
    for ok in [
        PAGE,
        "http://www.eporner.com/hd-porn/95008/Infamous-Tiffany-Teen-Strip-Tease-Video/",
        "http://www.eporner.com/hd-porn/3YRUtzMcWn0/Star-Wars-XXX-Parody/",
        "http://www.eporner.com/hd-porn/3YRUtzMcWn0",
        "http://www.eporner.com/embed/3YRUtzMcWn0",
        "https://www.eporner.com/video-FJsA19J3Y3H/one-of-the-greats/",
        "https://eporner.com/video-FJsA19J3Y3H",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.eporner.com/",
        "https://www.eporner.com/cat/anal/",
        "https://www.eporner.com/pornstar/katie-kush-XXkX2/",
        "https://www.eporner.com/video-/x",
        "https://www.eporner.com.evil.example/video-FJsA19J3Y3H/x",
        "https://evileporner.com/video-FJsA19J3Y3H/x",
        "https://www.xvideos.com/video.olutcti3fd3/x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

/// Reverse engineered from the site's vjs.js: each 8 hex digits as a base 36 number.
#[test]
fn test_eporner_calc_hash() {
    assert_eq!(calc_hash(HASH), "wvkzg31eba18x94inm81bhedg");
    assert_eq!(calc_hash("00000000000000000000000000000000"), "0000");
    assert_eq!(
        calc_hash("ffffffffffffffffffffffffffffffff"),
        "1z141z31z141z31z141z31z141z3"
    );
    assert_eq!(calc_hash("not hex at all, but 32 chars!!!"), "");
}

#[test]
fn test_eporner_extracts_metadata_and_formats() {
    let i = video(&working(), PAGE).unwrap();
    assert_eq!(i.extractor, "Eporner");
    assert_eq!(i.extractor_key, "Eporner");
    assert_eq!(i.id, "YNSm41ldw8s");
    assert_eq!(i.title, "She\u{2019}s Worth The Stretch");
    assert_eq!(i.ext, "mp4");
    assert_eq!(i.duration, Some(1950));
    assert_eq!(i.view_count, Some(47853));
    assert_eq!(i.upload_date.as_deref(), Some("20261121"));
    assert_eq!(
        i.description.as_deref(),
        Some("anal, big ass, big dick, blowjob, brunette, cumshot, She\u{2019}s Worth The Stretch")
    );
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://imggen.eporner.com/19040372/1770/996/5.jpg")
    );
    let plain: Vec<_> = i.formats.iter().filter(|f| f.vcodec != "av1").collect();
    assert_eq!(plain.len(), 5);
    let mut heights: Vec<u32> = plain.iter().filter_map(|f| f.height).collect();
    heights.sort_unstable();
    assert_eq!(heights, [240, 360, 480, 720, 1080]);
    let best = plain.iter().find(|f| f.height == Some(1080)).unwrap();
    assert_eq!(best.format_id, "1080p_HD");
    assert_eq!(best.url, format!("{CDN}-1080p.mp4"));
    assert_eq!(best.protocol.as_deref(), Some("https"));
}

/// The page lists AV1 downloads: yt-dlp offers `-av1.mp4` siblings with `vcodec: av1`.
#[test]
fn test_eporner_offers_av1_siblings_when_the_page_lists_them() {
    let i = video(&working(), PAGE).unwrap();
    let av1: Vec<_> = i.formats.iter().filter(|f| f.vcodec == "av1").collect();
    assert_eq!(av1.len(), 5);
    assert!(av1.iter().all(|f| f.url.ends_with("-av1.mp4")));
    assert!(av1.iter().all(|f| f.format_id.starts_with("av1-")));
}

/// A link the CDN refuses is never offered (yt-dlp's `_check_formats`): the AV1 siblings are
/// guesses, so those that answer 404 are dropped and the real MP4s stay.
#[test]
fn test_eporner_drops_links_the_cdn_refuses() {
    let mut f = MockFetcher::new()
        .page(PAGE, &fixture("sites/eporner/page.html"))
        .route(
            XHR,
            200,
            "application/json",
            bytes("sites/eporner/xhr.json"),
        );
    for q in ["1080p", "720p", "480p", "360p", "240p"] {
        f = f.route(&format!("{CDN}-{q}.mp4"), 206, "video/mp4", vec![0]);
    }
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.formats.len(), 5);
    assert!(i.formats.iter().all(|x| !x.url.contains("-av1")));
}

/// When every plain link is dead and there is no HLS, the extractor says so.
#[test]
fn test_eporner_with_only_dead_links_has_no_formats() {
    let f = MockFetcher::new()
        .page(PAGE, &fixture("sites/eporner/page.html"))
        .route(
            XHR,
            200,
            "application/json",
            bytes("sites/eporner/xhr.json"),
        );
    match video(&f, PAGE) {
        Err(Error::Extractor { extractor, message }) => {
            assert_eq!(extractor, "Eporner");
            assert!(message.contains("No video formats"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

/// HLS sources are expanded as yt-dlp's `m3u8_id=hls`.
#[test]
fn test_eporner_expands_hls_sources() {
    let xhr = r#"{"available":true,"sources":{"hls":{"auto":{"src":"https://cdn.example.com/hls/master.m3u8"}}}}"#;
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\nhttps://cdn.example.com/hls/720.m3u8\n";
    let f = MockFetcher::new()
        .page(PAGE, &fixture("sites/eporner/page.html"))
        .route(XHR, 200, "application/json", xhr.as_bytes().to_vec())
        .route(
            "https://cdn.example.com/hls/master.m3u8",
            200,
            "application/vnd.apple.mpegurl",
            master.as_bytes().to_vec(),
        );
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.formats.len(), 1);
    assert!(
        i.formats[0].format_id.starts_with("hls"),
        "{:?}",
        i.formats[0]
    );
    assert_eq!(i.formats[0].protocol.as_deref(), Some("m3u8_native"));
    assert_eq!(i.formats[0].height, Some(720));
}

#[test]
fn test_eporner_sources_of_odd_shapes_are_skipped() {
    let xhr = format!(
        r#"{{"available":true,"sources":{{"mp4":{{"720p HD":{{"src":"{CDN}-720p.mp4"}},"480p":"not an object","360p":{{"src":"ftp://x/y.mp4"}},"240p":{{}}}},"dash":[1,2]}}}}"#
    );
    let f = MockFetcher::new()
        .page(PAGE, &fixture("sites/eporner/page.html"))
        .route(XHR, 200, "application/json", xhr.into_bytes())
        .route(&format!("{CDN}-720p.mp4"), 206, "video/mp4", vec![0]);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.formats.iter().filter(|f| f.vcodec != "av1").count(), 1);
}

#[test]
fn test_eporner_embed_and_hd_porn_urls_use_their_id() {
    for url in [
        "https://www.eporner.com/embed/YNSm41ldw8s",
        "https://www.eporner.com/hd-porn/YNSm41ldw8s/some-title/",
    ] {
        let f = working().page(url, &fixture("sites/eporner/page.html"));
        assert_eq!(video(&f, url).unwrap().id, "YNSm41ldw8s", "{url}");
    }
}

/// An old numeric `hd-porn` URL redirects to the page of the real id: that id wins.
#[test]
fn test_eporner_the_redirected_id_wins() {
    let old = "http://www.eporner.com/hd-porn/95008/Some-Old-Title/";
    let f = working().redirect(old, PAGE);
    assert_eq!(video(&f, old).unwrap().id, "YNSm41ldw8s");
}

#[test]
fn test_eporner_the_page_is_asked_for_with_normal_headers_only() {
    let f = working();
    video(&f, PAGE).unwrap();
    let req = &f.request_headers(PAGE)[0];
    assert!(req.contains_key("User-Agent"), "{req:?}");
    assert!(!req.contains_key("Cookie"), "{req:?}");
}

#[test]
fn test_eporner_failure_pages() {
    // the site refuses the video: yt-dlp's "<IE_NAME> said: <message>"
    let gone = MockFetcher::new()
        .page(PAGE, &fixture("sites/eporner/page.html"))
        .route(
            XHR,
            200,
            "application/json",
            bytes("sites/eporner/xhr_unavailable.json"),
        );
    match video(&gone, PAGE) {
        Err(Error::Extractor { extractor, message }) => {
            assert_eq!(extractor, "Eporner");
            assert_eq!(
                message,
                "Eporner said: This video has been removed by the uploader"
            );
        }
        other => panic!("{other:?}"),
    }
    // a page without the player hash
    let nohash = MockFetcher::new().page(PAGE, &fixture("sites/eporner/no_hash.html"));
    assert!(matches!(video(&nohash, PAGE), Err(Error::Extractor { .. })));
    // the xhr answer is not JSON, or has no sources
    for body in ["<html>nope</html>", r#"{"available":true}"#] {
        let f = MockFetcher::new()
            .page(PAGE, &fixture("sites/eporner/page.html"))
            .route(XHR, 200, "application/json", body.as_bytes().to_vec());
        assert!(video(&f, PAGE).is_err(), "{body}");
    }
    // transport errors
    assert!(matches!(
        video(&MockFetcher::new(), PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), PAGE),
        Err(Error::Network(_))
    ));
}

/// A title missing from the ld+json and og tags falls back to `<title>`.
#[test]
fn test_eporner_title_falls_back_to_the_title_tag() {
    let page = format!(
        "<html><head><title>Plain Title - EPORNER</title></head><body>EP.video.player.hash = '{HASH}';</body></html>"
    );
    let f = MockFetcher::new()
        .page(PAGE, &page)
        .route(
            XHR,
            200,
            "application/json",
            bytes("sites/eporner/xhr.json"),
        )
        .route(&format!("{CDN}-720p.mp4"), 206, "video/mp4", vec![0]);
    assert_eq!(video(&f, PAGE).unwrap().title, "Plain Title");
}

/// Live: the real page extracts with working links.
#[test]
#[ignore = "network"]
fn test_eporner_live_video() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "YNSm41ldw8s");
    assert!(
        i.formats.iter().any(|x| x.height == Some(720)),
        "{:?}",
        i.formats
    );
}
