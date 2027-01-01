//! `telluride::html`: meta tags, media elements, JSON-LD.

mod common;
use common::fixture;
use telluride::html::*;

/// Attributes in single, double and no quotes, in any order, unescaped.
#[test]
fn test_attributes_all_quoting_styles() {
    let a = attributes(r#"<meta CONTENT='x &amp; y' name=viewport data-n="1">"#);
    assert_eq!(
        attr(r#"<meta CONTENT='x &amp; y'>"#, "content").as_deref(),
        Some("x & y")
    );
    assert!(a.contains(&("name".to_string(), "viewport".to_string())));
    assert!(a.contains(&("data-n".to_string(), "1".to_string())));
}

/// Meta lookup honours the order of the wanted names and itemprop.
#[test]
fn test_meta_content_priority_and_itemprop() {
    let page = fixture("generic/og_video.html");
    assert_eq!(
        meta_content(&page, &["og:video:secure_url"]).as_deref(),
        Some("https://cdn.example.com/v/sunset.mp4")
    );
    assert_eq!(
        meta_content(&page, &["nope", "og:title"]).as_deref(),
        Some("Sunset & Waves")
    );
    assert_eq!(
        meta_content(&page, &["uploadDate"]).as_deref(),
        Some("2024-03-09T10:00:00Z")
    );
    assert_eq!(meta_content(&page, &["missing"]), None);
}

/// An empty content attribute counts as absent.
#[test]
fn test_meta_content_ignores_empty() {
    assert_eq!(
        meta_content(r#"<meta property="og:title" content="">"#, &["og:title"]),
        None
    );
}

/// Title text is unescaped and collapsed.
#[test]
fn test_title() {
    assert_eq!(
        title(&fixture("generic/video_tag.html")).as_deref(),
        Some("Plain \"Page\"")
    );
    assert_eq!(
        title(&fixture("generic/og_video.html")).as_deref(),
        Some("Ignored page title")
    );
    assert_eq!(title("<html></html>"), None);
}

/// Video, audio and source tags are collected; blob: and data: are skipped.
#[test]
fn test_media_sources_skips_blob_urls() {
    let s = media_sources(&fixture("generic/video_tag.html"));
    let urls: Vec<&str> = s.iter().map(|m| m.url.as_str()).collect();
    assert_eq!(
        urls,
        ["/audio/song.mp3", "media/clip.webm", "media/clip.mp4"]
    );
    assert!(s[0].is_audio);
    assert!(!s[1].is_audio);
    assert_eq!(s[1].mime.as_deref(), Some("video/webm"));
}

/// `@graph` wrappers are flattened.
#[test]
fn test_json_ld_flattens_graph() {
    let items = json_ld(&fixture("generic/json_ld.html"));
    assert!(items
        .iter()
        .any(|v| v["contentUrl"] == "https://media.example.com/ld.mp4"));
}

/// Broken JSON-LD is skipped, not fatal.
#[test]
fn test_json_ld_ignores_invalid_json() {
    assert!(json_ld(r#"<script type="application/ld+json">{not json</script>"#).is_empty());
}

/// Pathological inputs neither panic nor hang.
#[test]
fn test_scanners_survive_hostile_input() {
    let hostile = [
        "<meta ",
        "<meta property=",
        "<script type=\"application/ld+json\">",
        &"<".repeat(10_000),
        &"<meta a=\"".repeat(2000),
    ];
    for h in hostile {
        let _ = attributes(h);
        let _ = meta_content(h, &["og:title"]);
        let _ = media_sources(h);
        let _ = json_ld(h);
        let _ = title(h);
    }
}
