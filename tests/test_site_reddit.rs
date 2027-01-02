//! Reddit extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::reddit::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info, Playlist};
use telluride::url::Url;

const POST: &str = "https://www.reddit.com/r/videos/comments/6rrwyj/.json";
const HLS_MASTER: &str = "https://v.redd.it/zv89llsvexdz/HLSPlaylist.m3u8?a=1&v=1&f=sd%2CsubsAll";
const HLS_DEFAULT: &str = "https://v.redd.it/zv89llsvexdz/HLSPlaylist.m3u8?f=hd%2CsubsAll";
const DASH_MPD: &str = "https://v.redd.it/zv89llsvexdz/DASHPlaylist.mpd?a=1&v=1";
const DASH_DEFAULT: &str = "https://v.redd.it/zv89llsvexdz/DASHPlaylist.mpd";

fn extracted(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract(&ctx, url)
}

fn video(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Info, Error> {
    match extracted(f, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn playlist(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Playlist, Error> {
    match extracted(f, url)? {
        Extracted::Playlist(p) => Ok(p),
        Extracted::Video(_) => panic!("unexpected video"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

/// Manifests recorded from v.redd.it, served under the URLs the extractor asks for.
fn media(f: MockFetcher, hls: &str, dash: &str) -> MockFetcher {
    f.page(hls, &fixture("sites/reddit/zv89llsvexdz_hls.m3u8"))
        .page(dash, &fixture("sites/reddit/zv89llsvexdz_dash.mpd"))
}

#[test]
fn test_reddit_suitable_matrix() {
    for ok in [
        "https://www.reddit.com/r/videos/comments/6rrwyj/that_small_heart_attack/",
        "https://reddit.com/r/videos/comments/6rrwyj",
        "https://old.reddit.com/r/MadeMeSmile/comments/6t7wi5/wait_for_it/",
        "https://nm.reddit.com/r/Cricket/comments/8idvby/lousy_cameraman/",
        "https://np.reddit.com/r/a/comments/abc/x/",
        "https://www.reddit.com/user/creepyt0es/comments/nip71r/i_plan_to_make/",
        "https://www.reddit.com/comments/124pp33",
        "https://www.redditmedia.com/r/serbia/comments/pu9wbx/ako/",
        "http://www.reddit.com/r/videos/comments/6rrwyj/",
        "https://v.redd.it/zv89llsvexdz",
        "https://v.redd.it/zv89llsvexdz/DASHPlaylist.mpd",
        "https://redd.it/6rrwyj",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.reddit.com/",
        "https://www.reddit.com/r/videos/",
        "https://www.reddit.com/r/videos/hot",
        "https://i.redd.it/abc123.jpg",
        "https://v.redd.it/",
        "https://redd.it/",
        "https://evilreddit.com/r/a/comments/abc/x/",
        "https://reddit.com.evil.example/r/a/comments/abc/x/",
        "https://a.b.reddit.com/r/a/comments/abc/x/",
        "ftp://www.reddit.com/r/a/comments/abc/x/",
        "https://youtube.com/watch?v=abc",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_reddit_hosted_video_has_fallback_hls_and_dash_formats() {
    let f = media(
        MockFetcher::new().page(POST, &fixture("sites/reddit/post_video.json")),
        HLS_MASTER,
        DASH_MPD,
    );
    let i = video(
        &f,
        "https://www.reddit.com/r/videos/comments/6rrwyj/that_small_heart_attack/",
    )
    .unwrap();
    // FrostWire shows "Cloud:" + `extractor`: yt-dlp's IE_NAME exactly.
    assert_eq!(i.extractor, "Reddit");
    assert_eq!(i.extractor_key, "Reddit");
    // yt-dlp: the id is the v.redd.it id, the post id is the display id.
    assert_eq!(i.id, "zv89llsvexdz");
    assert_eq!(i.title, "That small heart attack.");
    assert_eq!(i.uploader.as_deref(), Some("Antw87"));
    assert_eq!(i.upload_date.as_deref(), Some("20170805"));
    assert_eq!(i.duration, Some(12));
    assert!(i
        .thumbnail
        .as_deref()
        .is_some_and(|t| t.starts_with("https://external-preview.redd.it/abc.png")));
    assert!(
        !i.thumbnail.as_deref().unwrap().contains("&amp;"),
        "{:?}",
        i.thumbnail
    );
    let ids: Vec<&str> = i.formats.iter().map(|x| x.format_id.as_str()).collect();
    assert!(ids.contains(&"fallback"), "{ids:?}");
    assert!(ids.iter().any(|x| x.starts_with("hls-")), "{ids:?}");
    assert!(ids.iter().any(|x| x.starts_with("dash-")), "{ids:?}");
    let fb = i
        .formats
        .iter()
        .find(|x| x.format_id == "fallback")
        .unwrap();
    assert_eq!(
        fb.url,
        "https://v.redd.it/zv89llsvexdz/DASH_480.mp4?source=fallback"
    );
    assert_eq!(
        (fb.height, fb.width, fb.tbr),
        (Some(480), Some(264), Some(1200.0))
    );
    assert_eq!((fb.acodec.as_str(), fb.vcodec.as_str()), ("none", "h264"));
    assert_eq!(fb.ext, "mp4");
    assert_eq!(fb.format_note.as_deref(), Some("DASH video, mp4_dash"));
    assert!(i
        .formats
        .iter()
        .any(|x| x.protocol.as_deref() == Some("m3u8_native")));
    assert_eq!(i.ext, "mp4");
}

#[test]
fn test_reddit_default_manifest_urls_and_long_title_is_truncated() {
    let f = media(
        MockFetcher::new().page(
            POST,
            &fixture("sites/reddit/post_long_title_default_urls.json"),
        ),
        HLS_DEFAULT,
        DASH_DEFAULT,
    );
    let i = video(&f, "https://www.reddit.com/r/videos/comments/6rrwyj").unwrap();
    // yt-dlp truncate_string(left=72): 69 characters and "..."
    assert_eq!(
        i.title,
        "Heat index was 110 degrees so we offered him a cold drink. He went fo..."
    );
    assert_eq!(i.title.chars().count(), 72);
    assert!(i.formats.iter().any(|x| x.format_id.starts_with("hls-")));
}

#[test]
fn test_reddit_crosspost_uses_the_parent_video() {
    let f = media(
        MockFetcher::new().page(
            "https://www.reddit.com/r/dumbfuckers_club/comments/zjjw82/.json",
            &fixture("sites/reddit/post_crosspost.json"),
        ),
        HLS_MASTER,
        DASH_MPD,
    );
    let i = video(
        &f,
        "https://www.reddit.com/r/dumbfuckers_club/comments/zjjw82/cringe/",
    )
    .unwrap();
    assert_eq!(i.title, "Cringe");
    assert_eq!(i.id, "zv89llsvexdz");
    assert!(i.formats.iter().any(|x| x.format_id == "fallback"));
}

#[test]
fn test_reddit_text_post_with_embedded_videos_is_a_playlist() {
    let f = MockFetcher::new().page(
        "https://www.reddit.com/r/KamenRider/comments/wzqkxp/.json",
        &fixture("sites/reddit/post_text_two_videos.json"),
    );
    let p = playlist(
        &f,
        "https://www.reddit.com/r/KamenRider/comments/wzqkxp/finale/",
    )
    .unwrap();
    assert_eq!(p.extractor, "Reddit");
    assert_eq!(p.title, "[Finale] Discussion");
    // only the two RedditVideo items with a manifest URL become entries
    let ids: Vec<&str> = p.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["aaa111", "bbb222"]);
    assert_eq!(p.entries[0].url, "https://v.redd.it/aaa111");
    assert_eq!(p.entries[0].title, "[Finale] Discussion");
}

#[test]
fn test_reddit_text_post_without_media_says_so() {
    let f = MockFetcher::new().page(
        "https://www.reddit.com/r/videos/comments/abc123/.json",
        &fixture("sites/reddit/post_text_no_media.json"),
    );
    let e = video(
        &f,
        "https://www.reddit.com/r/videos/comments/abc123/just_text/",
    )
    .unwrap_err();
    assert!(e.to_string().contains("No media found"), "{e}");
}

#[test]
fn test_reddit_unfinished_upload_is_processing() {
    let f = MockFetcher::new().page(
        "https://www.reddit.com/r/videos/comments/proc1/.json",
        &fixture("sites/reddit/post_processing.json"),
    );
    let e = video(&f, "https://www.reddit.com/r/videos/comments/proc1/x/").unwrap_err();
    assert!(e.to_string().contains("This video is processing"), "{e}");
}

#[test]
fn test_reddit_external_link_is_handed_to_the_other_extractor() {
    let f = MockFetcher::new()
        .page(
            "https://www.reddit.com/r/videos/comments/6t7sg9/.json",
            &fixture("sites/reddit/post_external_streamable.json"),
        )
        .page(
            "https://ajax.streamable.com/videos/dnd1",
            &fixture("sites/streamable/dnd1.json"),
        );
    let i = video(&f, "https://www.reddit.com/r/videos/comments/6t7sg9/x/").unwrap();
    assert_eq!(i.extractor, "Streamable");
    assert_eq!(i.id, "dnd1");
    // yt-dlp url_transparent: the post's own fields win
    assert_eq!(i.title, "Comedians hilarious joke");
    assert_eq!(i.uploader.as_deref(), Some("Antw87"));
}

#[test]
fn test_reddit_direct_v_redd_it_link_needs_no_api() {
    let f = media(MockFetcher::new(), HLS_DEFAULT, DASH_DEFAULT);
    let i = video(&f, "https://v.redd.it/zv89llsvexdz").unwrap();
    assert_eq!(i.id, "zv89llsvexdz");
    assert_eq!(i.extractor, "Reddit");
    assert_eq!(i.webpage_url, "https://v.redd.it/zv89llsvexdz");
    assert!(i.formats.iter().any(|x| x.format_id.starts_with("hls-")));
    assert!(i.formats.iter().any(|x| x.format_id.starts_with("dash-")));
    assert!(
        f.requested().iter().all(|u| u.contains("v.redd.it")),
        "{:?}",
        f.requested()
    );
    // also with a trailing file name
    let i = video(
        &media(MockFetcher::new(), HLS_DEFAULT, DASH_DEFAULT),
        "https://v.redd.it/zv89llsvexdz/DASHPlaylist.mpd",
    )
    .unwrap();
    assert_eq!(i.id, "zv89llsvexdz");
}

#[test]
fn test_reddit_short_link_resolves_through_the_comments_endpoint() {
    let f = media(
        MockFetcher::new().page(
            "https://www.reddit.com/comments/6rrwyj/.json",
            &fixture("sites/reddit/post_video.json"),
        ),
        HLS_MASTER,
        DASH_MPD,
    );
    let i = video(&f, "https://redd.it/6rrwyj").unwrap();
    assert_eq!(i.id, "zv89llsvexdz");
}

#[test]
fn test_reddit_refused_posts_say_why() {
    for (fx, needle) in [
        ("forbidden_quarantined.json", "Quarantined subreddit"),
        ("forbidden_private.json", "Private subreddit"),
        ("forbidden_other.json", "reason given: weird"),
    ] {
        let f = MockFetcher::new().route(
            POST,
            403,
            "application/json",
            fixture(&format!("sites/reddit/{fx}")).into_bytes(),
        );
        let e = video(&f, "https://www.reddit.com/r/videos/comments/6rrwyj/x/").unwrap_err();
        assert!(e.to_string().contains(needle), "{fx}: {e}");
    }
}

#[test]
fn test_reddit_block_page_means_login_required() {
    let f = MockFetcher::new().route(
        POST,
        403,
        "text/html",
        b"<body>You've been blocked by network security.</body>".to_vec(),
    );
    let e = video(&f, "https://www.reddit.com/r/videos/comments/6rrwyj/x/").unwrap_err();
    assert!(
        e.to_string().contains("Account authentication is required"),
        "{e}"
    );
}

#[test]
fn test_reddit_malformed_answers_are_errors_not_panics() {
    for body in [
        "[]",
        "{}",
        "[{}]",
        r#"[{"data":{"children":[]}}]"#,
        "null",
        "42",
    ] {
        let f = MockFetcher::new().page(POST, body);
        assert!(
            video(&f, "https://www.reddit.com/r/videos/comments/6rrwyj/x/").is_err(),
            "{body}"
        );
    }
    assert!(matches!(
        video(
            &MockFetcher::offline(),
            "https://www.reddit.com/r/videos/comments/6rrwyj/x/"
        ),
        Err(Error::Network(_))
    ));
    assert!(matches!(
        video(
            &MockFetcher::new(),
            "https://www.reddit.com/r/videos/comments/6rrwyj/x/"
        ),
        Err(Error::Http { status: 404, .. })
    ));
}

/// A post whose manifests cannot be fetched still offers the fallback file.
#[test]
fn test_reddit_unreachable_manifests_keep_the_fallback_format() {
    let f = MockFetcher::new().page(POST, &fixture("sites/reddit/post_video.json"));
    let i = video(
        &f,
        "https://www.reddit.com/r/videos/comments/6rrwyj/that_small_heart_attack/",
    )
    .unwrap();
    assert!(i.formats.iter().any(|x| x.format_id == "fallback"));
}

/// Reddit's API answers 403 without the anonymous session cookie that the
/// first old.reddit page hands out; the opt-in cookies always go along.
#[test]
fn test_reddit_forwards_the_session_cookie_and_the_age_opt_in() {
    let f = media(
        MockFetcher::new()
            .page("https://old.reddit.com/", "<html></html>")
            .with_header(
                "https://old.reddit.com/",
                "set-cookie",
                "loid=abc123; Path=/; Domain=.reddit.com",
            )
            .with_header(
                "https://old.reddit.com/",
                "set-cookie",
                "edgebucket=xyz; Path=/",
            )
            .page(POST, &fixture("sites/reddit/post_video.json")),
        HLS_MASTER,
        DASH_MPD,
    );
    video(&f, "https://www.reddit.com/r/videos/comments/6rrwyj/x/").unwrap();
    let sent = f.request_headers(POST);
    let cookie = sent[0].get("Cookie").expect("Cookie header");
    assert!(
        cookie.contains("loid=abc123") && cookie.contains("edgebucket=xyz"),
        "{cookie}"
    );
    assert!(cookie.contains("over18=1"), "{cookie}");
    assert!(cookie.contains("pref_gated_sr_optin"), "{cookie}");
}

/// Live: the v.redd.it manifests answer a plain client (the post API does not).
#[test]
#[ignore = "network"]
fn test_reddit_live_v_redd_it() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, "https://v.redd.it/zv89llsvexdz").unwrap();
    assert_eq!(i.id, "zv89llsvexdz");
    assert!(i.formats.iter().any(|x| x.height.is_some()));
}

#[test]
fn test_reddit_concurrent_manifests() {
    let mock = MockFetcher::new()
        .page(POST, &fixture("sites/reddit/post_video.json"))
        .page(
            HLS_MASTER,
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=68000\nv.m3u8\n",
        );
    let f = common::ManifestFetcher::new(mock, 2);
    let i = video(&f, "https://www.reddit.com/r/videos/comments/6rrwyj/").unwrap();
    let ids: Vec<_> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["dash", "hls-68", "fallback"]);
    f.assert_overlap();
}
