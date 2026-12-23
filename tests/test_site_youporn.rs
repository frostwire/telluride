//! YouPorn extractor (videos and the category/channel/collection/tag/pornstar
//! listings): matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::youporn::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::http::Fetcher;
use telluride::model::{Extracted, Info, Playlist};
use telluride::url::Url;

const MP4_A: &str = "https://cdn.example.com/videos/201012/17/505835/720P_1500K_505835.mp4?x=1";
const MP4_B: &str = "https://cdn.example.com/videos/201012/17/505835/vl_240p_240k_505835/Name.mp4";
const PAGE: &str = "https://www.youporn.com/watch/505835";
const HLS_LIST: &str = "https://www.youporn.com/media/hls/?s=aaa";
const MP4_LIST: &str = "https://www.youporn.com/media/mp4/?s=bbb";
const HLS_1080: &str = "https://cdn.example.com/hls/1080/master.m3u8?t=1";
const HLS_720: &str = "https://cdn.example.com/hls/720/master.m3u8?t=1";

fn run(f: &dyn Fetcher, url: &str, max: usize) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: max,
    };
    extract(&ctx, url)
}

fn video(f: &dyn Fetcher, url: &str) -> Result<Info, Error> {
    match run(f, url, 50)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn playlist(f: &dyn Fetcher, url: &str, max: usize) -> Result<Playlist, Error> {
    match run(f, url, max)? {
        Extracted::Playlist(p) => Ok(p),
        Extracted::Video(_) => panic!("unexpected video"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

fn bytes(name: &str) -> Vec<u8> {
    fixture(name).into_bytes()
}

fn full_mock(page_html: &str) -> MockFetcher {
    MockFetcher::new()
        .route(MP4_A, 206, "video/mp4", vec![0])
        .route(MP4_B, 206, "video/mp4", vec![0])
        .page(PAGE, page_html)
        .route(
            HLS_LIST,
            200,
            "application/json",
            bytes("sites/youporn/hls_list.json"),
        )
        .route(
            MP4_LIST,
            200,
            "application/json",
            bytes("sites/youporn/mp4_list.json"),
        )
        .route(
            HLS_1080,
            200,
            "application/vnd.apple.mpegurl",
            bytes("sites/youporn/master.m3u8"),
        )
        .route(
            HLS_720,
            200,
            "application/vnd.apple.mpegurl",
            bytes("sites/youporn/master.m3u8"),
        )
}

#[test]
fn test_youporn_suitable_matrix() {
    for ok in [
        "http://www.youporn.com/watch/505835/sex-ed-is-it-safe-to-masturbate-daily/",
        "https://youporn.com/watch/505835",
        "https://www.youporn.com/embed/505835/some-slug/",
        "https://www.youporn.com/watch/505835?x=1",
        // listings
        "https://www.youporn.com/category/popular-with-women/popular/",
        "https://www.youporn.com/category/popular-with-women/duration/?min_minutes=10",
        "https://www.youporn.com/category/popular-with-women",
        "https://www.youporn.com/channel/x-feeds/",
        "https://www.youporn.com/channel/x-feeds/duration?page=1",
        "https://www.youporn.com/collections/videos/33044251/time?page=1",
        "https://www.youporn.com/porntags/austrian/duration/?min_minutes=10",
        "https://www.youporn.com/pornstar/daynia/?page=1",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.youporn.com/",
        "https://www.youporn.com/watch/",
        "https://www.youporn.com/watch/abc",
        "https://www.youporn.com/category/",
        "https://www.youporn.com/channel/x-feeds/bogus-sort",
        "https://www.notyouporn.com/watch/505835",
        "https://www.youporn.com.evil.example/watch/505835",
        "https://example.com/watch/505835",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

/// LD+JSON values win over scraped ones, as in yt-dlp's `merge_dicts(data, {...})`.
#[test]
fn test_youporn_video_from_fixture() {
    let f = full_mock(&fixture("sites/youporn/video.html"));
    let i = video(&f, "https://www.youporn.com/embed/505835/some-slug/").unwrap();
    assert_eq!(i.extractor, "YouPorn");
    assert_eq!(i.extractor_key, "YouPorn");
    assert_eq!(i.id, "505835");
    assert_eq!(i.title, "LD name");
    assert_eq!(i.description.as_deref(), Some("LD description"));
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://fi1.ypncdn.com/ld.jpg")
    );
    assert_eq!(i.upload_date.as_deref(), Some("20201217"));
    assert_eq!(i.duration, Some(300));
    assert_eq!(i.uploader.as_deref(), Some("Someone Special"));
    assert_eq!(i.view_count, Some(1200));
    assert_eq!(i.ext, "mp4");
    let age = &f.request_headers(PAGE)[0];
    assert!(
        age.get("Cookie").unwrap().contains("age_verified=1"),
        "{age:?}"
    );

    let ids: Vec<&str> = i.formats.iter().map(|x| x.format_id.as_str()).collect();
    assert!(ids.contains(&"720p-1500k"), "{ids:?}");
    assert!(ids.contains(&"240p-240k"), "{ids:?}");
    assert!(ids.iter().any(|x| x.starts_with("hls-")), "{ids:?}");
    let mp4 = i
        .formats
        .iter()
        .find(|x| x.format_id == "720p-1500k")
        .unwrap();
    assert_eq!(mp4.height, Some(720));
    assert_eq!(mp4.tbr, Some(1500.0));
    assert_eq!(mp4.filesize, Some(123_456));
    let low = i
        .formats
        .iter()
        .find(|x| x.format_id == "240p-240k")
        .unwrap();
    assert_eq!(
        low.height,
        Some(240),
        "height comes from the URL when quality is empty"
    );
    // the single-resolution playlist (defaultQuality true) is skipped when real masters exist
    assert!(!f.requested().iter().any(|u| u.contains("/hls/single/")));
}

#[test]
fn test_youporn_scraped_fields_without_ld_json_and_seo_description_removed() {
    let page = fixture("sites/youporn/video.html");
    let no_ld: String = page
        .lines()
        .filter(|l| !l.contains("application/ld+json"))
        .collect::<Vec<_>>()
        .join("\n");
    let i = video(&full_mock(&no_ld), PAGE).unwrap();
    assert_eq!(i.title, "Sample & Title");
    assert_eq!(i.description.as_deref(), Some("A short description"));
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://fi1.ypncdn.com/poster.jpg")
    );
    assert_eq!(i.upload_date.as_deref(), Some("20201217"));

    // current pages show the views in a feature-actionViews block
    let current = no_ld.replace(
        r#"<div data-value="1.2K" class="infoBox"><label>Views:</label></div>"#,
        r#"<div class="feature-action feature-actionViews"><i></i> <span class="infoValue tm_infoValue">181K</span> <span class="infoViews">Views</span></div>"#,
    );
    let i = video(&full_mock(&current), PAGE).unwrap();
    assert_eq!(i.view_count, Some(181_000));

    // without a description element the og:description is "Watch <title> online ..." spam
    let spam = no_ld.replace(r#"<div id="description">A short description</div>"#, "");
    let spam = spam.replace(
        "OG Sample &amp; Title online on YouPorn",
        "Sample &amp; Title online on YouPorn",
    );
    let i = video(&full_mock(&spam), PAGE).unwrap();
    assert_eq!(i.description, None, "{:?}", i.description);
}

#[test]
fn test_youporn_a_failing_info_endpoint_leaves_the_other_formats() {
    let f = MockFetcher::new()
        .route(MP4_A, 206, "video/mp4", vec![0])
        .route(MP4_B, 206, "video/mp4", vec![0])
        .page(PAGE, &fixture("sites/youporn/video.html"))
        .route(
            MP4_LIST,
            200,
            "application/json",
            bytes("sites/youporn/mp4_list.json"),
        );
    let i = video(&f, PAGE).unwrap();
    assert!(i.formats.iter().all(|x| !x.format_id.starts_with("hls")));
    assert_eq!(i.formats.len(), 2);
}

/// Dead plain MP4 links are the core's business (`probe::check_info`): the extractor lists
/// them and makes no request for them.
#[test]
fn test_youporn_lists_plain_links_without_probing() {
    let f = full_mock(&fixture("sites/youporn/video.html"));
    let i = video(&f, PAGE).unwrap();
    assert!(i
        .formats
        .iter()
        .any(|x| x.protocol.as_deref() == Some("https")));
    assert!(!f.requested().iter().any(|u| u == MP4_A || u == MP4_B));
}

#[test]
fn test_youporn_failure_pages() {
    let gone = MockFetcher::new().page(PAGE, &fixture("sites/youporn/unavailable.html"));
    match video(&gone, PAGE) {
        Err(Error::Extractor { extractor, message }) => {
            assert_eq!(extractor, "YouPorn");
            assert_eq!(message, "YouPorn says: This video has been removed");
        }
        other => panic!("{other:?}"),
    }
    let bare = MockFetcher::new().page(PAGE, &fixture("sites/youporn/bare.html"));
    let e = video(&bare, PAGE).unwrap_err().to_string();
    assert!(e.contains("Video unavailable"), "{e}");

    assert!(matches!(
        video(&MockFetcher::new(), PAGE),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), PAGE),
        Err(Error::Network(_))
    ));
}

const CATEGORY: &str = "https://www.youporn.com/category/popular-with-women/popular/";

#[test]
fn test_youporn_category_follows_the_next_link() {
    let f = MockFetcher::new()
        .page(CATEGORY, &fixture("sites/youporn/list_p1.html"))
        .page(
            "https://www.youporn.com/category/popular-with-women/popular/?page=2",
            &fixture("sites/youporn/list_p2.html"),
        );
    let p = playlist(&f, CATEGORY, 50).unwrap();
    let ids: Vec<&str> = p.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["111", "222", "333"]);
    assert_eq!(p.entries[0].title, "First");
    assert_eq!(
        p.entries[0].url,
        "https://www.youporn.com/watch/111/first-video/"
    );
    assert_eq!(p.entries[0].webpage_url, p.entries[0].url);
    assert_eq!(p.title, "Category popular with women videos by popular");
    assert_eq!(p.extractor, "YouPorn");
}

/// The 2026 markup names the links `video-title-text` (upstream's `video-title`
/// no longer exists, so yt-dlp finds no entries and paginates forever), and a page
/// without entries ends the listing even when it still links a next page.
#[test]
fn test_youporn_current_listing_markup_and_empty_page_stop() {
    let f = MockFetcher::new()
        .page(CATEGORY, &fixture("sites/youporn/list_current.html"))
        .page(
            "https://www.youporn.com/category/popular-with-women/popular/?page=2",
            &fixture("sites/youporn/list_empty.html"),
        );
    let p = playlist(&f, CATEGORY, 50).unwrap();
    let got: Vec<(&str, &str)> = p
        .entries
        .iter()
        .map(|e| (e.id.as_str(), e.title.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("15586446", "Sample Clip One"),
            ("312761481", "Sample Clip Two")
        ]
    );
    assert_eq!(
        f.requested().len(),
        2,
        "stops at the first empty page: {:?}",
        f.requested()
    );
}

#[test]
fn test_youporn_listing_limits_and_explicit_page() {
    let f = MockFetcher::new().page(CATEGORY, &fixture("sites/youporn/list_p1.html"));
    let p = playlist(&f, CATEGORY, 1).unwrap();
    assert_eq!(p.entries.len(), 1);
    assert_eq!(
        f.requested().len(),
        1,
        "no second page once the limit is met"
    );

    // an explicit ?page= asks for that page only, and the filters are in the title
    let url = "https://www.youporn.com/category/popular-with-women/duration/?min_minutes=10&page=1";
    let f = MockFetcher::new().page(url, &fixture("sites/youporn/list_p1.html"));
    let p = playlist(&f, url, 50).unwrap();
    assert_eq!(p.entries.len(), 2);
    assert_eq!(f.requested().len(), 1);
    assert_eq!(
        p.title,
        "Category popular with women videos by duration (min_minutes=10,page=1)"
    );
}

#[test]
fn test_youporn_other_listing_types_get_their_own_titles() {
    for (url, title) in [
        (
            "https://www.youporn.com/channel/x-feeds/",
            "Channel x feeds videos",
        ),
        (
            "https://www.youporn.com/porntags/austrian/views",
            "Tag austrian videos by views",
        ),
        (
            "https://www.youporn.com/pornstar/daynia/",
            "Pornstar daynia videos",
        ),
        (
            "https://www.youporn.com/collections/videos/33044251/time",
            "Collection 33044251 videos by time",
        ),
    ] {
        let f = MockFetcher::new().page(url, &fixture("sites/youporn/list_p2.html"));
        let p = playlist(&f, url, 50).unwrap();
        assert_eq!(p.title, title, "{url}");
        assert_eq!(p.entries.len(), 1, "{url}");
    }
}

#[test]
fn test_youporn_listing_errors_surface_on_the_first_page() {
    assert!(matches!(
        playlist(&MockFetcher::new(), CATEGORY, 50),
        Err(Error::Http { status: 404, .. })
    ));
}

/// Live: a video linked from the home page is extracted.
#[test]
#[ignore = "network"]
fn test_youporn_live_front_page_video() {
    use telluride::http::{Request, UreqFetcher};
    let f = UreqFetcher::new(false);
    let home = f
        .fetch(&Request::get("https://www.youporn.com/").header("Cookie", "age_verified=1"))
        .unwrap()
        .text();
    let id = regex::Regex::new(r#"href="/watch/(\d+)/"#)
        .unwrap()
        .captures(&home)
        .map(|c| c[1].to_string())
        .expect("a video on the front page");
    let i = video(&f, &format!("https://www.youporn.com/watch/{id}")).unwrap();
    assert_eq!(i.id, id);
    assert!(!i.title.is_empty());
    assert!(!i.formats.is_empty());
}

/// The wall a CI runner was answered with (HTTP 200, player removed).
#[test]
fn test_youporn_area_wall_is_a_geo_error() {
    let walled = MockFetcher::new().page(PAGE, &fixture("sites/youporn/area_blocked.html"));
    let e = video(&walled, PAGE).unwrap_err().to_string();
    assert!(
        e.contains("505835: This video is not available from your location due to geo restriction"),
        "{e}"
    );
}
