//! Channels, playlists, hashtags and searches (`-p`): flat entry lists.
//!
//! Ported from yt-dlp's `_tab.py` / `_search.py`, but instead of mirroring every renderer path,
//! entries are found by walking the selected tab's JSON for the renderers that describe a
//! video or playlist (`videoRenderer`, `playlistVideoRenderer`, `lockupViewModel`,
//! `shortsLockupViewModel`, ...). The video website reshuffles the wrappers around them every few
//! months; the renderers themselves change far less.
//!
//! # Flow
//!
//! 1. [`extract`] maps a [`Target`] to a page URL (a bare channel gets its `/videos` tab,
//!    see [`with_default_tab`]).
//! 2. The page is fetched and its `ytInitialData` parsed ([`parse_listing`]); an ERROR alert
//!    ([`error_alert`]) such as "This channel does not exist." becomes an error, and a
//!    requested tab the channel lacks is reported by name.
//! 3. The selected tab's subtree is walked in document order. Shelves (shorts rows, "people
//!    also watched") are skipped so they are not mistaken for hits. Entries are
//!    de-duplicated by id.
//! 4. While fewer than `max` entries are known and a continuation token was met, the next page
//!    is fetched with the web client (`browse`, or `search` for result pages), up to 20 extra
//!    pages. A failed continuation just ends the list.
//!
//! The resulting [`Playlist`] has the extractor name `YoutubeTab` (or `YoutubeSearchURL`) and
//! the channel, playlist, hashtag or query as title.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::youtube::tab::{requested_tab, with_default_tab};
//!
//! assert_eq!(
//!     with_default_tab("https://www.youtube.com/@SomeChannel"),
//!     "https://www.youtube.com/@SomeChannel/videos"
//! );
//! // A tab that is already named is left alone.
//! assert_eq!(
//!     with_default_tab("https://www.youtube.com/@SomeChannel/shorts"),
//!     "https://www.youtube.com/@SomeChannel/shorts"
//! );
//! assert_eq!(requested_tab("https://www.youtube.com/channel/UCabc/streams").as_deref(), Some("streams"));
//! ```

use super::clients;
use super::ids::Target;
use super::jv;
use super::page;
use crate::error::{Error, Result};
use crate::http::Fetcher;
use crate::model::{Entry, Playlist};
use crate::url::Url;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Extractor name used in error lines.
const KEY: &str = "youtube";

/// Adds the default `/videos` tab to a bare channel URL (`/@x`, `/channel/UC..`,
/// `/c/x`, `/user/x`, `/x`), as yt-dlp does. Other URLs are returned as is.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::tab::with_default_tab;
///
/// assert_eq!(
///     with_default_tab("https://www.youtube.com/channel/UCabcdef"),
///     "https://www.youtube.com/channel/UCabcdef/videos"
/// );
/// // Hashtag pages are not channels.
/// let tag = "https://www.youtube.com/hashtag/rust";
/// assert_eq!(with_default_tab(tag), tag);
/// ```
///
/// Only channel-like URLs should be passed: any other single-segment path (such as
/// `/playlist`) is treated as a legacy channel name, so [`extract`] never calls this for
/// playlists.
pub fn with_default_tab(url: &str) -> String {
    let Ok(mut u) = Url::parse(url) else {
        return url.to_string();
    };
    let segs: Vec<&str> = u.path.split('/').filter(|s| !s.is_empty()).collect();
    let bare = match segs.first().map(|s| s.to_ascii_lowercase()) {
        Some(f) if f.starts_with('@') => segs.len() == 1,
        Some(f) if matches!(f.as_str(), "channel" | "c" | "user") => segs.len() == 2,
        Some(f) if f == "hashtag" => false,
        Some(_) => segs.len() == 1,
        None => false,
    };
    if bare {
        u.path = format!("{}/videos", u.path.trim_end_matches('/'));
    }
    u.to_string()
}

/// The tab segment a channel URL asks for (`videos`, `shorts`, `streams`...), lower-cased;
/// `None` for a bare channel, a playlist, a hashtag or a search.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::tab::requested_tab;
///
/// assert_eq!(requested_tab("https://www.youtube.com/@x/shorts").as_deref(), Some("shorts"));
/// assert_eq!(requested_tab("https://www.youtube.com/@x"), None);
/// ```
pub fn requested_tab(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    let segs: Vec<&str> = u.path.split('/').filter(|s| !s.is_empty()).collect();
    let first = segs.first()?.to_ascii_lowercase();
    if matches!(first.as_str(), "playlist" | "hashtag" | "results") {
        return None;
    }
    let idx = if matches!(first.as_str(), "channel" | "c" | "user") { 2 } else { 1 };
    segs.get(idx).map(|s| s.to_ascii_lowercase())
}

/// Flat listing for a non-video target.
///
/// # Errors
/// [`Error::Extractor`] for pages the video website reports as missing/private,
/// [`Error::Parse`] when the page carries no recognizable data.
pub fn extract(fetcher: &dyn Fetcher, target: &Target, max: usize) -> Result<Playlist> {
    match target {
        Target::Tab(url) => extract_page(fetcher, &with_default_tab(url), max, "YoutubeTab"),
        Target::Playlist(id) => extract_page(
            fetcher,
            &format!("https://www.youtube.com/playlist?list={id}"),
            max,
            "YoutubeTab",
        ),
        Target::Search(q) => {
            let url = format!(
                "https://www.youtube.com/results?search_query={}",
                crate::url::percent_encode(q)
            );
            let mut p = extract_page(fetcher, &url, max, "YoutubeSearchURL")?;
            p.title = q.clone();
            Ok(p)
        }
        Target::Video(_) => Err(Error::Unsupported("a video URL is not a playlist".into())),
    }
}

/// Fetches one listing page and parses it; HTTP errors are [`Error::Http`].
fn extract_page(fetcher: &dyn Fetcher, url: &str, max: usize, extractor: &str) -> Result<Playlist> {
    let resp = fetcher.fetch(&page::web_request(url))?;
    if resp.status >= 400 {
        return Err(Error::Http {
            status: resp.status,
            url: crate::util::truncate_for_log(url, 200),
        });
    }
    let html = resp.text();
    let data = page::initial_data(&html)
        .ok_or_else(|| Error::Parse("YouTube page carries no initial data".into()))?;
    parse_listing(fetcher, &page::page_ytcfg(&html), &data, url, max, extractor)
}

/// Turns a page's initial data (plus continuations fetched on demand) into a
/// playlist. Public so tests can feed recorded pages.
///
/// # Errors
/// [`Error::Extractor`] when the video website shows an error alert; [`Error::Parse`] when
/// there are no entries and no recognizable structure.
pub fn parse_listing(
    fetcher: &dyn Fetcher,
    ytcfg: &Value,
    data: &Value,
    url: &str,
    max: usize,
    extractor: &str,
) -> Result<Playlist> {
    if let Some(alert) = error_alert(data) {
        return Err(Error::extractor(KEY, alert));
    }
    let selected = selected_tab(data);
    if let (Some(want), Some(tab)) = (requested_tab(url), selected.as_ref()) {
        if !tab_matches(tab, &want) {
            return Err(Error::extractor(
                KEY,
                format!("This channel does not have a {want} tab"),
            ));
        }
    }
    let root = content_root(data, selected.as_ref());
    let mut seen = BTreeSet::new();
    let mut entries = Vec::new();
    let mut token = collect(root, &mut entries, &mut seen, max);
    let mut pages = 0;
    while entries.len() < max && pages < 20 {
        let Some(t) = token.take() else { break };
        pages += 1;
        let Some(next) = fetch_continuation(fetcher, ytcfg, &t, url) else {
            break;
        };
        token = collect(&next, &mut entries, &mut seen, max);
    }
    entries.truncate(max);
    if entries.is_empty() && !has_listing_structure(data) {
        return Err(Error::Parse("Unable to recognize tab page".into()));
    }
    Ok(Playlist {
        kind: "playlist".into(),
        title: listing_title(data, selected.as_ref(), url),
        extractor: extractor.into(),
        entries,
    })
}

/// Whether the data has the browse or search skeleton, so an empty list is a real empty
/// channel and not an unrecognised page.
fn has_listing_structure(data: &Value) -> bool {
    data.pointer("/contents/twoColumnBrowseResultsRenderer").is_some()
        || data.pointer("/contents/twoColumnSearchResultsRenderer").is_some()
}

/// The first ERROR alert's text (`This channel does not exist.`), if the page has one.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::tab::error_alert;
/// use serde_json::json;
///
/// let data = json!({"alerts": [{"alertRenderer": {"type": "ERROR", "text": {"simpleText": "This channel does not exist."}}}]});
/// assert_eq!(error_alert(&data).as_deref(), Some("This channel does not exist."));
/// assert_eq!(error_alert(&json!({})), None);
/// ```
pub fn error_alert(data: &Value) -> Option<String> {
    data.get("alerts")?.as_array()?.iter().find_map(|a| {
        let r = a.get("alertRenderer")?;
        (r.get("type").and_then(Value::as_str) == Some("ERROR"))
            .then(|| r.get("text").and_then(jv::text))
            .flatten()
    })
}

/// The tab the video website marks `selected` (the one whose content the page carries).
fn selected_tab(data: &Value) -> Option<Value> {
    data.pointer("/contents/twoColumnBrowseResultsRenderer/tabs")?
        .as_array()?
        .iter()
        .filter_map(|t| t.get("tabRenderer"))
        .find(|t| t.get("selected").and_then(Value::as_bool) == Some(true))
        .cloned()
}

/// Whether the selected tab is the one the URL asked for (`live` is `streams`, `home` is
/// `featured`).
fn tab_matches(tab: &Value, want: &str) -> bool {
    let url = jv::str_at(tab, "/endpoint/commandMetadata/webCommandMetadata/url").unwrap_or("");
    let id = url.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    // Layouts without a tab url cannot be judged, so they are not rejected.
    url.is_empty()
        || id == want
        || (want == "live" && id == "streams")
        || (want == "home" && id == "featured")
}

/// The JSON subtree whose entries belong to the requested listing.
fn content_root<'a>(data: &'a Value, selected: Option<&'a Value>) -> &'a Value {
    if let Some(tab) = selected.and_then(|t| t.get("content")) {
        return tab;
    }
    data.pointer("/contents/twoColumnSearchResultsRenderer/primaryContents")
        .or_else(|| data.get("contents"))
        .unwrap_or(data)
}

/// `Channel - Tab`, the playlist title, or the hashtag, falling back to the URL.
fn listing_title(data: &Value, selected: Option<&Value>, url: &str) -> String {
    if let Some(ch) = jv::str_at(data, "/metadata/channelMetadataRenderer/title") {
        let tab = selected
            .and_then(|t| t.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("");
        return if tab.is_empty() {
            ch.to_string()
        } else {
            format!("{ch} - {}", title_case(tab))
        };
    }
    jv::str_at(data, "/metadata/playlistMetadataRenderer/title")
        .map(str::to_string)
        .or_else(|| jv::text_at(data, "/header/hashtagHeaderRenderer/hashtag"))
        .or_else(|| jv::str_at(data, "/header/pageHeaderRenderer/pageTitle").map(str::to_string))
        .unwrap_or_else(|| url.to_string())
}

/// Capitalises each word (`VIDEOS` and `videos` both read `Videos`).
fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Walks `node` in document order collecting entries; returns the last
/// continuation token met (the pagination token of the list).
fn collect(
    node: &Value,
    out: &mut Vec<Entry>,
    seen: &mut BTreeSet<String>,
    max: usize,
) -> Option<String> {
    let mut token = None;
    walk(node, out, seen, max, &mut token);
    token
}

/// The recursive worker of [`collect`]. Recursion depth follows the JSON nesting, which
/// `serde_json` already bounds (128 levels).
fn walk(
    node: &Value,
    out: &mut Vec<Entry>,
    seen: &mut BTreeSet<String>,
    max: usize,
    token: &mut Option<String>,
) {
    match node {
        Value::Array(items) => {
            for v in items {
                walk(v, out, seen, max, token);
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                match key.as_str() {
                    // Shelves (shorts rows, "people also watched") are not hits.
                    "reelShelfRenderer" | "shelfRenderer" | "horizontalCardListRenderer" => {}
                    "continuationItemRenderer" => {
                        let ptr = "/continuationEndpoint/continuationCommand/token";
                        if let Some(t) = jv::str_at(value, ptr) {
                            *token = Some(t.to_string());
                        }
                    }
                    k if is_video_renderer(k) => push(out, seen, max, video_entry(value)),
                    "lockupViewModel" => push(out, seen, max, lockup_entry(value)),
                    "shortsLockupViewModel" => push(out, seen, max, shorts_entry(value)),
                    "playlistRenderer" | "gridPlaylistRenderer" => {
                        push(out, seen, max, playlist_entry(value));
                    }
                    _ => walk(value, out, seen, max, token),
                }
            }
        }
        _ => {}
    }
}

/// Renderer keys that describe one video.
fn is_video_renderer(key: &str) -> bool {
    matches!(
        key,
        "videoRenderer"
            | "gridVideoRenderer"
            | "playlistVideoRenderer"
            | "playlistPanelVideoRenderer"
            | "compactVideoRenderer"
            | "reelItemRenderer"
    )
}

/// Appends `entry` unless it is a duplicate or the list is full.
fn push(out: &mut Vec<Entry>, seen: &mut BTreeSet<String>, max: usize, entry: Option<Entry>) {
    if let Some(e) = entry {
        if out.len() < max && seen.insert(e.id.clone()) {
            out.push(e);
        }
    }
}

/// The largest image of a `[{url,width,height}]` list (the last wins ties).
fn largest_url(v: &Value, ptr: &str) -> Option<String> {
    let arr = v.pointer(ptr)?.as_array()?;
    arr.iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let url = t.get("url")?.as_str()?;
            let area = jv::u64_at(t, "/width").unwrap_or(0) * jv::u64_at(t, "/height").unwrap_or(0);
            Some(((area, i), url))
        })
        .max_by_key(|(k, _)| *k)
        .map(|(_, u)| u.to_string())
}

/// The canonical watch URL of a video id.
fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// An [`Entry`] with the identity fields set.
fn entry(id: &str, url: String, title: String) -> Entry {
    Entry {
        id: id.to_string(),
        title,
        webpage_url: url.clone(),
        url,
        ..Entry::default()
    }
}

/// A `videoRenderer`-family object as an [`Entry`]: id, title, thumbnail, duration and view count
/// as the renderer shows them. `None` without an id.
fn video_entry(r: &Value) -> Option<Entry> {
    let id = r.get("videoId")?.as_str()?;
    let reel_title = "/navigationEndpoint/reelWatchEndpoint/overlay/reelPlayerOverlayRenderer/reelPlayerHeaderSupportedRenderers/reelPlayerHeaderRenderer/reelTitleText";
    let title = r
        .get("title")
        .and_then(jv::text)
        .or_else(|| r.get("headline").and_then(jv::text))
        .or_else(|| jv::text_at(r, reel_title))
        .unwrap_or_default();
    let overlays = r.get("thumbnailOverlays").and_then(Value::as_array);
    let style = overlays.and_then(|a| {
        a.iter()
            .find_map(|o| jv::str_at(o, "/thumbnailOverlayTimeStatusRenderer/style"))
    });
    let nav = jv::str_at(r, "/navigationEndpoint/commandMetadata/webCommandMetadata/url")
        .unwrap_or("");
    let url = if style == Some("SHORTS") || nav.contains("/shorts/") {
        format!("https://www.youtube.com/shorts/{id}")
    } else {
        watch_url(id)
    };
    let mut e = entry(id, url, title);
    e.thumbnail = largest_url(r, "/thumbnail/thumbnails");
    e.duration = jv::u64_at(r, "/lengthSeconds")
        .or_else(|| {
            let t = r.get("lengthText").and_then(jv::text)?;
            crate::util::parse_duration(&t)
        })
        .or_else(|| {
            overlays?.iter().find_map(|o| {
                let t = jv::text_at(o, "/thumbnailOverlayTimeStatusRenderer/text")?;
                crate::util::parse_duration(&t)
            })
        });
    let views = ["viewCountText", "shortViewCountText", "videoInfo"]
        .iter()
        .find_map(|k| r.get(*k).and_then(jv::text));
    e.view_count = views.as_deref().and_then(views_of);
    e.description = r
        .get("descriptionSnippet")
        .and_then(jv::text)
        .or_else(|| {
            r.get("detailedMetadataSnippets")?
                .as_array()?
                .first()?
                .get("snippetText")
                .and_then(jv::text)
        })
        .filter(|d| !d.is_empty());
    Some(e)
}

/// `449,771,505 views` / `1.2M views` / `No views`; `None` for text that is
/// not a view count (`5 watching`, `2 weeks ago`).
/// View count from text such as `1.2M views`, via [`jv::parse_count`].
fn views_of(text: &str) -> Option<u64> {
    let first = text.split('•').next().unwrap_or(text).trim();
    first
        .to_ascii_lowercase()
        .contains("view")
        .then(|| jv::parse_count(first))
        .flatten()
}

/// A `lockupViewModel` (the newer card layout) as a video or playlist [`Entry`].
fn lockup_entry(v: &Value) -> Option<Entry> {
    let id = v.get("contentId")?.as_str()?;
    let kind = v.get("contentType").and_then(Value::as_str).unwrap_or("");
    let title = jv::str_at(v, "/metadata/lockupMetadataViewModel/title/content")
        .unwrap_or_default()
        .to_string();
    match kind {
        "LOCKUP_CONTENT_TYPE_VIDEO" => {
            let mut e = entry(id, watch_url(id), title);
            e.thumbnail = largest_url(v, "/contentImage/thumbnailViewModel/image/sources");
            e.duration = lockup_duration(v);
            e.view_count = lockup_views(v);
            Some(e)
        }
        "LOCKUP_CONTENT_TYPE_PLAYLIST"
        | "LOCKUP_CONTENT_TYPE_PODCAST"
        | "LOCKUP_CONTENT_TYPE_SHOW"
        | "LOCKUP_CONTENT_TYPE_COURSE" => {
            let url = format!("https://www.youtube.com/playlist?list={id}");
            let mut e = entry(id, url, title);
            e.thumbnail = largest_url(
                v,
                "/contentImage/collectionThumbnailViewModel/primaryThumbnail/thumbnailViewModel/image/sources",
            );
            Some(e)
        }
        _ => None,
    }
}

/// The duration badge of a lockup, as seconds.
fn lockup_duration(v: &Value) -> Option<u64> {
    let overlays = v
        .pointer("/contentImage/thumbnailViewModel/overlays")?
        .as_array()?;
    overlays.iter().find_map(|o| {
        let badges = o
            .pointer("/thumbnailBottomOverlayViewModel/badges")
            .or_else(|| o.pointer("/thumbnailOverlayBadgeViewModel/thumbnailBadges"))?
            .as_array()?;
        badges.iter().find_map(|b| {
            let text = jv::str_at(b, "/thumbnailBadgeViewModel/text")?;
            crate::util::parse_duration(text)
        })
    })
}

/// The view count in a lockup's metadata rows.
fn lockup_views(v: &Value) -> Option<u64> {
    let ptr = "/metadata/lockupMetadataViewModel/metadata/contentMetadataViewModel/metadataRows";
    v.pointer(ptr)?.as_array()?.iter().find_map(|row| {
        row.get("metadataParts")?.as_array()?.iter().find_map(|p| {
            let content = jv::str_at(p, "/text/content")?;
            let label = jv::str_at(p, "/accessibilityLabel").unwrap_or("");
            let is_views = label.to_ascii_lowercase().contains("view")
                || content.to_ascii_lowercase().contains("view");
            is_views.then(|| jv::parse_count(content)).flatten()
        })
    })
}

/// A `shortsLockupViewModel` as an [`Entry`].
fn shorts_entry(v: &Value) -> Option<Entry> {
    let id = jv::str_at(v, "/onTap/innertubeCommand/reelWatchEndpoint/videoId")?;
    let title = jv::str_at(v, "/overlayMetadata/primaryText/content")
        .unwrap_or_default()
        .to_string();
    let mut e = entry(id, format!("https://www.youtube.com/shorts/{id}"), title);
    e.thumbnail = largest_url(v, "/thumbnailViewModel/thumbnailViewModel/image/sources")
        .or_else(|| largest_url(v, "/thumbnail/sources"));
    e.view_count = jv::str_at(v, "/overlayMetadata/secondaryText/content").and_then(views_of);
    Some(e)
}

/// A playlist card as an [`Entry`] pointing at the playlist page.
fn playlist_entry(r: &Value) -> Option<Entry> {
    let id = r.get("playlistId")?.as_str()?;
    let title = r.get("title").and_then(jv::text).unwrap_or_default();
    let url = format!("https://www.youtube.com/playlist?list={id}");
    let mut e = entry(id, url, title);
    e.thumbnail = largest_url(r, "/thumbnails/0/thumbnails")
        .or_else(|| largest_url(r, "/thumbnail/thumbnails"));
    Some(e)
}

/// Fetches the next page of a listing with the web client.
fn fetch_continuation(
    fetcher: &dyn Fetcher,
    ytcfg: &Value,
    token: &str,
    page_url: &str,
) -> Option<Value> {
    let endpoint = if page_url.contains("/results") { "search" } else { "browse" };
    let context = ytcfg
        .get("INNERTUBE_CONTEXT")
        .cloned()
        .unwrap_or_else(|| clients::WEB.context());
    let version = ytcfg
        .get("INNERTUBE_CONTEXT_CLIENT_VERSION")
        .and_then(Value::as_str)
        .or_else(|| jv::str_at(&context, "/client/clientVersion"))
        .unwrap_or(clients::WEB.version)
        .to_string();
    let visitor = ytcfg
        .get("VISITOR_DATA")
        .and_then(Value::as_str)
        .or_else(|| jv::str_at(&context, "/client/visitorData"));
    let body = json!({ "context": context, "continuation": token });
    let req = clients::WEB
        .api_request(endpoint, &body, visitor)
        .header("X-YouTube-Client-Version", &version)
        .header("Cookie", page::COOKIES);
    let resp = fetcher.fetch(&req).ok()?;
    if resp.status >= 400 {
        return None;
    }
    let data: Value = serde_json::from_slice(&resp.body).ok()?;
    continuation_items(&data)
}

/// The items of a continuation response, wherever the video website put them.
fn continuation_items(data: &Value) -> Option<Value> {
    let mut items = Vec::new();
    for key in ["onResponseReceivedActions", "onResponseReceivedCommands"] {
        for action in data.get(key).and_then(Value::as_array).into_iter().flatten() {
            for act in ["appendContinuationItemsAction", "reloadContinuationItemsCommand"] {
                if let Some(list) = action.pointer(&format!("/{act}/continuationItems")) {
                    items.push(list.clone());
                }
            }
        }
    }
    if let Some(c) = data.get("continuationContents") {
        items.push(c.clone());
    }
    (!items.is_empty()).then_some(Value::Array(items))
}
