//! The generic extractor against recorded pages.

mod common;
use common::loopback::{Reply, Server};
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::generic::{ext_from_mime, path_extension};
use telluride::extractor::{extract, Context};
use telluride::http::{Fetcher, Request, UreqFetcher};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

fn video(fetcher: &dyn Fetcher, url: &str) -> Result<Info, Error> {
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

#[test]
fn test_unmapped_media_types_still_give_one_direct_format() {
    let url = "https://example.com/stream/42";
    for (mime, ext, codec) in [
        ("audio/basic", "m4a", "none"),
        ("audio/AMR; rate=8000", "amr", "none"),
        ("video/raw", "mp4", "unknown"),
        ("video/x-flv", "flv", "unknown"),
        ("video/exe", "mp4", "unknown"),
    ] {
        let f = MockFetcher::new().route(url, 200, mime, vec![]);
        let info = video(&f, url).unwrap();
        assert_eq!(info.formats.len(), 1);
        assert_eq!(info.formats[0].ext, ext);
        assert_eq!(info.formats[0].vcodec, codec);
    }
}

#[test]
fn test_extensionless_video_does_not_read_the_body() {
    let server = Server::start(Box::new(|_| Reply {
        headers: vec![("Content-Type".into(), "video/mp4".into())],
        declared_len: Some(200 * 1024 * 1024),
        ..Reply::ok(b"ftyp".to_vec())
    }));
    let url = server.url("/stream/42");
    let info = video(&UreqFetcher::new(false), &url).unwrap();
    assert_eq!(info.formats.len(), 1);
    assert_eq!(info.formats[0].ext, "mp4");
    assert_eq!(info.formats[0].url, url);
}

#[test]
fn test_page_fetch_scrapes_html_and_preserves_media_errors() {
    let server = Server::start(Box::new(|req| match req.path.as_str() {
        "/page" => Reply {
            headers: vec![("Content-Type".into(), "text/html".into())],
            ..Reply::ok(br#"<title>Clip</title><video src="/clip.mp4"></video>"#.to_vec())
        },
        _ => Reply {
            headers: vec![("Content-Type".into(), "video/mp4".into())],
            ..Reply::not_found()
        },
    }));
    let fetcher = UreqFetcher::new(false);
    let info = video(&fetcher, &server.url("/page")).unwrap();
    assert_eq!(info.formats[0].url, server.url("/clip.mp4"));
    assert!(matches!(
        video(&fetcher, &server.url("/missing")),
        Err(Error::Http { status: 404, .. })
    ));
}

#[test]
fn test_redirected_audio_uses_the_final_url_and_name() {
    let server = Server::start(Box::new(|req| match req.path.as_str() {
        "/start" => Reply {
            headers: vec![("Location".into(), "/song".into())],
            ..Reply::status(302)
        },
        _ => Reply {
            headers: vec![("Content-Type".into(), "Audio/MPEG; charset=binary".into())],
            declared_len: Some(1024),
            ..Reply::ok(b"ID3".to_vec())
        },
    }));
    let info = video(&UreqFetcher::new(false), &server.url("/start")).unwrap();
    assert_eq!(info.title, "song");
    assert_eq!(info.webpage_url, server.url("/song"));
    assert_eq!(info.formats[0].url, info.webpage_url);
    assert_eq!(info.formats[0].ext, "mp3");
}

#[test]
fn test_fetch_reads_audio_playlist_body() {
    let server = Server::start(Box::new(|_| Reply {
        headers: vec![("Content-Type".into(), "audio/mpegurl".into())],
        ..Reply::ok(b"#EXTM3U".to_vec())
    }));
    let req = Request::get(server.url("/playlist"));
    assert_eq!(
        UreqFetcher::new(false).fetch(&req).unwrap().body,
        b"#EXTM3U"
    );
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
