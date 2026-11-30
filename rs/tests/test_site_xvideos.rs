//! XVideos extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::xvideos::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://www.xvideos.com/video.olutcti3fd3/is_she_hot_or_what_carwash_milf";
const HLS: &str = "https://hls-cdn77.xvideos-cdn.com/pkuMynfUIsWykVOiULCIvg==,1796026628/ec9614b9-89e9-4923-bd0b-1e0d796bf4c9/6/hls.m3u8";
const BASE: &str = "https://hls-cdn77.xvideos-cdn.com/pkuMynfUIsWykVOiULCIvg==,1796026628/ec9614b9-89e9-4923-bd0b-1e0d796bf4c9/6/";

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

/// The recorded page, its master playlist, and every rendition answering.
fn mock() -> MockFetcher {
    MockFetcher::new()
        .page(PAGE, &fixture("sites/xvideos/page.html"))
        .page(HLS, &fixture("sites/xvideos/master.m3u8"))
        .page(
            &format!("{BASE}hls-480p-712d0.m3u8"),
            &fixture("sites/xvideos/hls-480p-712d0.m3u8"),
        )
        .page(
            &format!("{BASE}hls-1080p-bf489.m3u8"),
            &fixture("sites/xvideos/hls-1080p-bf489.m3u8"),
        )
        .page(
            &format!("{BASE}hls-360p-ad755.m3u8"),
            &fixture("sites/xvideos/hls-360p-ad755.m3u8"),
        )
}

#[test]
fn test_xvideos_suitable_matrix() {
    for ok in [
        "http://xvideos.com/video.ucuvbkfda4e/a_beautiful_red-haired_stranger",
        "https://www.xvideos.com/video65982001/what_s_her_name",
        "https://flashservice.xvideos.com/embedframe/4588838",
        "https://www.xvideos.com/embedframe/4588838",
        "http://static-hw.xvideos.com/swf/xv-player.swf?id_video=4588838",
        "https://xvideos.es/video4588838/biker_takes_his_girl",
        "https://www.xvideos.es/video.ucuvbkfda4e/slug",
        "https://fr.xvideos.com/video4588838/biker_takes_his_girl",
        "https://de.xvideos.com/video4588838/biker_takes_his_girl",
        "https://www.xvideos2.com/video.abc123/x",
        PAGE,
        "https://www.xvideos.com/lili_love#quickies/a/ipdtikh1a4c",
        "https://www.xvideos.com/profiles/lili_love#quickies/a/ipphaob6fd1",
        "https://www.xvideos.com/amateur-channels/wifeluna#quickies/a/47258683",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.xvideos.com/",
        "https://www.xvideos.com/tags/milf",
        "https://www.xvideos.com/lili_love",
        "https://www.xvideos.com/lili_love#other",
        "https://evilxvideos.com/video123/x",
        "https://www.xvideos.com.evil.example/video123/x",
        "https://xvideos.es.evil.example/video123/x",
        "https://www.xnxx.com/video-55awb78/skyrim_test_video",
        "ftp://www.xvideos.com/video123/x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_xvideos_extracts_metadata_with_decoded_title() {
    let i = video(&mock(), PAGE).unwrap();
    assert_eq!(i.id, "olutcti3fd3");
    assert_eq!(i.title, "IS SHE HOT OR WHAT??? CARWASH MILF");
    assert_eq!(i.extractor, "XVideos");
    assert_eq!(i.extractor_key, "XVideos");
    assert_eq!(i.duration, Some(1713));
    assert_eq!(i.webpage_url, PAGE);
    // The AVIF 16:9 thumbnail is skipped for the JPEG one.
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://thumb-cdn77.xvideos-cdn.com/ec9614b9-89e9-4923-bd0b-1e0d796bf4c9/6/xv_15_t.jpg")
    );
}

#[test]
fn test_xvideos_offers_the_hls_ladder_and_both_mp4_urls() {
    let i = video(&mock(), PAGE).unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    for want in ["mp4-low", "mp4-high"] {
        assert!(ids.contains(&want), "{ids:?}");
    }
    let hls: Vec<_> = i
        .formats
        .iter()
        .filter(|f| f.protocol.as_deref() == Some("m3u8_native"))
        .collect();
    let heights: Vec<u32> = hls.iter().filter_map(|f| f.height).collect();
    for h in [360, 480, 1080] {
        assert!(heights.contains(&h), "{heights:?}");
    }
    assert!(hls.iter().all(|f| f.format_id.starts_with("hls-")));
    // Best quality comes last, as everywhere in the crate.
    assert_eq!(i.formats.last().unwrap().height, Some(1080));
    assert!(i.formats.iter().any(|f| f.ext == "mp4"));
    // yt-dlp ranks the low MP4 below the high one.
    let at = |id: &str| i.formats.iter().position(|f| f.format_id == id).unwrap();
    assert!(at("mp4-low") < at("mp4-high"));
}

/// yt-dlp's `_check_formats`: a rendition that does not answer is dropped.
#[test]
fn test_xvideos_drops_broken_hls_renditions() {
    let f = MockFetcher::new()
        .page(PAGE, &fixture("sites/xvideos/page.html"))
        .page(HLS, &fixture("sites/xvideos/master.m3u8"))
        .page(
            &format!("{BASE}hls-480p-712d0.m3u8"),
            &fixture("sites/xvideos/hls-480p-712d0.m3u8"),
        );
    let i = video(&f, PAGE).unwrap();
    let heights: Vec<u32> = i.formats.iter().filter_map(|f| f.height).collect();
    assert_eq!(heights, [480]);
    assert!(i.formats.iter().any(|f| f.format_id == "mp4-high"));
}

#[test]
fn test_xvideos_title_falls_back_to_the_player_script_then_og() {
    let no_title_tag = r#"<html><script>
        html5player.setVideoTitle("Quoted \"fallback\" ok");
        html5player.setVideoUrlHigh('https://cdn.example.com/v/hi.mp4');
        </script></html>"#
        .replace(r#"\""#, "'");
    let f = MockFetcher::new().page(PAGE, &no_title_tag);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "Quoted 'fallback' ok");
    assert_eq!(i.formats[0].format_id, "mp4-high");

    let og_only = r#"<meta property="og:title" content="Only &amp; OG">
        <script>html5player.setVideoUrlLow('https://cdn.example.com/v/lo.mp4');</script>"#;
    let f = MockFetcher::new().page(PAGE, og_only);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "Only & OG");
    assert_eq!(i.formats[0].format_id, "mp4-low");
    assert_eq!(i.duration, None);
}

#[test]
fn test_xvideos_legacy_flv_url_is_a_format() {
    let page = r#"<title>Old one - XVIDEOS.COM</title>
        <param name="flashvars" value="id_video=1&flv_url=https%3A%2F%2Fcdn.example.com%2Fold.flv&other=1">"#;
    let f = MockFetcher::new().page(PAGE, page);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.formats.len(), 1);
    assert_eq!(i.formats[0].format_id, "flv");
    assert_eq!(i.formats[0].url, "https://cdn.example.com/old.flv");
}

#[test]
fn test_xvideos_duration_from_the_span_when_og_is_missing() {
    let page = r#"<title>T - XVIDEOS.COM</title><span class="duration">12 min</span>
        <script>html5player.setVideoUrlHigh('https://cdn.example.com/v/hi.mp4');</script>"#;
    let f = MockFetcher::new().page(PAGE, page);
    assert_eq!(video(&f, PAGE).unwrap().duration, Some(720));
}

#[test]
fn test_xvideos_reports_the_sites_own_error() {
    let f = MockFetcher::new().page(
        PAGE,
        r#"<h1 class="inlineError">This video has been <b>deleted</b></h1>"#,
    );
    let e = video(&f, PAGE).unwrap_err();
    assert!(
        matches!(
            e,
            Error::Extractor {
                extractor: "XVideos",
                ..
            }
        ),
        "{e:?}"
    );
    assert!(
        e.to_string()
            .contains("XVideos said: This video has been deleted"),
        "{e}"
    );
}

#[test]
fn test_xvideos_page_without_formats_is_an_error() {
    let f = MockFetcher::new().page(PAGE, "<title>Nothing - XVIDEOS.COM</title>");
    assert!(matches!(video(&f, PAGE), Err(Error::Extractor { .. })));
}

#[test]
fn test_xvideos_http_404_and_offline() {
    assert!(matches!(
        video(&MockFetcher::new(), PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), PAGE),
        Err(Error::Network(_))
    ));
}

/// `#quickies/a/ID` is fetched as a video page under a made-up slug, with
/// a dot before ids that are not numeric (yt-dlp's `XVideosQuickiesIE`).
#[test]
fn test_xvideos_quickies_use_the_video_page() {
    let page = r#"<title>Quick - XVIDEOS.COM</title>
        <script>html5player.setVideoUrlHigh('https://cdn.example.com/q.mp4');</script>"#;
    let f = MockFetcher::new()
        .page("https://www.xvideos.com/video.ipdtikh1a4c/_", page)
        .page("https://www.xvideos.com/video47258683/_", page);
    let i = video(
        &f,
        "https://www.xvideos.com/profiles/lili_love#quickies/a/ipdtikh1a4c",
    )
    .unwrap();
    assert_eq!(i.id, "ipdtikh1a4c");
    assert_eq!(i.webpage_url, "https://www.xvideos.com/video.ipdtikh1a4c/_");
    let i = video(
        &f,
        "https://www.xvideos.com/amateur-channels/wifeluna#quickies/a/47258683",
    )
    .unwrap();
    assert_eq!(i.id, "47258683");
    assert_eq!(
        f.requested().last().unwrap(),
        "https://www.xvideos.com/video47258683/_"
    );
}

#[test]
#[ignore = "network"]
fn test_xvideos_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "olutcti3fd3");
    assert!(!i.title.contains('&'), "{}", i.title);
    assert!(i.formats.iter().any(|f| f.height == Some(1080)));
}
