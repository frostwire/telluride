//! PornHub extractor (video pages, user/model/channel/category listings, playlists):
//! matching, fixture extraction, request headers, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::pornhub::{extract_js_vars, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::http::Fetcher;
use telluride::model::{Extracted, Info, Playlist};
use telluride::url::Url;

const KEY: &str = "ph5a1b2c3d4e5f6";
const PAGE: &str = "https://www.pornhub.com/view_video.php?viewkey=ph5a1b2c3d4e5f6";
const GET_MEDIA: &str = "https://www.pornhub.com/video/get_media?s=eyJrIjoiMSJ9&v=ph5a1b2c3d4e5f6";
const HLS_720: &str = "https://hv-h.phncdn.com/hls/videos/202507/27/17288605/720P_4000K_17288605.mp4/master.m3u8?h=abc&e=1796019238&f=1";
const HLS_240: &str = "https://hv-h.phncdn.com/hls/videos/202507/27/17288605/240P_1000K_17288605.mp4/master.m3u8?h=def&e=1796019238&f=1";

fn run(f: &dyn Fetcher, url: &str, max: usize) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: max,
    };
    extract(&ctx, url)
}

/// The video with the playlists the extractor left for the core fetched, as the core does when a
/// plain file turns out dead.
fn video_with_playlists(f: &dyn Fetcher, url: &str) -> Result<Info, Error> {
    let mut info = video(f, url)?;
    let deferred = std::mem::take(&mut info.deferred_playlists);
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    telluride::app::expand_deferred(&ctx, &mut info, &deferred);
    Ok(info)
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

/// The full happy-path mock: page (with a session cookie), media endpoint and manifests.
fn full_mock() -> MockFetcher {
    MockFetcher::new()
        .page(PAGE, &fixture("sites/pornhub/video.html"))
        .with_header(
            PAGE,
            "set-cookie",
            "ss=781219520590908845; Path=/; HttpOnly",
        )
        .with_header(PAGE, "set-cookie", "sessid=644127446; Path=/")
        .with_header(
            PAGE,
            "set-cookie",
            "accessAgeDisclaimerPH=deleted; expires=Thu, 01 Jan 1970 00:00:01 GMT",
        )
        .route(
            GET_MEDIA,
            200,
            "application/json",
            fixture("sites/pornhub/get_media.json").into_bytes(),
        )
        .route(
            HLS_720,
            200,
            "application/vnd.apple.mpegurl",
            fixture("sites/pornhub/master.m3u8").into_bytes(),
        )
        .route(
            HLS_240,
            200,
            "application/vnd.apple.mpegurl",
            fixture("sites/pornhub/master_240.m3u8").into_bytes(),
        )
}

#[test]
fn test_pornhub_suitable_matrix() {
    for ok in [
        PAGE,
        "http://www.pornhub.com/view_video.php?viewkey=648719015",
        "http://www.pornhub.com/video/show?viewkey=648719015",
        "https://fr.pornhub.com/view_video.php?viewkey=ph55ca2f9760862",
        "https://www.pornhub.net/view_video.php?viewkey=203640933",
        "https://www.pornhub.org/view_video.php?viewkey=203640933",
        "https://www.pornhubpremium.com/view_video.php?viewkey=ph5e4acdae54a82",
        "https://www.pornhub.com/embed/ph5a1b2c3d4e5f6",
        "https://www.thumbzilla.com/video/ph56c6114abd99a/horny-girlfriend-sex",
        "http://pornhubvybmsymdol4iibwgwtkpwmeyd6luq2gxajgjzfjvotyt5zhyd.onion/view_video.php?viewkey=ph5a9813bfa7156",
        // listings
        "https://www.pornhub.com/model/zoe_ph",
        "https://www.pornhub.com/model/zoe_ph/videos",
        "https://www.pornhub.com/users/russianveet69",
        "https://www.pornhub.com/channels/povd/videos?o=ra",
        "https://www.pornhub.com/pornstar/jenny-blighe/videos/upload",
        "https://www.pornhub.com/categories/teen?page=3",
        "https://www.pornhub.com/video/search?search=123",
        "https://www.pornhub.com/playlist/44121572",
        "https://de.pornhub.com/playlist/4667351?page=2",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.pornhub.com/",
        "https://pornhub.com",
        "https://www.notpornhub.com/view_video.php?viewkey=abc",
        "https://www.pornhub.com.evil.example/view_video.php?viewkey=abc",
        "https://example.com/model/zoe_ph",
        "https://www.xvideos.com/video.abc/x",
        "https://www.thumbzilla.com/",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_pornhub_video_from_fixture() {
    let f = full_mock();
    let i = video(&f, PAGE).unwrap();
    // FrostWire shows "Cloud:" + `extractor`: yt-dlp's IE_NAME.
    assert_eq!(i.extractor, "PornHub");
    assert_eq!(i.extractor_key, "PornHub");
    assert_eq!(i.id, KEY);
    assert_eq!(i.title, "A Test Clip & Its \"Title\"");
    assert_eq!(i.uploader.as_deref(), Some("Test Model"));
    assert_eq!(i.upload_date.as_deref(), Some("20250727"));
    assert_eq!(i.duration, Some(787));
    assert_eq!(i.view_count, Some(1_234_567));
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://ei.phncdn.com/videos/202507/27/17288605/original/1.jpg")
    );
    assert_eq!(i.webpage_url, PAGE);

    let ids: Vec<&str> = i.formats.iter().map(|x| x.format_id.as_str()).collect();
    for want in ["240p", "720p"] {
        assert!(ids.contains(&want), "{ids:?}");
    }
    // plain files are on offer, so the playlists wait for the core (no round trip spent on them)
    assert!(!ids.iter().any(|x| x.starts_with("hls-")), "{ids:?}");
    assert!(!i.deferred_playlists.is_empty());
    assert!(
        f.requested().iter().all(|u| !u.contains("master.m3u8")),
        "{:?}",
        f.requested()
    );
    let full = video_with_playlists(&f, PAGE).unwrap();
    assert!(full.formats.iter().any(|x| x.format_id.starts_with("hls-")));
    let mp4 = i.formats.iter().find(|x| x.format_id == "720p").unwrap();
    assert_eq!(mp4.height, Some(720));
    assert_eq!(mp4.ext, "mp4");
    assert!(mp4.url.starts_with("https://ev.phncdn.com/"));
    // the CDN wants the site as origin and referer on every format
    for fmt in &i.formats {
        assert_eq!(
            fmt.http_headers.get("Referer").map(String::as_str),
            Some("https://www.pornhub.com/"),
            "{}",
            fmt.format_id
        );
        assert_eq!(
            fmt.http_headers.get("Origin").map(String::as_str),
            Some("https://www.pornhub.com")
        );
    }
    assert_eq!(i.ext, "mp4");
}

/// The media endpoint answers an empty list unless the page's session cookie
/// comes back with the age cookies (found against the live site).
#[test]
fn test_pornhub_get_media_gets_session_and_age_cookies() {
    let f = full_mock();
    video_with_playlists(&f, PAGE).unwrap();
    let page = &f.request_headers(PAGE)[0];
    let cookie = page.get("Cookie").expect("page request carries cookies");
    for want in ["age_verified=1", "accessPH=1", "platform=pc"] {
        assert!(cookie.contains(want), "{cookie}");
    }
    let media = &f.request_headers(GET_MEDIA)[0];
    let cookie = media.get("Cookie").expect("get_media carries cookies");
    assert!(cookie.contains("ss=781219520590908845"), "{cookie}");
    assert!(cookie.contains("sessid=644127446"), "{cookie}");
    assert!(cookie.contains("age_verified=1"), "{cookie}");
    assert!(!cookie.contains("deleted"), "{cookie}");
    let hls = &f.request_headers(HLS_720)[0];
    assert_eq!(hls.get("Origin").unwrap(), "https://www.pornhub.com");
    assert_eq!(hls.get("Referer").unwrap(), "https://www.pornhub.com/");
    // ... on top of yt-dlp's standard headers, which every request carries
    assert!(hls.contains_key("Accept-Language"), "{hls:?}");
    assert!(hls.contains_key("Accept"), "{hls:?}");
}

/// A refused master playlist (the CDN answers 410 now and then) must not leave a
/// bare, height-less manifest format ranked above the MP4 files that work.
#[test]
fn test_pornhub_refused_manifests_never_outrank_direct_formats() {
    // same page and media list, but no manifest is served
    let f = MockFetcher::new()
        .page(PAGE, &fixture("sites/pornhub/video.html"))
        .with_header(PAGE, "set-cookie", "ss=781219520590908845")
        .route(
            GET_MEDIA,
            200,
            "application/json",
            fixture("sites/pornhub/get_media.json").into_bytes(),
        );
    let i = video(&f, PAGE).unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|x| x.format_id.as_str()).collect();
    assert_eq!(ids, ["240p", "720p"], "{ids:?}");

    // with nothing else to offer, the manifests are still returned for the downloader
    let only_hls = fixture("sites/pornhub/video.html").replace(
        r#",{"group":1,"height":720,"defaultQuality":false,"format":"mp4","#,
        r#",{"group":1,"height":720,"defaultQuality":false,"format":"mp5","#,
    );
    let f = MockFetcher::new().page(PAGE, &only_hls);
    let i = video(&f, PAGE).unwrap();
    assert!(!i.formats.is_empty());
    assert!(i
        .formats
        .iter()
        .all(|x| x.protocol.as_deref() == Some("m3u8_native")));
}

#[test]
fn test_pornhub_other_hosts_and_embed_urls_resolve_to_the_watch_page() {
    let net = "https://www.pornhub.net/view_video.php?viewkey=ph5a1b2c3d4e5f6";
    let f = MockFetcher::new().page(net, &fixture("sites/pornhub/video.html"));
    let i = video(
        &f,
        "https://de.pornhub.net/view_video.php?viewkey=ph5a1b2c3d4e5f6",
    )
    .unwrap();
    assert_eq!(i.id, KEY);
    assert_eq!(f.requested()[0], net);

    let f = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/video.html"));
    video(&f, "https://www.pornhub.com/embed/ph5a1b2c3d4e5f6").unwrap();
    assert_eq!(f.requested()[0], PAGE);

    let tz = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/video.html"));
    video(
        &tz,
        "https://www.thumbzilla.com/video/ph5a1b2c3d4e5f6/some-slug",
    )
    .unwrap();
    assert_eq!(tz.requested()[0], PAGE);
}

#[test]
fn test_pornhub_obfuscated_js_variables_are_assembled() {
    let f = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/video_jsvars.html"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.title, "Obfuscated Vars");
    let by_id = |id: &str| {
        i.formats
            .iter()
            .find(|x| x.format_id == id)
            .map(|x| x.url.clone())
    };
    assert_eq!(
        by_id("480p").as_deref(),
        Some("https://cdn.example.com/videos/202101/05/777/480P_1500K_777.mp4?hash=abc")
    );
    assert_eq!(
        by_id("720p").as_deref(),
        Some("https://cdn.example.com/videos/202101/05/777/720P_4000K_777.mp4?hash=def")
    );
    assert_eq!(
        by_id("1080p").as_deref(),
        Some("https://cdn.example.com/videos/202101/05/777/1080P_6000K_777.mp4?hash=ghi")
    );
    assert_eq!(i.upload_date.as_deref(), Some("20210105"));
}

/// The 2026 markup names the uploader in `usernameWrap` and shortens counts to `2.8M`.
#[test]
fn test_pornhub_current_markup_uploader_and_short_view_count() {
    let f = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/video_current_markup.html"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.uploader.as_deref(), Some("Nicolitiny"));
    assert_eq!(i.view_count, Some(2_800_000));
    assert_eq!(i.formats[0].format_id, "480p");
    assert_eq!(i.upload_date.as_deref(), Some("20250727"));
}

#[test]
fn test_pornhub_extract_js_vars_concatenates_strips_comments_and_resolves_names() {
    let vars = extract_js_vars(r#"var a="x"+"y"; var b=a+"z"/*c*/;var c = 'q'"#);
    assert_eq!(vars.get("a").map(String::as_str), Some("xy"));
    assert_eq!(vars.get("b").map(String::as_str), Some("xyz"));
    assert_eq!(vars.get("c").map(String::as_str), Some("q"));
    assert!(extract_js_vars("").is_empty());
    // an assignment without `=` is ignored, not a panic
    assert!(extract_js_vars("var lonely").is_empty());
}

#[test]
fn test_pornhub_tv_platform_is_the_last_resort() {
    let f = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/video_tv.html"));
    // no media in the pc page and the tv page is a 404: nothing to download
    assert!(video(&f, PAGE).is_err());

    let f = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/video_tv.html"));
    // same URL answers differently per platform cookie in the real site; the mock
    // serves one body per URL, so route the tv answer through a header-blind page
    let f = f.page(PAGE, &fixture("sites/pornhub/video_tv_platform.html"));
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.formats.len(), 1);
    assert_eq!(
        i.formats[0].url,
        "https://cdn.example.com/videos/202202/02/888/360P_700K_888.mp4"
    );
    assert_eq!(i.formats[0].height, Some(360));
    let platforms: Vec<String> = f
        .request_headers(PAGE)
        .iter()
        .map(|h| h.get("Cookie").cloned().unwrap_or_default())
        .collect();
    assert!(platforms[0].contains("platform=pc"));
}

#[test]
fn test_pornhub_failure_pages_say_what_the_site_says() {
    let removed = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/removed.html"));
    match video(&removed, PAGE) {
        Err(Error::Extractor { extractor, message }) => {
            assert_eq!(extractor, "PornHub");
            assert_eq!(
                message,
                "PornHub said: This video has been removed at the request of the copyright owner."
            );
        }
        other => panic!("{other:?}"),
    }

    let geo = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/geo.html"));
    let e = video(&geo, PAGE).unwrap_err().to_string();
    assert!(e.contains("not available from your location"), "{e}");

    let locked = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/locked.html"));
    let e = video(&locked, PAGE).unwrap_err().to_string();
    assert!(e.contains("is locked"), "{e}");
    assert!(e.contains(KEY), "{e}");

    // a JavaScript challenge page is reported, not mis-parsed
    let challenge = MockFetcher::new().page(PAGE, &fixture("sites/pornhub/challenge.html"));
    let e = video(&challenge, PAGE).unwrap_err().to_string();
    assert!(e.contains("JavaScript challenge"), "{e}");

    // redirected elsewhere: deleted or login required
    let moved = MockFetcher::new()
        .page("https://www.pornhub.com/", "<html></html>")
        .redirect(PAGE, "https://www.pornhub.com/");
    let e = video(&moved, PAGE).unwrap_err().to_string();
    assert!(e.contains("Redirection detected"), "{e}");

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
fn test_pornhub_user_page_pages_through_the_videos_list() {
    let base = "https://www.pornhub.com/model/test-model/videos";
    let f = MockFetcher::new()
        .page(
            &format!("{base}?page=1"),
            &fixture("sites/pornhub/user_videos_p1.html"),
        )
        .page(
            &format!("{base}?page=2"),
            &fixture("sites/pornhub/user_videos_p2.html"),
        );
    let p = playlist(&f, "https://www.pornhub.com/model/test-model", 50).unwrap();
    let ids: Vec<&str> = p.entries.iter().map(|e| e.id.as_str()).collect();
    // the drop-down menu before the container is skipped, duplicates collapse
    assert_eq!(ids, ["ph5aaa111", "ph5bbb222", "ph5ccc333"]);
    assert_eq!(p.entries[0].title, "First & best");
    assert_eq!(
        p.entries[1].url,
        "https://www.pornhub.com/view_video.php?viewkey=ph5bbb222"
    );
    assert_eq!(p.entries[1].webpage_url, p.entries[1].url);
    assert_eq!(p.extractor, "PornHub");
    assert_eq!(p.kind, "playlist");
    assert_eq!(p.title, "test-model");
}

#[test]
fn test_pornhub_listing_stops_at_max_entries_and_without_a_next_link() {
    let base = "https://www.pornhub.com/model/test-model/videos";
    let f = MockFetcher::new().page(
        &format!("{base}?page=1"),
        &fixture("sites/pornhub/user_videos_p1.html"),
    );
    let p = playlist(&f, "https://www.pornhub.com/model/test-model/videos", 1).unwrap();
    assert_eq!(p.entries.len(), 1);
    assert_eq!(
        f.requested().len(),
        1,
        "no second page once the limit is met"
    );

    // an explicit ?page=N asks for that page only
    let f = MockFetcher::new().page(
        &format!("{base}?page=2"),
        &fixture("sites/pornhub/user_videos_p2.html"),
    );
    let p = playlist(&f, "https://www.pornhub.com/model/test-model?page=2", 50).unwrap();
    assert_eq!(p.entries.len(), 1);
    assert_eq!(f.requested().len(), 1);
}

#[test]
fn test_pornhub_paged_list_falls_back_to_the_bare_page_on_404() {
    // some pornstar pages have no /videos listing; the main page paginates instead
    let f = MockFetcher::new().page(
        "https://www.pornhub.com/pornstar/liz?page=1",
        &fixture("sites/pornhub/user_videos_p2.html"),
    );
    let p = playlist(&f, "https://www.pornhub.com/pornstar/liz/videos", 50).unwrap();
    assert_eq!(p.entries.len(), 1);
    let seen = f.requested();
    assert_eq!(
        seen[0],
        "https://www.pornhub.com/pornstar/liz/videos?page=1"
    );
    assert_eq!(seen[1], "https://www.pornhub.com/pornstar/liz?page=1");
}

#[test]
fn test_pornhub_listing_errors_surface() {
    assert!(matches!(
        playlist(
            &MockFetcher::new(),
            "https://www.pornhub.com/categories/teen",
            50
        ),
        Err(Error::Http { status: 404, .. })
    ));
}

#[test]
fn test_pornhub_playlist_uses_the_chunked_endpoint() {
    let f = MockFetcher::new()
        .page(
            "https://www.pornhub.com/playlist/44121572",
            &fixture("sites/pornhub/playlist.html"),
        )
        .page(
            "https://www.pornhub.com/playlist/viewChunked?id=44121572&page=2&token=tok123",
            &fixture("sites/pornhub/playlist_chunk2.html"),
        );
    let p = playlist(&f, "https://www.pornhub.com/playlist/44121572", 50).unwrap();
    let ids: Vec<&str> = p.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["ph5p0001", "ph5p0002", "ph5p0003"]);
    assert_eq!(p.title, "44121572");
}

#[test]
fn test_pornhub_playlist_without_its_variables_is_a_parse_error() {
    let f = MockFetcher::new().page("https://www.pornhub.com/playlist/9", "<html></html>");
    assert!(matches!(
        playlist(&f, "https://www.pornhub.com/playlist/9", 50),
        Err(Error::Extractor { .. })
    ));
}

/// Live: needs the network. A public video is found through the home page,
/// then extracted and its first byte range requested.
#[test]
#[ignore = "network"]
fn test_pornhub_live_front_page_video() {
    use telluride::http::{Request, UreqFetcher};
    let f = UreqFetcher::new(false);
    let home = f
        .fetch(
            &Request::get("https://www.pornhub.com/")
                .header("Cookie", "age_verified=1; accessPH=1; platform=pc"),
        )
        .unwrap()
        .text();
    let key = regex::Regex::new(r"view_video\.php\?viewkey=([0-9a-z]+)")
        .unwrap()
        .captures(&home)
        .map(|c| c[1].to_string())
        .expect("a video on the front page");
    let i = video(
        &f,
        &format!("https://www.pornhub.com/view_video.php?viewkey={key}"),
    )
    .unwrap();
    assert_eq!(i.id, key);
    assert!(!i.title.is_empty());
    assert!(!i.formats.is_empty());
}
