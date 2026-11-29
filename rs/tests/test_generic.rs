//! The generic extractor against recorded pages.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::generic::{ext_from_mime, path_extension};
use telluride::extractor::{extract, Context};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

fn video(fetcher: &MockFetcher, url: &str) -> Result<Info, Error> {
    let ctx = Context {
        fetcher,
        max_entries: 50,
    };
    match extract(&ctx, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

/// A direct media URL needs no network at all.
#[test]
fn test_direct_media_url_makes_no_request() {
    let f = MockFetcher::new();
    let info = video(&f, "https://cdn.example.com/files/My%20Song.mp3").unwrap();
    assert!(f.requested().is_empty());
    assert_eq!(info.formats.len(), 1);
    assert_eq!(info.formats[0].ext, "mp3");
    assert_eq!(info.formats[0].vcodec, "none");
    assert_eq!(info.id, "My Song");
    assert_eq!(info.extractor_key, "Generic");
}

/// og:video wins, is resolved, deduplicated, and metadata is filled in.
#[test]
fn test_og_video_page() {
    let f = MockFetcher::new().page(
        "https://site.example.com/watch/1",
        &fixture("generic/og_video.html"),
    );
    let info = video(&f, "https://site.example.com/watch/1").unwrap();
    assert_eq!(info.title, "Sunset & Waves");
    assert_eq!(
        info.thumbnail.as_deref(),
        Some("https://site.example.com/img/thumb.jpg")
    );
    assert_eq!(info.description.as_deref(), Some("A short clip"));
    assert_eq!(info.upload_date.as_deref(), Some("20240309"));
    let urls: Vec<&str> = info.formats.iter().map(|x| x.url.as_str()).collect();
    assert_eq!(
        urls,
        ["https://cdn.example.com/v/sunset.mp4"],
        "the http copy of the same file is dropped"
    );
    assert_eq!(info.formats[0].format_id, "generic-0");
    assert_eq!(info.formats[0].protocol.as_deref(), Some("https"));
}

/// Relative `<source>` URLs resolve against the page; audio tags are audio-only.
#[test]
fn test_video_tag_page_resolves_relative_sources() {
    let f = MockFetcher::new().page(
        "https://example.com/a/page.html",
        &fixture("generic/video_tag.html"),
    );
    let info = video(&f, "https://example.com/a/page.html").unwrap();
    let urls: Vec<&str> = info.formats.iter().map(|x| x.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://example.com/audio/song.mp3",
            "https://example.com/a/media/clip.webm",
            "https://example.com/a/media/clip.mp4"
        ]
    );
    assert_eq!(info.formats[0].vcodec, "none");
    assert_eq!(info.title, "Plain \"Page\"");
}

/// JSON-LD `contentUrl` is picked up.
#[test]
fn test_json_ld_content_url() {
    let f = MockFetcher::new().page("https://example.com/ld", &fixture("generic/json_ld.html"));
    let info = video(&f, "https://example.com/ld").unwrap();
    assert_eq!(info.formats[0].url, "https://media.example.com/ld.mp4");
}

/// A page with no media is Unsupported, not a crash.
#[test]
fn test_page_without_media_is_unsupported() {
    let f = MockFetcher::new().page(
        "https://example.com/none",
        &fixture("generic/no_video.html"),
    );
    assert!(matches!(
        video(&f, "https://example.com/none"),
        Err(Error::Unsupported(_))
    ));
}

/// A media Content-Type on an extension-less URL is a direct link.
#[test]
fn test_content_type_decides_when_url_has_no_extension() {
    let f = MockFetcher::new().route("https://example.com/stream/42", 200, "audio/mpeg", vec![]);
    let info = video(&f, "https://example.com/stream/42").unwrap();
    assert_eq!(info.formats[0].ext, "mp3");
}

/// HTTP errors and dropped connections become typed errors.
#[test]
fn test_http_404_and_offline() {
    assert!(matches!(
        video(&MockFetcher::new(), "https://example.com/missing"),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), "https://example.com/x"),
        Err(Error::Network(_))
    ));
}

/// An invalid URL is reported as such.
#[test]
fn test_invalid_url() {
    assert!(matches!(
        video(&MockFetcher::new(), "not a url"),
        Err(Error::InvalidUrl(_))
    ));
}

/// Extension and MIME helpers.
#[test]
fn test_extension_and_mime_helpers() {
    assert_eq!(
        path_extension(&Url::parse("https://x.com/a/b.MP4?x=1").unwrap()).as_deref(),
        Some("mp4")
    );
    assert_eq!(
        path_extension(&Url::parse("https://x.com/a/b").unwrap()),
        None
    );
    assert_eq!(
        path_extension(&Url::parse("https://x.com/a.toolongext").unwrap()),
        None
    );
    assert_eq!(ext_from_mime("video/mp4; codecs=avc1"), Some("mp4"));
    assert_eq!(ext_from_mime("application/vnd.apple.mpegurl"), Some("m3u8"));
    assert_eq!(ext_from_mime("text/html"), None);
}

/// An http-only source (no https twin) is kept: dropping it would lose the video.
#[test]
fn test_http_only_source_is_kept() {
    let f = MockFetcher::new().page(
        "https://example.com/p",
        r#"<meta property="og:video" content="http://cdn.example.com/only.mp4">"#,
    );
    let info = video(&f, "https://example.com/p").unwrap();
    assert_eq!(info.formats.len(), 1);
    assert_eq!(info.formats[0].url, "http://cdn.example.com/only.mp4");
}
