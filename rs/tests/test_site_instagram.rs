//! Instagram extractor: matching, the page-JSON route, failure paths, live smoke.
//!
//! The media pages are synthetic (see `fixtures/instagram/README.md`): a logged-out
//! answer that carries media cannot be recorded without impersonation or a login.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::instagram::{pk_to_shortcode, shortcode, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const POST: &str = "https://www.instagram.com/reel/Chunk8-jurw/";
const PAGE: &str = "https://www.instagram.com/p/Chunk8-jurw";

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
fn test_instagram_suitable_matrix() {
    for (ok, code) in [
        (
            "https://instagram.com/p/aye83DjauH/?foo=bar#abc",
            "aye83DjauH",
        ),
        ("https://www.instagram.com/reel/Chunk8-jurw/", "Chunk8-jurw"),
        ("https://www.instagram.com/tv/BkfuX9UB-eK/", "BkfuX9UB-eK"),
        (
            "https://www.instagram.com/reels/Cop84x6u7CP/",
            "Cop84x6u7CP",
        ),
        (
            "https://www.instagram.com/marvelskies.fc/reel/CWqAgUZgCku/",
            "CWqAgUZgCku",
        ),
        ("https://www.instagram.com/p/B_XgT4OJKJu", "B_XgT4OJKJu"),
    ] {
        assert!(suitable(ok), "{ok}");
        assert_eq!(
            shortcode(&Url::parse(ok).unwrap()).as_deref(),
            Some(code),
            "{ok}"
        );
    }
    for bad in [
        "https://www.instagram.com/",
        "https://www.instagram.com/porsche",
        "https://www.instagram.com/porsche/",
        "https://www.instagram.com/explore/tags/lolcats",
        "https://www.instagram.com/stories/highlights/18090946048123978/",
        "https://www.instagram.com/share/p/abc123/",
        "https://www.instagram.com/reels/audio/123456/",
        "https://www.instagram.com/p/",
        "https://notinstagram.com/p/abc",
        "https://instagram.com.evil.example/p/abc",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_pk_to_shortcode_inverts_the_shortcode_decoding() {
    assert_eq!(pk_to_shortcode(2_913_440_072_144_448_240), "Chunk8-jurw");
    assert_eq!(pk_to_shortcode(0), "A");
    assert_eq!(pk_to_shortcode(63), "_");
    assert_eq!(pk_to_shortcode(64), "BA");
}

#[test]
fn test_post_page_with_media_gives_formats_and_metadata() {
    let f = MockFetcher::new().page(PAGE, &fixture("instagram/post_page.html"));
    let info = video(&f, POST).unwrap();
    assert_eq!(info.id, "Chunk8-jurw");
    assert_eq!(info.extractor, "instagram");
    assert_eq!(info.extractor_key, "Instagram");
    assert_eq!(info.title, "Video by synthetic_user");
    assert_eq!(info.uploader.as_deref(), Some("Synthetic User"));
    assert_eq!(info.description.as_deref(), Some("A synthetic reel"));
    assert_eq!(info.upload_date.as_deref(), Some("20231114"));
    assert_eq!(info.view_count, Some(4242));
    assert_eq!(info.duration, Some(12));
    assert_eq!(
        info.thumbnail.as_deref(),
        Some("https://scontent.cdninstagram.com/v/t51/big.jpg")
    );
    assert_eq!(
        info.http_headers.get("Referer").map(String::as_str),
        Some("https://www.instagram.com/")
    );
    let ids: Vec<&str> = info.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert!(ids.contains(&"101") && ids.contains(&"102"), "{ids:?}");
    assert!(
        ids.iter().any(|i| i.starts_with("dash-")),
        "the inline DASH manifest is expanded: {ids:?}"
    );
    let best = info.formats.iter().find(|f| f.format_id == "102").unwrap();
    assert_eq!((best.width, best.height), (Some(720), Some(1280)));
    assert_eq!(best.vcodec, "avc1.64001f");
    assert!(best
        .url
        .starts_with("https://scontent.cdninstagram.com/v/t50/high.mp4"));
    assert_eq!(best.ext, "mp4");
}

#[test]
fn test_carousel_returns_its_first_video_titled_post_by() {
    let f = MockFetcher::new().page(PAGE, &fixture("instagram/carousel_page.html"));
    let info = video(&f, POST).unwrap();
    assert_eq!(info.title, "Post by synthetic_user");
    assert_eq!(info.formats.len(), 2);
}

#[test]
fn test_a_post_without_video_says_so() {
    let f = MockFetcher::new().page(PAGE, &fixture("instagram/image_only_page.html"));
    match video(&f, POST) {
        Err(Error::Extractor { message, .. }) => {
            assert_eq!(message, "There is no video in this post")
        }
        other => panic!("{other:?}"),
    }
}

/// Recorded: a plain logged-out request gets the app shell with no media.
#[test]
fn test_the_app_shell_is_an_empty_media_response() {
    let f = MockFetcher::new().page(PAGE, &fixture("instagram/app_shell_page.html"));
    match video(&f, POST) {
        Err(Error::Extractor { message, .. }) => {
            assert!(
                message.starts_with("Instagram sent an empty media response"),
                "{message}"
            );
            assert!(message.contains("login"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_a_long_shortcode_means_a_private_post() {
    let code = "C".repeat(40);
    let f = MockFetcher::new().page(
        &format!("https://www.instagram.com/p/{code}"),
        &fixture("instagram/app_shell_page.html"),
    );
    match video(&f, &format!("https://www.instagram.com/p/{code}/")) {
        Err(Error::Extractor { message, .. }) => {
            assert!(
                message.contains("registered users who follow this account"),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_a_login_redirect_is_reported_as_such() {
    let f = MockFetcher::new()
        .page(
            "https://www.instagram.com/accounts/login/?next=/p/Chunk8-jurw",
            "<html>log in</html>",
        )
        .redirect(
            PAGE,
            "https://www.instagram.com/accounts/login/?next=/p/Chunk8-jurw",
        );
    match video(&f, POST) {
        Err(Error::Extractor { message, .. }) => {
            assert!(
                message.contains("redirected to the login page"),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_http_errors_and_offline_are_typed() {
    assert!(matches!(
        video(&MockFetcher::new(), POST),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), POST),
        Err(Error::Network(_))
    ));
}

#[test]
fn test_hostile_page_json_is_ignored() {
    let f = MockFetcher::new().page(
        PAGE,
        r#"<script data-sjs>{"xig_polaris_media":{"if_not_gated_logged_out":"nope"}}</script><script data-sjs>{broken</script>"#,
    );
    assert!(matches!(video(&f, POST), Err(Error::Extractor { .. })));
}

/// Live: documents what a plain client gets today (an error, not a video).
#[test]
#[ignore = "network"]
fn test_live_post_answers_with_a_clear_error_or_a_video() {
    let f = telluride::http::UreqFetcher::new(false);
    match video(&f, "https://www.instagram.com/reel/Chunk8-jurw/") {
        Ok(info) => assert!(!info.formats.is_empty()),
        Err(Error::Extractor { message, .. }) => {
            assert!(
                message.contains("login") || message.contains("empty media"),
                "{message}"
            );
        }
        Err(e) => panic!("{e}"),
    }
}
