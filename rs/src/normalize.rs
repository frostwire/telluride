//! URL normalization applied before extraction, ported from telluride.py.

use crate::url::Url;

const CONTENT_SEGMENTS: &[&str] = &["videos", "streams", "shorts", "playlist", "watch", "live"];

/// Points a bare YouTube channel URL (`/@name`, `/channel/ID`) at its Videos
/// tab, keeping query and fragment. Every other URL is returned unchanged.
pub fn normalize_youtube_channel_url(page_url: &str) -> String {
    if !page_url.to_ascii_lowercase().contains("youtube.com") {
        return page_url.to_string();
    }
    let Ok(mut url) = Url::parse(page_url) else {
        return page_url.to_string();
    };
    let has_content_segment = url
        .path
        .split('/')
        .filter(|s| !s.is_empty())
        .any(|s| CONTENT_SEGMENTS.contains(&s.to_ascii_lowercase().as_str()));
    if has_content_segment {
        return page_url.to_string();
    }
    url.path = format!("{}/videos", url.path.trim_end_matches('/'));
    url.to_string()
}

/// Ids of YouTube channel tabs, which yt-dlp lists as pseudo-entries.
pub const TAB_IDS: &[&str] = &[
    "videos",
    "streams",
    "shorts",
    "live",
    "playlists",
    "community",
    "featured",
    "releases",
    "podcasts",
    "about",
];
