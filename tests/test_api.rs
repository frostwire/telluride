//! The embedder API (`telluride::api`) used by the Android JNI layer.

mod common;
use common::{fixture, MockFetcher};
use serde_json::Value;
use telluride::api::{error_json, query_playlist_json, query_video_json, version};

/// A direct media URL answers JSON without any request.
#[test]
fn test_query_video_json_for_a_direct_link() {
    let f = MockFetcher::new();
    let text = query_video_json(&f, "https://cdn.example.com/a/b.mp4").unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["formats"][0]["url"], "https://cdn.example.com/a/b.mp4");
    assert!(f.requested().is_empty());
}

/// A percent-encoded whole URL (as the Python API tolerated) is decoded first.
#[test]
fn test_query_video_json_decodes_a_percent_encoded_url() {
    let f = MockFetcher::new();
    let text = query_video_json(&f, "https%3A%2F%2Fcdn.example.com%2Fa%2Fb.mp4").unwrap();
    assert!(text.contains("https://cdn.example.com/a/b.mp4"));
}

/// Failures are `None`, exactly like the Python function returning None.
#[test]
fn test_query_video_json_is_none_on_error() {
    assert!(query_video_json(&MockFetcher::new(), "https://example.com/missing").is_none());
    assert!(query_video_json(&MockFetcher::offline(), "https://example.com/x").is_none());
    assert!(query_video_json(&MockFetcher::new(), "garbage").is_none());
}

/// The output is compact (one line) JSON with the keys the courier parses.
#[test]
fn test_query_video_json_is_compact_and_complete() {
    let f = MockFetcher::new()
        .page("https://s.example.com/w", &fixture("generic/og_video.html"))
        .route(
            "https://cdn.example.com/v/sunset.mp4",
            206,
            "video/mp4",
            vec![0],
        );
    let text = query_video_json(&f, "https://s.example.com/w").unwrap();
    assert!(!text.contains('\n'));
    let v: Value = serde_json::from_str(&text).unwrap();
    for k in ["id", "title", "ext", "extractor", "webpage_url", "formats"] {
        assert!(v.get(k).is_some(), "{k}");
    }
}

/// A playlist answer has the documented shape.
#[test]
fn test_query_playlist_json_shape() {
    let f = MockFetcher::new().page("https://s.example.com/w", &fixture("generic/og_video.html"));
    let v: Value =
        serde_json::from_str(&query_playlist_json(&f, "https://s.example.com/w")).unwrap();
    assert_eq!(v["type"], "playlist");
    assert!(v["entries"].is_array());
}

/// Playlist failures are an error object, never `None` and never a panic.
#[test]
fn test_query_playlist_json_error_object() {
    let v: Value = serde_json::from_str(&query_playlist_json(
        &MockFetcher::new(),
        "https://example.com/missing",
    ))
    .unwrap();
    assert_eq!(v["type"], "error");
    assert!(v["message"].as_str().unwrap().contains("404"));
}

/// Error messages are JSON-escaped (quotes, newlines).
#[test]
fn test_error_json_escapes_the_message() {
    let v: Value = serde_json::from_str(&error_json("bad \"quote\"\nline")).unwrap();
    assert_eq!(v["message"], "bad \"quote\"\nline");
}

/// The version string names the build.
#[test]
fn test_version_mentions_the_build() {
    assert!(version().contains("build 52"));
}

/// A normal URL keeps its percent-escapes: only a wholly encoded URL is decoded.
#[test]
fn test_query_video_json_leaves_the_escapes_of_a_normal_url_alone() {
    let f = MockFetcher::new();
    let text = query_video_json(&f, "https://cdn.example.com/a%20b/c.mp4?q=a%26b").unwrap();
    assert!(
        text.contains("https://cdn.example.com/a%20b/c.mp4?q=a%26b"),
        "{text}"
    );
    assert_eq!(
        telluride::api::unwrap_encoded_url("https%3A%2F%2Fcdn.example.com%2Fa%2Fb.mp4"),
        "https://cdn.example.com/a/b.mp4"
    );
}
