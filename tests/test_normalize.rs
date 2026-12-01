//! YouTube channel URL normalization, ported from telluride.py.

use telluride::normalize::normalize_youtube_channel_url as norm;

/// Bare channel URLs point at the Videos tab.
#[test]
fn test_bare_channel_urls_get_videos_tab() {
    assert_eq!(
        norm("https://www.youtube.com/@frostwire"),
        "https://www.youtube.com/@frostwire/videos"
    );
    assert_eq!(
        norm("https://www.youtube.com/@frostwire/"),
        "https://www.youtube.com/@frostwire/videos"
    );
    assert_eq!(
        norm("https://www.youtube.com/channel/UC123"),
        "https://www.youtube.com/channel/UC123/videos"
    );
}

/// Query and fragment survive (`?si=...` must not end up in the path).
#[test]
fn test_query_and_fragment_are_kept() {
    assert_eq!(
        norm("https://www.youtube.com/@x?si=abc#f"),
        "https://www.youtube.com/@x/videos?si=abc#f"
    );
}

/// URLs that already name content are untouched.
#[test]
fn test_content_urls_unchanged() {
    for u in [
        "https://www.youtube.com/watch?v=abc",
        "https://www.youtube.com/playlist?list=PL1",
        "https://www.youtube.com/@x/shorts",
        "https://www.youtube.com/@x/streams",
        "https://www.youtube.com/live/abc",
    ] {
        assert_eq!(norm(u), u);
    }
}

/// Other sites and invalid URLs are untouched.
#[test]
fn test_other_hosts_unchanged() {
    assert_eq!(norm("https://vimeo.com/123"), "https://vimeo.com/123");
    assert_eq!(norm("youtube.com/@x"), "youtube.com/@x");
}
