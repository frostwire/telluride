//! URL normalization applied before extraction, ported from `telluride.py`.
//!
//! yt-dlp lists a bare video website channel URL (`/@name`) as a set of *tabs*
//! (Videos, Shorts, Live, ...), which is not what a user who pastes a channel
//! wants: they want the uploads. [`normalize_youtube_channel_url`] points such
//! a URL at the Videos tab before [`app::extract_playlist`](crate::app::extract_playlist)
//! hands it to an extractor, and [`TAB_IDS`] lets the playlist cleaner drop
//! the tab pseudo-entries that still slip through.

use crate::url::Url;

/// Path segments that already name content: a URL containing one is left alone.
const CONTENT_SEGMENTS: &[&str] = &["videos", "streams", "shorts", "playlist", "watch", "live"];

/// Points a bare video website channel URL (`/@name`, `/channel/ID`) at its Videos
/// tab, keeping query and fragment. Every other URL is returned unchanged:
/// other hosts, unparsable input, and video website URLs that already contain a
/// content segment (`videos`, `streams`, `shorts`, `playlist`, `watch`, `live`).
///
/// Never fails and never panics: when in doubt the input comes back as given.
///
/// # Examples
///
/// ```
/// use telluride::normalize::normalize_youtube_channel_url as norm;
///
/// assert_eq!(
///     norm("https://www.youtube.com/@RickAstleyYT"),
///     "https://www.youtube.com/@RickAstleyYT/videos"
/// );
/// // Already a tab, a watch page, or another site: unchanged.
/// assert_eq!(norm("https://www.youtube.com/@x/shorts"), "https://www.youtube.com/@x/shorts");
/// assert_eq!(norm("https://vimeo.com/channels/staffpicks"), "https://vimeo.com/channels/staffpicks");
/// assert_eq!(norm("not a url"), "not a url");
/// ```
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

/// Ids of the channel tabs, which yt-dlp lists as pseudo-entries of a
/// channel playlist. [`app::clean_entries`](crate::app::clean_entries) drops
/// entries whose id is one of these, so a channel listing shows videos only.
///
/// # Examples
///
/// ```
/// use telluride::normalize::TAB_IDS;
///
/// assert!(TAB_IDS.contains(&"shorts"));
/// assert!(!TAB_IDS.contains(&"dQw4w9WgXcQ"));
/// ```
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
