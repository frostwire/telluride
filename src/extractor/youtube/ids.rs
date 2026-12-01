//! URL shapes and ids: which YouTube page is this, and what is its id.
//!
//! Ported from the `_VALID_URL` patterns of yt-dlp's `YoutubeIE`,
//! `YoutubeTabIE`, `YoutubePlaylistIE` and `YoutubeSearchURLIE`, written as
//! plain path logic instead of one giant regex (faster and fuzzable).

use crate::url::Url;

/// What a YouTube URL points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// One video (watch, shorts, embed, youtu.be, music, live).
    Video(String),
    /// A playlist by id (`playlist?list=`).
    Playlist(String),
    /// A channel or tab page: `@handle`, `/channel/UC..`, `/c/..`, `/user/..`,
    /// a legacy `/name`, `/hashtag/x`. Holds the normalized page URL.
    Tab(String),
    /// A search results page (`results?search_query=`).
    Search(String),
}

/// First path segments that are YouTube site features, never channel names
/// (yt-dlp's `_RESERVED_NAMES`).
const RESERVED: &[&str] = &[
    "channel",
    "c",
    "user",
    "playlist",
    "watch",
    "w",
    "v",
    "embed",
    "e",
    "live",
    "watch_popup",
    "clip",
    "shorts",
    "movies",
    "results",
    "search",
    "shared",
    "hashtag",
    "trending",
    "explore",
    "feed",
    "feeds",
    "browse",
    "oembed",
    "get_video_info",
    "iframe_api",
    "s",
    "source",
    "storefront",
    "oops",
    "index",
    "account",
    "t",
    "about",
    "upload",
    "signin",
    "logout",
];

/// True for `youtube.com` and its subdomains, `youtube-nocookie.com`,
/// `youtubekids.com`, `youtu.be` and `youtube.googleapis.com`.
pub fn is_youtube_host(url: &Url) -> bool {
    ["youtube.com", "youtube-nocookie.com", "youtubekids.com"]
        .iter()
        .any(|d| url.host_is(d))
        || url.host == "youtu.be"
        || url.host == "youtube.googleapis.com"
}

/// The first 11 characters of `s` when they form a YouTube video id
/// (`[0-9A-Za-z_-]`), like yt-dlp's `(?P<id>[0-9A-Za-z_-]{11})`.
pub fn video_id_prefix(s: &str) -> Option<String> {
    let id: String = s.chars().take(11).collect();
    (id.chars().count() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    .then_some(id)
}

/// A playlist id: known prefixes then 10+ id characters, or `WL`/`LL`/`LM`/`RDMM`
/// (yt-dlp's `_PLAYLIST_ID_RE`).
pub fn is_playlist_id(s: &str) -> bool {
    if matches!(s, "WL" | "LL" | "LM" | "RDMM") {
        return true;
    }
    let tail = ["PL", "LL", "EC", "UU", "FL", "RD", "UL", "TL", "PU", "OLAK5uy_"]
        .iter()
        .find_map(|p| s.strip_prefix(p));
    tail.is_some_and(|t| {
        t.len() >= 10
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// Classifies a URL, or `None` when it is not a YouTube page we handle.
///
/// A `watch?v=ID&list=PL..` URL is a **video**: `-m` wants the video, and
/// that is what `telluride.py` did (`noplaylist`). Use `playlist?list=` for
/// the playlist.
pub fn classify(url: &Url) -> Option<Target> {
    if !is_youtube_host(url) {
        return None;
    }
    if url.host == "youtu.be" {
        let seg = first_segment(url)?;
        return video_id_prefix(&seg).map(Target::Video);
    }
    let segs: Vec<String> = url
        .path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(crate::url::percent_decode)
        .collect();
    let first = segs.first().map(String::as_str).unwrap_or("");
    let first_lower = first.to_ascii_lowercase();
    match first_lower.as_str() {
        "watch" | "watch_popup" | "movie" | "watch.php" | "" => watch_target(url),
        "embed" | "v" | "e" | "shorts" | "live" => {
            let second = segs.get(1)?;
            if second == "videoseries" {
                return url.query_param("list").filter(|l| is_playlist_id(l)).map(Target::Playlist);
            }
            video_id_prefix(second).map(Target::Video)
        }
        "playlist" => url
            .query_param("list")
            .filter(|l| is_playlist_id(l))
            .map(Target::Playlist),
        "results" | "search" => form_param(url, "search_query")
            .filter(|q| !q.trim().is_empty())
            .map(|q| Target::Search(q.trim().to_string())),
        "channel" | "c" | "user" | "browse" => segs.get(1).map(|_| Target::Tab(tab_url(url))),
        "hashtag" => segs.get(1).map(|_| Target::Tab(tab_url(url))),
        _ if first.starts_with('@') && first.len() > 1 => Some(Target::Tab(tab_url(url))),
        _ if RESERVED.contains(&first_lower.as_str()) => None,
        // Legacy custom URL: youtube.com/name (and /name/videos).
        _ => Some(Target::Tab(tab_url(url))),
    }
}

/// A query parameter decoded as a form value (`+` is a space).
fn form_param(url: &Url, key: &str) -> Option<String> {
    url.query.as_deref()?.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (crate::url::form_decode(k) == key).then(|| crate::url::form_decode(v))
    })
}

fn first_segment(url: &Url) -> Option<String> {
    url.path
        .split('/')
        .find(|s| !s.is_empty())
        .map(crate::url::percent_decode)
}

/// `/watch?v=ID`, `/?v=ID`, `#!v=ID`, or a bare `watch?list=`.
fn watch_target(url: &Url) -> Option<Target> {
    let from_fragment = || {
        url.fragment.as_deref().and_then(|f| {
            f.trim_start_matches('!')
                .split(['&', ';'])
                .find_map(|kv| kv.strip_prefix("v="))
                .and_then(video_id_prefix)
        })
    };
    if let Some(id) = url
        .query_param("v")
        .and_then(|v| video_id_prefix(&v))
        .or_else(from_fragment)
    {
        return Some(Target::Video(id));
    }
    url.query_param("list")
        .filter(|l| is_playlist_id(l))
        .map(Target::Playlist)
}

/// The page URL for a channel/tab target: always `https://www.youtube.com`
/// (music/m/kids hosts are redirected to the main site), fragment dropped.
fn tab_url(url: &Url) -> String {
    let mut u = url.clone();
    u.scheme = "https".into();
    u.host = "www.youtube.com".into();
    u.port = None;
    u.fragment = None;
    u.to_string()
}

/// The video id of any video URL shape, or `None`.
pub fn extract_id(url: &str) -> Option<String> {
    match classify(&Url::parse(url).ok()?)? {
        Target::Video(id) => Some(id),
        _ => None,
    }
}

/// The 8+ hex-digit id of a player URL such as
/// `/s/player/b485e332/player_es6.vflset/en_US/base.js`.
pub fn player_id(player_url: &str) -> Option<String> {
    let rest = &player_url[player_url.find("/s/player/")? + "/s/player/".len()..];
    let id = &rest[..rest.find('/')?];
    (id.len() >= 8 && id.chars().all(|c| c.is_ascii_hexdigit())).then(|| id.to_string())
}

/// The path after `/s/player/<id>/` (the "variant"), e.g.
/// `player_es6.vflset/en_US/base.js`.
pub fn player_variant(player_url: &str) -> Option<String> {
    let id = player_id(player_url)?;
    let marker = format!("/s/player/{id}/");
    let rest = &player_url[player_url.find(&marker)? + marker.len()..];
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    (end > 0).then(|| rest[..end].to_string())
}

/// The `signatureTimestamp` (`sts`) a player script declares.
pub fn signature_timestamp(player_js: &str) -> Option<u64> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"(?:signatureTimestamp|sts)\s*:\s*([0-9]{5})").expect("valid regex")
    });
    re.captures(player_js)?.get(1)?.as_str().parse().ok()
}
