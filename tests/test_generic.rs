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

#[test]
fn test_binary_media_keeps_its_extension() {
    for (ext, vcodec) in [
        ("wmv", "unknown"),
        ("mpg", "unknown"),
        ("m2ts", "unknown"),
        ("wma", "none"),
        ("m4b", "none"),
    ] {
        let url = format!("https://example.com/x.{ext}");
        let body = if ext == "m4b" {
            &b"\0\0\0\x18ftypisom"[..]
        } else {
            b"data"
        };
        let start = "https://example.com/download";
        let f = MockFetcher::new()
            .route(&url, 200, "application/octet-stream", body.to_vec())
            .redirect(start, &url);
        for link in [url.as_str(), start] {
            let info = video(&f, link).unwrap();
            assert_eq!(info.formats.len(), 1);
            assert_eq!(info.formats[0].ext, ext);
            assert_eq!(info.formats[0].vcodec, vcodec, "{ext}");
        }
    }
}

#[test]
fn test_animated_images_are_not_media_links() {
    for ext in ["gif", "webp", "apng", "avif", "mng"] {
        let url = format!("https://example.com/x.{ext}");
        let body: &[u8] = if ext == "avif" {
            b"\0\0\0\x18ftypavif\0\0\0\0avifmif1"
        } else {
            b"data"
        };
        let f = MockFetcher::new().route(&url, 200, "application/octet-stream", body.to_vec());
        let result = video(&f, &url);
        assert!(
            matches!(result, Err(Error::Unsupported(_))),
            "{ext}: {result:?}"
        );
        let fields = format!(r#""contentUrl":"{url}""#);
        assert!(matches!(article(&fields, ""), Err(Error::Unsupported(_))));
    }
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

#[test]
fn test_video_tag_without_extension() {
    let page = "https://example.com/watch";
    let f = MockFetcher::new().page(page, r#"<video src="/stream/42"></video>"#);
    let info = video(&f, page).unwrap();
    assert_eq!(info.formats.len(), 1);
    assert_eq!(info.formats[0].url, "https://example.com/stream/42");
    assert_eq!(info.formats[0].ext, "mp4");
    assert_eq!(f.requested(), [page]);
}

#[test]
fn test_media_tag_fallback_formats() {
    let page = "https://example.com/watch";
    for (tag, ext, vcodec) in [
        (r#"<video src="x.mpg">"#, "mpg", "unknown"),
        (r#"<video src="/play.php?id=3"></video>"#, "mp4", "unknown"),
        (
            r#"<source src="/v/1" type="video/x-flv">"#,
            "flv",
            "unknown",
        ),
        (r#"<audio src="/a/1"></audio>"#, "m4a", "none"),
        (r#"<source src="/a/2" type="audio/AMR">"#, "amr", "none"),
    ] {
        let f = MockFetcher::new().page(page, tag);
        let info = video(&f, page).unwrap();
        assert_eq!(info.formats.len(), 1);
        assert_eq!(info.formats[0].ext, ext, "{tag}");
        assert_eq!(info.formats[0].vcodec, vcodec, "{tag}");
    }
}

#[test]
fn test_media_tag_fallback_skips_non_http_schemes_and_images() {
    let page = "https://example.com/watch";
    let f = MockFetcher::new().page(
        page,
        r#"<video src="DATA:video/mp4;base64,AAAA"></video>
        <video src=" data:video/mp4;base64,BBBB"></video>
        <audio src=" Blob:https://example.com/id"></audio>
        <source src="/poster.jpg" type="image/jpeg">
        <source src=" HTTPS://example.com/stream">
        <source src="play?id=a:b">"#,
    );
    let info = video(&f, page).unwrap();
    let urls: Vec<_> = info.formats.iter().map(|f| f.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://example.com/stream",
            "https://example.com/play?id=a:b"
        ]
    );
}

#[test]
fn test_media_tag_fallback_skips_page_and_metadata() {
    let page = "https://example.com/watch";
    let f = MockFetcher::new().page(
        page,
        r##"<video src="#"></video>
        <meta property="og:video" content="/player">
        <script type="application/ld+json">{"contentUrl":"/embed"}</script>"##,
    );
    assert!(matches!(video(&f, page), Err(Error::Unsupported(_))));
}

#[test]
fn test_known_format_wins_over_media_tag_fallback() {
    let page = "https://example.com/watch";
    let f = MockFetcher::new().page(
        page,
        r#"<video src="/stream/42"></video><video src="clip.mp4"></video>"#,
    );
    let info = video(&f, page).unwrap();
    assert_eq!(info.formats.len(), 1);
    assert_eq!(info.formats[0].url, "https://example.com/clip.mp4");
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

fn article(fields: &str, tags: &str) -> Result<Info, Error> {
    let url = "https://example.com/article";
    let page = format!(
        r#"<script type="application/ld+json">{{"@type":"NewsArticle",{fields}}}</script>{tags}"#
    );
    video(&MockFetcher::new().page(url, &page), url)
}

#[test]
fn test_article_video() {
    let info = article(
        r#""video":{"@type":"VideoObject","contentUrl":"https://cdn.example/clip.mp4"}"#,
        "",
    )
    .unwrap();
    assert_eq!(info.formats.len(), 1);
    assert_eq!(info.formats[0].ext, "mp4");
    assert_eq!(info.formats[0].url, "https://cdn.example/clip.mp4");
}

#[test]
fn test_article_video_array_uses_first_playable_entry() {
    let info = article(
        r#""video":[{},{"contentUrl":"/embed"},{"contentUrl":"first.webm"},{"contentUrl":"next.mp4"}]"#,
        "",
    )
    .unwrap();
    assert_eq!(info.formats.len(), 1);
    assert_eq!(info.formats[0].url, "https://example.com/first.webm");
}

#[test]
fn test_article_video_priority() {
    for (extra, tag, expected) in [
        (r#","contentUrl":"/main.mp4""#, "", "main.mp4"),
        ("", r#"<video src="/tag.mp4"></video>"#, "tag.mp4"),
        ("", r#"<source src="/typed" type="video/mp4">"#, "typed"),
        ("", r#"<source src="/v/1" type="video/x-flv">"#, "v/1"),
        ("", r##"<source src="#" type="video/x-flv">"##, "nested.mp4"),
        ("", r#"<video src="/stream"></video>"#, "nested.mp4"),
    ] {
        let fields = format!(r#""video":{{"contentUrl":"/nested.mp4"}}{extra}"#);
        let info = article(&fields, tag).unwrap();
        assert_eq!(info.formats.len(), 1);
        assert_eq!(
            info.formats[0].url,
            format!("https://example.com/{expected}")
        );
    }
}

#[test]
fn test_article_skips_non_media_and_related_videos() {
    for fields in [
        r#""video":{"contentUrl":"/embed"}"#,
        r#""video":{"contentUrl":"/poster.jpg"}"#,
        r#""video":{"contentUrl":"ftp://cdn.example/clip.mp4"}"#,
        r#""video":{"embedUrl":"/clip.mp4"}"#,
        r#""relatedLink":[{"video":{"contentUrl":"/other.mp4"}}]"#,
    ] {
        assert!(
            matches!(article(fields, ""), Err(Error::Unsupported(_))),
            "{fields}"
        );
    }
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
        ("video/x-msvideo", "avi", "unknown"),
        ("video/3gpp", "3gp", "unknown"),
        ("video/mp2t", "ts", "unknown"),
        ("video/x-ms-wmv", "wmv", "unknown"),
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

#[test]
fn test_binary_download_uses_disposition_without_reading_the_file() {
    let server = Server::start(Box::new(|_| Reply {
        headers: vec![
            ("Content-Type".into(), "application/octet-stream".into()),
            (
                "Content-Disposition".into(),
                "attachment; filename=\"clip.mp4\"".into(),
            ),
        ],
        declared_len: Some(200 * 1024 * 1024),
        ..Reply::ok(b"data".to_vec())
    }));
    let url = server.url("/download?id=5");
    let info = video(&UreqFetcher::new(false), &url).unwrap();
    assert_eq!(info.formats.len(), 1);
    assert_eq!(info.formats[0].ext, "mp4");
    assert_eq!(info.formats[0].url, url);
    assert_eq!(info.title, "download");
}

#[test]
fn test_binary_redirect_page_and_large_archive() {
    let server = Server::start(Box::new(|req| {
        let mut reply = match req.path.as_str() {
            "/start" => {
                return Reply {
                    headers: vec![("Location".into(), "/x.mp4".into())],
                    ..Reply::status(302)
                }
            }
            "/x.mp4" => Reply::ok(b"data".to_vec()),
            "/page" => Reply::ok(
                format!(
                    "<html>{}<video src='/clip.mp4'></video></html>",
                    " ".repeat(1500)
                )
                .into_bytes(),
            ),
            "/archive" => Reply {
                declared_len: Some(200 * 1024 * 1024),
                ..Reply::ok(b"PK".repeat(1024))
            },
            _ => Reply::ok(vec![0; 2048]),
        };
        reply.headers.push((
            "Content-Type".into(),
            "Binary/Octet-Stream; charset=binary".into(),
        ));
        if req.path != "/archive" {
            reply.headers.push((
                "Content-Disposition".into(),
                "attachment; filename=ignored.wav".into(),
            ));
        }
        reply
    }));
    let f = UreqFetcher::new(false);
    let info = video(&f, &server.url("/start")).unwrap();
    assert_eq!(info.formats[0].url, server.url("/x.mp4"));
    assert_eq!(info.formats[0].ext, "mp4");
    assert_eq!(
        video(&f, &server.url("/page")).unwrap().formats[0].url,
        server.url("/clip.mp4")
    );
    assert!(matches!(
        video(&f, &server.url("/archive")),
        Err(Error::Unsupported(_))
    ));
    let req = Request::get(server.url("/bytes"));
    assert_eq!(f.fetch_page(&req).unwrap().body.len(), 1024);
    assert_eq!(f.fetch(&req).unwrap().body.len(), 2048);
}

#[test]
fn test_binary_signatures_and_filenames() {
    let url = "https://example.com/download?id=5";
    for (body, disposition, expected) in [
        (&b"\0\0\0\x18ftypisom"[..], "", "mp4"),
        (b"\x1a\x45\xdf\xa3", "", "mkv"),
        (b"#EXTM3U\n", "", "m3u8"),
        (b"<?xml version='1.0'?><MPD>", "", "mpd"),
        (
            b"#EXTM3U",
            r#"attachment; FILENAME="../dir/a;b.MP4""#,
            "mp4",
        ),
        (b"data", r#"inline; filename="C:\dir\clip.ogg""#, "ogg"),
        (
            b"data",
            "attachment; filename=a.wav; filename*=UTF-8''..%2Fclip%2Emp3",
            "mp3",
        ),
    ] {
        let f = MockFetcher::new()
            .route(url, 200, "application/octet-stream", body.to_vec())
            .with_header(url, "Content-Disposition", disposition);
        let info = video(&f, url).unwrap();
        assert_eq!(info.formats[0].ext, expected);
        assert_eq!(info.id, "download");
        assert_eq!(info.title, "download");
        assert_eq!(info.formats[0].url, url);
    }
    for value in [
        "filename",
        "filename=",
        "filename=\"a.mp4",
        "filename*=bad.mp4",
        "filename=a.mp4.exe",
        "filename=a.zip",
        r#"filename="a\"; filename=clip.mp4; b.zip""#,
        "filename=clip.mp4; filename*=UTF-8''archive.zip",
    ] {
        let f = MockFetcher::new()
            .route(url, 200, "binary/octet-stream", b"PK".to_vec())
            .with_header(url, "Content-Disposition", &format!("attachment; {value}"));
        assert!(
            matches!(video(&f, url), Err(Error::Unsupported(_))),
            "{value}"
        );
    }
}
