//! TikTok extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use serde_json::{json, Value};
use telluride::error::Error;
use telluride::extractor::tiktok::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const PAGE: &str = "https://www.tiktok.com/@tiktok/video/7106594312292453675";
const COOKIES: [&str; 2] = [
    "ttwid=1%7Cabc; Path=/; Domain=.tiktok.com",
    "tt_chain_token=xyz==; path=/",
];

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

/// The recorded page, answering with the cookies the real one set.
fn recorded() -> MockFetcher {
    let f = MockFetcher::new().page(
        PAGE,
        &fixture("sites/tiktok/video_7106594312292453675.html"),
    );
    COOKIES
        .iter()
        .fold(f, |f, line| f.with_header(PAGE, "set-cookie", line))
}

/// The recorded rehydration data, edited by `edit`, as a page.
fn edited(edit: impl FnOnce(&mut Value)) -> MockFetcher {
    let html = fixture("sites/tiktok/video_7106594312292453675.html");
    let start = html.find('{').unwrap();
    let end = html.rfind("</script>").unwrap();
    let mut data: Value = serde_json::from_str(&html[start..end]).unwrap();
    edit(&mut data["__DEFAULT_SCOPE__"]["webapp.video-detail"]);
    let page = format!(
        r#"<script id="__UNIVERSAL_DATA_FOR_REHYDRATION__" type="application/json">{data}</script>"#
    );
    MockFetcher::new().page(PAGE, &page)
}

fn err_of(f: &MockFetcher) -> String {
    video(f, PAGE).unwrap_err().to_string()
}

#[test]
fn test_tiktok_suitable_matrix() {
    for ok in [
        "https://www.tiktok.com/@tiktok/video/7106594312292453675",
        "https://www.tiktok.com/@user.name-1/video/7106594312292453675?lang=en",
        "https://www.tiktok.com/@/video/7106594312292453675",
        "https://www.tiktok.com/embed/7106594312292453675",
        "https://www.tiktok.com/share/video/7106594312292453675",
        "https://www.tiktokv.com/share/video/7106594312292453675",
        "http://www.tiktok.com/@a/video/1",
        "https://vm.tiktok.com/ZTR45GpSF/",
        "https://vt.tiktok.com/ZSe4FqkKd",
        "https://www.tiktok.com/t/ZTRC5xgJp",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.tiktok.com/",
        "https://www.tiktok.com/@tiktok",
        "https://www.tiktok.com/@tiktok/video/",
        "https://www.tiktok.com/@tiktok/video/abc",
        "https://www.tiktok.com/music/original-sound-123",
        "https://www.tiktok.com/tag/minecraft",
        "https://vm.tiktok.com/",
        "https://nottiktok.com/@a/video/1",
        "https://www.tiktok.com.evil.example/@a/video/1",
        "https://vm.tiktok.com.evil.example/ZTR45GpSF/",
        "ftp://www.tiktok.com/@a/video/1",
        "https://www.douyin.com/video/7106594312292453675",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_tiktok_extracts_metadata_and_formats_from_the_recorded_page() {
    let i = video(&recorded(), PAGE).unwrap();
    // FrostWire shows "Cloud:" + `extractor`: yt-dlp's IE_NAME exactly.
    assert_eq!(i.extractor, "TikTok");
    assert_eq!(i.extractor_key, "TikTok");
    assert_eq!(i.id, "7106594312292453675");
    assert_eq!(i.webpage_url, PAGE);
    assert_eq!(
        i.title,
        "how many frogs did you find? 🐸 check out tiktok’s #Minecraft community today! @Gorillo"
            .chars()
            .take(69)
            .collect::<String>()
            + "..."
    );
    assert!(i.description.as_deref().unwrap().ends_with("@Gorillo"));
    assert_eq!(i.uploader.as_deref(), Some("tiktok"));
    assert_eq!(i.upload_date.as_deref(), Some("20220607"));
    assert_eq!(i.duration, Some(24));
    assert_eq!(i.view_count, Some(598_700));
    assert!(i.thumbnail.as_deref().unwrap().starts_with("https://"));
    assert_eq!(i.ext, "mp4");
    // The media servers refuse requests without the page's cookies and referer.
    assert_eq!(
        i.http_headers.get("Referer").map(String::as_str),
        Some(PAGE)
    );
    assert_eq!(
        i.http_headers.get("Cookie").map(String::as_str),
        Some("ttwid=1%7Cabc; tt_chain_token=xyz==")
    );

    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    // Exactly yt-dlp's list and order for this post (recorded 2026-11-30 with
    // yt-dlp da452a56): the third URL of every stream is a www.tiktok.com page
    // and is dropped, and `play` repeats the 1071 kbit/s URL.
    assert_eq!(
        ids,
        [
            "audio",
            "download",
            "h264_540p_377700-0",
            "h264_540p_377700-1",
            "h264_540p_547575-0",
            "h264_540p_547575-1",
            "h264_540p_1071120-0",
            "h264_540p_1071120-1",
            "bytevc1_540p_555965-0",
            "bytevc1_540p_555965-1",
            "bytevc1_720p_640712-0",
            "bytevc1_720p_640712-1",
            "bytevc1_1080p_1094429-0",
            "bytevc1_1080p_1094429-1",
        ]
    );
    let by_id = |id: &str| i.formats.iter().find(|f| f.format_id == id).unwrap();
    let h264 = by_id("h264_540p_377700-0");
    // '540p' is really 576 wide, and 9:16 makes it 1024 tall
    assert_eq!((h264.width, h264.height), (Some(576), Some(1024)));
    assert_eq!(h264.vcodec, "h264");
    assert_eq!(h264.acodec, "aac");
    assert_eq!(h264.tbr, Some(377.0));
    assert_eq!(h264.filesize, Some(1_159_730));
    assert_eq!(h264.ext, "mp4");
    let hevc = by_id("bytevc1_1080p_1094429-0");
    assert_eq!(hevc.vcodec, "h265");
    assert_eq!((hevc.width, hevc.height), (Some(1080), Some(1920)));
    let dl = by_id("download");
    assert_eq!(dl.format_note.as_deref(), Some("watermarked"));
    let audio = by_id("audio");
    // yt-dlp names the codec after the extension unless it is m4a
    assert_eq!(
        (audio.vcodec.as_str(), audio.acodec.as_str()),
        ("none", "mp4")
    );
    assert_eq!(audio.ext, "mp4");
    // best last; the watermarked copy ranks below every clean video
    let best = i.formats.last().unwrap();
    assert_eq!(best.format_id, "bytevc1_1080p_1094429-1");
    let pos = |id: &str| ids.iter().position(|x| *x == id).unwrap();
    assert!(pos("download") < pos("h264_540p_377700-0"));
    assert!(pos("audio") < pos("download"));
    // no URL repeats
    let mut urls: Vec<&str> = i.formats.iter().map(|f| f.url.as_str()).collect();
    urls.sort_unstable();
    urls.dedup();
    assert_eq!(urls.len(), i.formats.len());
}

#[test]
fn test_tiktok_embed_and_user_less_urls_fetch_the_canonical_page() {
    for url in [
        "https://www.tiktok.com/embed/7106594312292453675",
        "https://www.tiktok.com/share/video/7106594312292453675",
        "https://www.tiktok.com/@/video/7106594312292453675",
    ] {
        let f = MockFetcher::new().page(
            "https://www.tiktok.com/@_/video/7106594312292453675",
            &fixture("sites/tiktok/video_7106594312292453675.html"),
        );
        let i = video(&f, url).unwrap();
        assert_eq!(i.id, "7106594312292453675", "{url}");
        assert_eq!(
            f.requested(),
            ["https://www.tiktok.com/@_/video/7106594312292453675"]
        );
    }
}

#[test]
fn test_tiktok_short_links_follow_the_redirect() {
    for short in [
        "https://vm.tiktok.com/ZTR45GpSF/",
        "https://vt.tiktok.com/ZSe4FqkKd",
        "https://www.tiktok.com/t/ZTRC5xgJp",
    ] {
        let f = recorded().redirect(short, PAGE);
        let i = video(&f, short).unwrap();
        assert_eq!(i.id, "7106594312292453675", "{short}");
        assert_eq!(i.extractor, "TikTok");
    }
}

#[test]
fn test_tiktok_short_link_that_does_not_leave_is_unsupported() {
    let f = MockFetcher::new().page("https://vm.tiktok.com/ZTR45GpSF/", "<html></html>");
    assert!(matches!(
        video(&f, "https://vm.tiktok.com/ZTR45GpSF/"),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn test_tiktok_login_wall_and_missing_data() {
    let f = MockFetcher::new()
        .page(
            "https://www.tiktok.com/login?redirect_url=x",
            "<html></html>",
        )
        .redirect(PAGE, "https://www.tiktok.com/login?redirect_url=x");
    assert!(err_of(&f).contains("TikTok is requiring login for access to this content"));
    let f = MockFetcher::new().page(PAGE, "<html><body>captcha</body></html>");
    assert!(err_of(&f).contains("Unable to extract universal data for rehydration"));
    let f = MockFetcher::new().page(
        PAGE,
        r#"<script id="__UNIVERSAL_DATA_FOR_REHYDRATION__" type="application/json">{"__DEFAULT_SCOPE__":{}}</script>"#,
    );
    assert!(err_of(&f).contains("Unable to extract universal data for rehydration"));
    let f = MockFetcher::new().page(
        PAGE,
        r#"<script id="__UNIVERSAL_DATA_FOR_REHYDRATION__" type="application/json">{"__DEFAULT_SCOPE__":{"webapp.other":{}}}</script>"#,
    );
    assert!(err_of(&f).contains("Video not available, status code 0"));
}

#[test]
fn test_tiktok_status_codes_have_their_own_messages() {
    for (status, needle) in [
        (10216, "You do not have permission to view this post"),
        (10222, "You do not have permission to view this post"),
        (10204, "Your IP address is blocked from accessing this post"),
        (10101, "Video not available, status code 10101"),
    ] {
        let f = edited(|d| {
            d["statusCode"] = json!(status);
            d["itemInfo"] = json!({});
        });
        assert!(err_of(&f).contains(needle), "{status}");
    }
}

#[test]
fn test_tiktok_classified_content_asks_for_login() {
    let f = edited(|d| {
        d["itemInfo"]["itemStruct"]["video"] = json!({});
        d["itemInfo"]["itemStruct"]["isContentClassified"] = json!(true);
    });
    assert!(err_of(&f).contains("This post may not be comfortable for some audiences"));
}

#[test]
fn test_tiktok_unplayable_and_broken_formats_are_handled_like_yt_dlp() {
    let f = edited(|d| {
        let v = &mut d["itemInfo"]["itemStruct"]["video"];
        let first = v["bitrateInfo"][0].clone();
        let mut vvc = first.clone();
        vvc["PlayAddr"]["UrlKey"] = json!("v1_bytevc2_1080p_5000000");
        vvc["PlayAddr"]["UrlList"] = json!(["https://cdn.example/vvc.mp4"]);
        let mut hvc1 = first.clone();
        hvc1["PlayAddr"]["UrlKey"] = json!("v1_bytevc1_720p_900000");
        hvc1["PlayAddr"]["UrlList"] = json!(["https://cdn.example/x/media-video-hvc1/"]);
        let mut broken = first;
        broken["PlayAddr"]["UrlKey"] = json!("v1_h264_360p_100000");
        broken["PlayAddr"]["UrlList"] = json!(["https://www.tiktok.com/not-media"]);
        let list = v["bitrateInfo"].as_array_mut().unwrap();
        list.extend([vvc, hvc1, broken]);
    });
    let i = video(&f, PAGE).unwrap();
    let vvc = i
        .formats
        .iter()
        .find(|x| x.format_id == "bytevc2_1080p_5000000")
        .unwrap();
    assert_eq!(vvc.format_note.as_deref(), Some("UNPLAYABLE"));
    assert_eq!(
        i.formats.first().map(|x| x.format_id.as_str()),
        Some("audio")
    );
    let pos = |id: &str| i.formats.iter().position(|x| x.format_id == id).unwrap();
    assert!(
        pos("bytevc2_1080p_5000000") < pos("h264_540p_377700-0"),
        "unplayable ranks last"
    );
    let hvc1 = i
        .formats
        .iter()
        .find(|x| x.format_id == "bytevc1_720p_900000")
        .unwrap();
    assert_eq!(hvc1.acodec, "none", "hvc1 video-only streams");
    assert!(i
        .formats
        .iter()
        .all(|x| !x.url.starts_with("https://www.tiktok.com/")));
}

#[test]
fn test_tiktok_malformed_pages_are_errors_not_panics() {
    for body in [
        "",
        "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\">",
        "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\">{</script>",
        "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\">null</script>",
        "<script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\">[1,2]</script>",
    ] {
        let f = MockFetcher::new().page(PAGE, body);
        assert!(video(&f, PAGE).is_err(), "{body}");
    }
    assert!(matches!(
        video(&MockFetcher::offline(), PAGE),
        Err(Error::Network(_))
    ));
    assert!(matches!(
        video(&MockFetcher::new(), PAGE),
        Err(Error::Http { status: 404, .. })
    ));
}

/// A post that offers no stream at all fails like every extractor does.
#[test]
fn test_tiktok_page_without_streams_is_an_error() {
    let f = edited(|d| {
        d["itemInfo"]["itemStruct"]["video"] = json!({"height": 1024, "width": 576});
        d["itemInfo"]["itemStruct"]["music"] = json!({});
    });
    assert!(err_of(&f).contains("No video formats found"));
}

/// Live: a public video from TikTok's own account.
#[test]
#[ignore = "network"]
fn test_tiktok_live_public_video() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, PAGE).unwrap();
    assert_eq!(i.id, "7106594312292453675");
    assert!(i.formats.iter().any(|x| x.height.is_some()));
    assert!(i.http_headers.contains_key("Cookie"));
}
