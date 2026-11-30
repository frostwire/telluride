//! xHamster extractor: URL deciphering (cross-checked against yt-dlp's own
//! byte generator through the synthetic fixture), matching, extraction,
//! embeds, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use serde_json::Value;
use telluride::error::Error;
use telluride::extractor::xhamster::{decipher_format_url, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://xhamster.com/videos/synthetic-xhamster-test-video-xh1234567";
const MASTER: &str = "https://hls.cdn.example.test/v/1/master.m3u8?token=a1";
const FALLBACK_MASTER: &str =
    "https://fb.cdn.example.test/media=hls4/multi=256x144:144p,426x240:240p/token=b2/master.m3u8";
const M240: &str = "https://hls.cdn.example.test/v/1/240p.m3u8";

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

fn cases() -> Value {
    serde_json::from_str(&fixture("sites/xhamster/cases.json")).unwrap()
}

/// Every plain MP4 link of the fixture page.
fn mp4_urls() -> Vec<String> {
    let mut urls: Vec<String> = cases()["plain"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(|u| u.as_str())
        .filter(|u| u.contains(".mp4"))
        .map(str::to_string)
        .collect();
    urls.push("https://old.cdn.example.test/480.mp4".to_string());
    urls
}

fn mock_without(dead: &[&str]) -> MockFetcher {
    let master = fixture("sites/xhamster/master.m3u8");
    let mut f = MockFetcher::new()
        .page(PAGE, &fixture("sites/xhamster/page.html"))
        .page(MASTER, &master)
        .page(FALLBACK_MASTER, &master)
        .page(M240, &master);
    for url in mp4_urls() {
        f = if dead.iter().any(|d| url.contains(d)) {
            f.route(&url, 403, "text/plain", b"Wrong key".to_vec())
        } else {
            f.route(&url, 206, "video/mp4", vec![0])
        };
    }
    f
}

fn mock() -> MockFetcher {
    mock_without(&[])
}

/// Every algorithm (1 to 7), full-ciphertext and path forms, against the
/// strings yt-dlp's generator encrypted.
#[test]
fn test_xhamster_deciphers_what_yt_dlp_encrypts() {
    let c = cases();
    for (name, hex) in c["hex"].as_object().unwrap() {
        let plain = c["plain"][name].as_str().unwrap();
        assert_eq!(
            decipher_format_url(hex.as_str().unwrap()).as_deref(),
            Some(plain),
            "{name}"
        );
    }
    // The ciphertext as the first path segment of a URL keeps the rest.
    let fb = c["fallback_hex"].as_str().unwrap();
    assert_eq!(
        decipher_format_url(&format!("https://fb.cdn.example.test/{fb}/master.m3u8")).as_deref(),
        Some(FALLBACK_MASTER)
    );
    assert_eq!(
        decipher_format_url(&format!("https://fb.cdn.example.test/{fb},x/y")).as_deref(),
        Some("https://fb.cdn.example.test/media=hls4/multi=256x144:144p,426x240:240p/token=b2,x/y")
    );
}

#[test]
fn test_xhamster_decipher_rejects_what_it_cannot_read() {
    for bad in [
        "",
        "076a390221",                      // dummy ciphertext, shorter than 12 digits
        "zzzz-not-hex",                    // not hex, not a URL
        "0900000000aabbccddeeff00112233",  // unknown algorithm 9
        "ffffffffffffffff",                // unknown algorithm 255
        "01000000",                        // too short for a seed and data
        "https://example.test/plain/path", // URL without a ciphertext segment
        "https://example.test/0123456789abcdef", // ciphertext but no remainder
        "123456789abcdef",                 // odd number of digits
    ] {
        assert_eq!(decipher_format_url(bad), None, "{bad:?}");
    }
}

#[test]
fn test_xhamster_suitable_matrix() {
    for ok in [
        PAGE,
        "https://xhamster.com/videos/my-verification-video-scottishmistress23-11937369",
        "https://de.xhamster.com/videos/slug-xhAbc12",
        "https://xhamster.one/videos/slug-xh1",
        "https://xhamster.desi/videos/slug-1",
        "https://xhamster20.desi/videos/my-verification-video-11937369",
        "https://xhamster3.com/videos/slug-5",
        "https://xhms.pro/videos/slug-5",
        "https://xhday.com/videos/slug-5",
        "https://xhvid.com/videos/lk-mm-xhc6wn6",
        "https://m.xhamster.com/videos/slug-xh1",
        "https://xhamster.com/movies/1509445/femaleagent_shy_beauty_takes_the_bait.html",
        "https://xhamster.com/xembed.php?video=3328539",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://xhamster.com/",
        "https://xhamster.com/users/someone",
        "https://xhamster.com/videos/",
        "https://xhamster.com/xembed.php?video=abc",
        "https://xhamster.com/xembed.php",
        "https://evilxhamster.com/videos/slug-1",
        "https://xhamster.com.evil.example/videos/slug-1",
        "https://notxhamster.desi/videos/slug-1",
        "ftp://xhamster.com/videos/slug-1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_xhamster_extracts_metadata() {
    let i = video(&mock(), PAGE).unwrap();
    assert_eq!(i.id, "xh1234567");
    assert_eq!(i.title, "Synthetic xHamster test video");
    assert_eq!(i.extractor, "XHamster");
    assert_eq!(i.description.as_deref(), Some("A test description"));
    assert_eq!(i.upload_date.as_deref(), Some("20190703"));
    assert_eq!(i.uploader.as_deref(), Some("tester"));
    assert_eq!(i.duration, Some(46));
    assert_eq!(i.view_count, Some(18070));
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://thumb.cdn.example.test/1280x720.jpg")
    );
}

#[test]
fn test_xhamster_formats_cover_sources_hls_and_standard() {
    let i = video(&mock(), PAGE).unwrap();
    let by_id = |id: &str| i.formats.iter().find(|f| f.format_id == id);
    // videoModel.sources: height from the label, size from `download`, Referer from the page.
    let old = by_id("mp4-480p").expect("mp4-480p");
    assert_eq!(old.url, "https://old.cdn.example.test/480.mp4");
    assert_eq!(old.height, Some(480));
    assert_eq!(old.filesize, Some(123_456));
    assert_eq!(
        old.http_headers.get("Referer").map(String::as_str),
        Some(PAGE)
    );
    assert!(i.formats.iter().all(|f| f.format_id != "mp4-bad"));
    // standard: the url and fallback of one quality are both kept (renamed by position).
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert!(
        ids.contains(&"h264-720p-0") && ids.contains(&"h264-720p-1"),
        "{ids:?}"
    );
    for id in ["h264-480p", "h264-360p", "av1-1080p", "h264-144"] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    assert!(
        !ids.iter().any(|i| i.starts_with("weird")),
        "unknown algorithm is skipped"
    );
    // Codec guessed from the URL.
    assert_eq!(by_id("av1-1080p").unwrap().vcodec, "av1");
    assert_eq!(by_id("h264-480p").unwrap().vcodec, "h264");
    assert_eq!(by_id("h264-360p").unwrap().vcodec, "unknown");
    // HLS: the master (and its fallback, and the .m3u8 standard entry) are expanded.
    let hls: Vec<_> = i
        .formats
        .iter()
        .filter(|f| f.protocol.as_deref() == Some("m3u8_native"))
        .collect();
    assert_eq!(hls.len(), 6, "{ids:?}");
    assert!(hls.iter().all(|f| !f.http_headers.contains_key("Referer")));
    // Sorted worst to best by (res, m3u8 preferred, tbr): the tallest format is last, and
    // at equal height the HLS rendition ranks above the plain HTTP one.
    assert_eq!(i.formats.last().unwrap().format_id, "av1-1080p");
    let pos = |pred: &dyn Fn(&telluride::model::Format) -> bool| {
        i.formats.iter().rposition(pred).unwrap()
    };
    let http_720 = pos(&|f| f.height == Some(720) && f.protocol.as_deref() == Some("https"));
    let hls_720 = pos(&|f| f.height == Some(720) && f.protocol.as_deref() == Some("m3u8_native"));
    assert!(http_720 < hls_720);
}

/// The CDN answers "Wrong key" to most clients on the plain MP4 links (yt-dlp skips them too):
/// those formats are not offered, the working ones stay.
#[test]
fn test_xhamster_drops_plain_mp4_links_that_answer_403() {
    let i = video(&mock_without(&["720p.h264.mp4", "144p.mp4"]), PAGE).unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert!(
        !ids.iter().any(|id| id.starts_with("h264-720p-")),
        "{ids:?}"
    );
    assert!(!ids.contains(&"h264-144"), "{ids:?}");
    assert!(
        ids.contains(&"h264-480p") && ids.contains(&"av1-1080p"),
        "{ids:?}"
    );
    // HLS is not probed away
    assert!(i
        .formats
        .iter()
        .any(|f| f.protocol.as_deref() == Some("m3u8_native")));
}

/// A page whose every MP4 link is dead still has its HLS.
#[test]
fn test_xhamster_with_only_dead_mp4_links_keeps_hls() {
    let i = video(&mock_without(&[".mp4"]), PAGE).unwrap();
    assert!(!i.formats.is_empty());
    assert!(i
        .formats
        .iter()
        .all(|f| f.protocol.as_deref() == Some("m3u8_native")));
}

/// Every plain link is probed before it is offered.
#[test]
fn test_xhamster_probes_each_plain_link() {
    let f = mock();
    video(&f, PAGE).unwrap();
    assert!(f.requested().iter().any(|u| u.contains("480p.h264.mp4")));
}

/// The mobile site serves another page; the desktop one is fetched.
#[test]
fn test_xhamster_mobile_urls_fetch_the_desktop_page() {
    let f = mock();
    let m = "https://m.xhamster.com/videos/synthetic-xhamster-test-video-xh1234567";
    let desktop = "https://xhamster.com/videos/synthetic-xhamster-test-video-xh1234567";
    let i = video(&f, m).unwrap();
    assert_eq!(i.webpage_url, desktop);
    assert_eq!(f.requested()[0], desktop);
}

#[test]
fn test_xhamster_reports_closed_videos() {
    let f = MockFetcher::new().page(
        PAGE,
        r#"<div class="x" id="videoClosed"><p>This video was <b>deleted</b></p></div>"#,
    );
    let e = video(&f, PAGE).unwrap_err();
    assert!(
        matches!(
            e,
            Error::Extractor {
                extractor: "XHamster",
                ..
            }
        ),
        "{e:?}"
    );
    assert!(e.to_string().contains("This video was deleted"), "{e}");
}

#[test]
fn test_xhamster_pages_without_player_data_fail_cleanly() {
    for page in [
        "<html>nothing here</html>",
        "<script>window.initials = {\"other\": 1};</script>",
        "<script>window.initials = {\"videoModel\": {\"description\": \"no title\"}};</script>",
        "<script>window.initials = {broken json;</script>",
    ] {
        let f = MockFetcher::new().page(PAGE, page);
        assert!(
            matches!(video(&f, PAGE), Err(Error::Extractor { .. })),
            "{page}"
        );
    }
    // A model with a title but no usable source has nothing to download.
    let f = MockFetcher::new().page(
        PAGE,
        r#"<script>window.initials = {"videoModel": {"title": "T"}};</script>"#,
    );
    assert!(matches!(video(&f, PAGE), Err(Error::Extractor { .. })));
}

#[test]
fn test_xhamster_http_404_and_offline() {
    assert!(matches!(
        video(&MockFetcher::new(), PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), PAGE),
        Err(Error::Network(_))
    ));
}

#[test]
fn test_xhamster_embed_points_at_the_video_page() {
    let embed = "https://xhamster.com/xembed.php?video=1234567";
    let f = mock().page(
        embed,
        r#"<a href="https://xhamster.com/videos/synthetic-xhamster-test-video-1234567?x=1">watch</a>"#,
    );
    // The page URL the embed names is not the one mocked above: serve it too.
    let f = f.page(
        "https://xhamster.com/videos/synthetic-xhamster-test-video-1234567?x=1",
        &fixture("sites/xhamster/page.html"),
    );
    let i = video(&f, embed).unwrap();
    assert_eq!(i.extractor_key, "XHamster");
    assert_eq!(i.title, "Synthetic xHamster test video");
}

#[test]
fn test_xhamster_embed_falls_back_to_player_vars() {
    let embed = "https://xhamster.com/xembed.php?video=1234567";
    let f = mock()
        .page(
            embed,
            "<script>x = { vars: {\"shareUrl\": \"https://xhamster.com/videos/synthetic-xhamster-test-video-xh1234567\"},\n};</script>",
        );
    assert_eq!(video(&f, embed).unwrap().id, "xh1234567");
    let f = MockFetcher::new().page(embed, "<html>no link</html>");
    assert!(matches!(video(&f, embed), Err(Error::Extractor { .. })));
}

#[test]
#[ignore = "network"]
fn test_xhamster_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(
        &f,
        "https://xhamster.com/videos/my-verification-video-scottishmistress23-11937369",
    )
    .unwrap();
    assert_eq!(i.id, "11937369");
    assert!(i.formats.iter().any(|f| f.height == Some(720)));
}
