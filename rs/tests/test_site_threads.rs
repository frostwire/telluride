//! Threads extractor: matching, extraction from a page that carries the post,
//! failure paths, live smoke. Media pages are synthetic (see
//! `fixtures/threads/README.md`); the login shell is recorded.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::threads::{post_code, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const POST: &str = "https://www.threads.com/@synth_user/post/SynthCode_1";

fn video(f: &MockFetcher, url: &str) -> Result<Info, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    match extract(&ctx, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn message(e: Error) -> String {
    match e {
        Error::Extractor { message, .. } => message,
        other => panic!("not an extractor error: {other:?}"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

#[test]
fn test_threads_suitable_matrix() {
    for (ok, code) in [
        (
            "https://www.threads.net/@zuck/post/CuVZDmnuDzw",
            "CuVZDmnuDzw",
        ),
        (
            "https://www.threads.com/@zuck/post/CuVZDmnuDzw?xmt=abc",
            "CuVZDmnuDzw",
        ),
        ("https://threads.net/@some.one_x/post/C_-9abc", "C_-9abc"),
        ("https://www.threads.com/t/CuVZDmnuDzw", "CuVZDmnuDzw"),
    ] {
        assert!(suitable(ok), "{ok}");
        assert_eq!(post_code(&Url::parse(ok).unwrap()).as_deref(), Some(code));
    }
    for bad in [
        "https://www.threads.net/",
        "https://www.threads.net/@zuck",
        "https://www.threads.net/@zuck/replies",
        "https://www.threads.com/search?q=x",
        "https://www.threads.net/@zuck/post/",
        "https://notthreads.net/@a/post/b",
        "https://threads.net.evil.example/@a/post/b",
        "https://www.instagram.com/p/abc/",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_a_page_with_the_post_gives_its_own_video_not_a_neighbours() {
    let f = MockFetcher::new().page(POST, &fixture("threads/post_page.html"));
    let info = video(&f, POST).unwrap();
    assert_eq!(
        info.id, "SynthCode_1",
        "the requested post, though another video comes first"
    );
    assert_eq!(info.extractor, "threads");
    assert_eq!(info.extractor_key, "Threads");
    assert_eq!(info.title, "A synthetic threads video with a second line");
    assert_eq!(info.uploader.as_deref(), Some("Synth_User Name"));
    assert_eq!(info.upload_date.as_deref(), Some("20231114"));
    assert_eq!(info.duration, Some(9));
    assert_eq!(
        info.thumbnail.as_deref(),
        Some("https://scontent.cdninstagram.com/s/thumb.jpg")
    );
    assert_eq!(
        info.http_headers.get("Referer").map(String::as_str),
        Some("https://www.threads.com/")
    );
    let urls: Vec<&str> = info.formats.iter().map(|f| f.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://scontent.cdninstagram.com/s/low.mp4",
            "https://scontent.cdninstagram.com/s/high.mp4"
        ]
    );
    assert_eq!(info.formats[1].height, Some(1280));
}

#[test]
fn test_without_the_code_the_first_video_is_used() {
    let url = "https://www.threads.com/@someone/post/UNKNOWNCODE";
    let f = MockFetcher::new().page(url, &fixture("threads/post_page.html"));
    let info = video(&f, url).unwrap();
    assert_eq!(info.id, "OTHERCODE1");
}

/// Threads only puts the post's data in the page for a request that carries
/// yt-dlp's standard headers; a bare `Accept: */*` one gets the same markup
/// without the post. Recorded 2026-11-30.
#[test]
fn test_the_page_request_carries_the_standard_headers() {
    let url = "https://www.threads.com/@raphkg/post/DgVaoRyAUa_";
    let f = MockFetcher::new().page(url, &fixture("threads/real_video_post_page.html"));
    video(&f, url).unwrap();
    let sent = f.request_headers(url);
    let h = sent.first().expect("the page was requested");
    let get = |k: &str| {
        h.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    };
    assert!(get("Accept").is_some_and(|a| a.starts_with("text/html")));
    assert_eq!(get("Accept-Language"), Some("en-us,en;q=0.5"));
    assert_eq!(get("Sec-Fetch-Mode"), Some("navigate"));
}

/// A real post page: the post's own video, formats, uploader and thumbnail.
#[test]
fn test_a_real_post_page_gives_its_video() {
    let url = "https://www.threads.com/@raphkg/post/DgVaoRyAUa_";
    let f = MockFetcher::new().page(url, &fixture("threads/real_video_post_page.html"));
    let info = video(&f, url).unwrap();
    assert_eq!(info.id, "DgVaoRyAUa_");
    assert!(!info.formats.is_empty());
    assert!(info.formats.iter().all(|f| f.url.contains(".mp4")));
    assert_eq!(info.uploader.as_deref(), Some("Raphael Gomez"));
    assert!(info.thumbnail.is_some());
}

fn page_of(posts_json: &str) -> String {
    format!(
        r#"<html><head><title>Threads</title></head><body><script type="application/json" data-sjs>{{"require": [["ScheduledServerJS", "handle", null, [{{"__bbox": {{"require": [["RelayPrefetchedStreamCache", "next", [], ["k", {{"__bbox": {{"result": {{"data": {{"media": {posts_json}}}}}}}}}]]]}}}}]]]}}</script></body></html>"#
    )
}

/// A post without video must not borrow a neighbour's: the page of a text
/// reply also embeds related video posts (seen live on /t/DgWlx6bjtZt).
#[test]
fn test_a_post_without_video_does_not_borrow_a_neighbours() {
    let url = "https://www.threads.com/@a/post/TextReply1";
    let page = page_of(
        r#"{"pk": "1", "code": "TextReply1", "caption": {"text": "just words"}, "user": {"username": "a"},
            "related": [{"pk": "2", "code": "OtherVideo", "caption": {"text": "someone else"},
            "video_versions": [{"type": 101, "id": "101", "url": "https://scontent.cdninstagram.com/o/x.mp4", "width": 720, "height": 1280}]}]}"#,
    );
    let f = MockFetcher::new().page(url, &page);
    assert_eq!(
        message(video(&f, url).unwrap_err()),
        "No video could be found in this post"
    );
}

/// A carousel's video lives in a child; the title and uploader are the post's.
#[test]
fn test_a_carousel_post_gives_the_video_of_its_children() {
    let url = "https://www.threads.com/@a/post/Carousel1";
    let page = page_of(
        r#"{"pk": "1", "code": "Carousel1", "caption": {"text": "two things"}, "user": {"username": "a", "full_name": "A Name"},
            "carousel_media": [
              {"pk": "11", "image_versions2": {"candidates": [{"url": "https://scontent.cdninstagram.com/c/pic.jpg", "width": 640, "height": 640}]}},
              {"pk": "12", "video_versions": [{"type": 101, "id": "101", "url": "https://scontent.cdninstagram.com/c/clip.mp4", "width": 640, "height": 640}],
               "image_versions2": {"candidates": [{"url": "https://scontent.cdninstagram.com/c/clip.jpg", "width": 640, "height": 640}]}}]}"#,
    );
    let f = MockFetcher::new().page(url, &page);
    let info = video(&f, url).unwrap();
    assert_eq!(info.id, "Carousel1");
    assert_eq!(info.title, "two things");
    assert_eq!(info.uploader.as_deref(), Some("A Name"));
    assert_eq!(info.formats.len(), 1);
    assert!(info.formats[0].url.ends_with("clip.mp4"));
}

/// Recorded: a plain logged-out request gets the login page.
#[test]
fn test_the_login_shell_is_reported_as_a_login_requirement() {
    let f = MockFetcher::new().page(POST, &fixture("threads/login_shell_page.html"));
    let m = message(video(&f, POST).unwrap_err());
    assert!(m.starts_with("Threads sent its login page"), "{m}");
    assert!(m.contains("logging in"), "{m}");
}

#[test]
fn test_a_post_without_video_says_so() {
    let f = MockFetcher::new().page(POST, &fixture("threads/text_only_page.html"));
    assert_eq!(
        message(video(&f, POST).unwrap_err()),
        "No video could be found in this post"
    );
}

#[test]
fn test_hostile_pages_and_transport_errors_are_typed() {
    let f = MockFetcher::new().page(
        POST,
        r#"<script data-sjs>{broken</script><script data-sjs>{"video_versions":"nope"}</script>"#,
    );
    assert!(matches!(video(&f, POST), Err(Error::Extractor { .. })));
    assert!(matches!(
        video(&MockFetcher::new(), POST),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), POST),
        Err(Error::Network(_))
    ));
}

/// Live: documents what a plain client gets today (the login message, not a video).
#[test]
#[ignore = "network"]
fn test_live_post_answers_with_a_clear_error_or_a_video() {
    let f = telluride::http::UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    match extract(&ctx, "https://www.threads.com/@zuck/post/CuVZDmnuDzw") {
        Ok(Extracted::Video(info)) => assert!(!info.formats.is_empty()),
        Ok(Extracted::Playlist(_)) => panic!("unexpected playlist"),
        Err(Error::Extractor { message, .. }) => {
            assert!(
                message.contains("login") || message.contains("No video"),
                "{message}"
            );
        }
        Err(e) => panic!("{e}"),
    }
}
