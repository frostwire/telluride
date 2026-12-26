//! The social media website videos, reels, watch pages, posts, group and event videos, and share links.
//!
//! Ported from yt-dlp's `facebook.py` (`FacebookIE`, `FacebookReelIE`,
//! `FacebookPluginsVideoIE`); see `docs/PORTED.tsv`.
//!
//! # URLs handled
//!
//! [`classify`] sorts a URL into a [`Target`]:
//!
//! * [`Target::Video`] - `facebook.com/watch/?v=ID`, `/video.php?v=ID`, `/permalink.php?...`,
//!   `/USER/videos/ID`, `/USER/posts/ID` (numeric or `pfbid...` ids), `/events/...`,
//!   `/groups/G/permalink/ID`, `/groups/G/posts/ID`, `/watchparty/ID`, on any `*.facebook.com`
//!   host;
//! * [`Target::Reel`] - `facebook.com/reel/ID`;
//! * [`Target::Plugin`] - `facebook.com/plugins/video.php?href=https...` (the embedded player;
//!   the post it shows is extracted instead);
//! * [`Target::Redirect`] - `fb.watch/CODE` and `facebook.com/share/v|r|p/CODE`, which redirect
//!   to a video page. These are not yt-dlp URL forms; yt-dlp reaches them through its generic
//!   redirect handling, so the redirect is followed here with a plain GET and the final URL
//!   goes back to the registry.
//!
//! # How it extracts
//!
//! The (logged-out) page carries the video as JSON inside `data-sjs` script blocks. The block
//! holding the *relay prefetched data* has the stream URLs; a second set of blocks has the
//! post's title, owner, description and date. The formats are, worst to best:
//!
//! * progressive `sd` and `hd` MP4s (no resolution known, so ranked below DASH);
//! * DASH representations parsed from the inline manifest, or fetched from the manifest URL;
//! * HLS variants.
//!
//! Every format carries a `facebookexternalhit/1.1` User-Agent (downloads with a browser
//! agent are rate-limited) and a 250 MiB `http_chunk_size` (files above about 500 MB answer 403
//! unless requested in ranges). A page with several videos becomes a [`Playlist`].
//!
//! # Limits and failure modes
//!
//! Not ported: the pre-2023 page formats (`VideoConfig`, bigPipe, tahoe), watch parties,
//! subtitles and the ads library. The social media website shows most posts only to logged-in browsers and
//! Telluride does not log in, so the common failures are explicit:
//!
//! * `This video is only available for registered users` (a login form was served);
//! * `This video is age-restricted and requires authentication`;
//! * `The video is not available, Facebook said: "..."` (the social media website's own interstitial text);
//! * `No video found. Check if this post is accessible in your browser without being
//!   logged-in` (anything else).
//!
//! # What `Info` contains
//!
//! `id`, `title`, `description`, `uploader` (page or person), `view_count`, `thumbnail`,
//! `upload_date`, `duration`, the formats above, and `extractor` `facebook` (the name
//! FrostWire shows after "Cloud:").
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::facebook::{classify, Target};
//! use telluride::url::Url;
//!
//! let watch = Url::parse("https://www.facebook.com/watch/?v=1234567890").unwrap();
//! assert_eq!(classify(&watch), Some(Target::Video("1234567890".into())));
//!
//! let reel = Url::parse("https://www.facebook.com/reel/98765").unwrap();
//! assert_eq!(classify(&reel), Some(Target::Reel("98765".into())));
//!
//! let short = Url::parse("https://fb.watch/abcDEF12/").unwrap();
//! assert_eq!(classify(&short), Some(Target::Redirect));
//!
//! let home = Url::parse("https://www.facebook.com/someone").unwrap();
//! assert_eq!(classify(&home), None);
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::formats::mpd::{parse_mpd, MpdOptions};
use crate::http::{get_ok, Request};
use crate::model::{Entry, Extracted, Format, Playlist};
use crate::scrape::{
    date_from_timestamp, delegate, finish_ordered, hls_formats, json_get, new_info, ranked,
    sort_ranked, str_at, url_or_none, Ranked,
};
use crate::url::Url;
use crate::util::html_unescape;
use serde_json::Value;

/// The extractor for the social media website videos, reels, posts and share links.
pub struct Facebook;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Facebook = Facebook;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "Facebook";
/// yt-dlp's `IE_NAME`, which FrostWire shows after "Cloud:".
const NAME: &str = "facebook";

/// Downloads with a browser User-Agent are rate limited; this one is not.
const MEDIA_USER_AGENT: &str = "facebookexternalhit/1.1";
/// Files above ~500 MB answer 403 unless requested in chunks.
const CHUNK_SIZE: u64 = 250 << 20;

/// What a social media website URL is, as returned by [`classify`].
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A video or post with this id (`1234` or `pfbid...`).
    Video(String),
    /// A reel, which is a video behind another page.
    Reel(String),
    /// The embedded player; the post it shows, URL-decoded.
    Plugin(String),
    /// A short or share link that redirects to a video page.
    Redirect,
}

/// Classifies `url` with yt-dlp's `FacebookIE`, `FacebookReelIE` and `FacebookPluginsVideoIE`
/// patterns, plus `fb.watch` and `/share/` links (which yt-dlp reaches through its generic
/// redirect handling). `None` when `url` is not a social media website video-ish URL (profiles, the home
/// page, other hosts, non-http schemes).
///
/// # Examples
///
/// ```
/// use telluride::extractor::facebook::{classify, Target};
/// use telluride::url::Url;
///
/// let post = Url::parse("https://www.facebook.com/somepage/posts/pfbid02AbC").unwrap();
/// assert_eq!(classify(&post), Some(Target::Video("pfbid02AbC".into())));
///
/// let plugin = Url::parse("https://www.facebook.com/plugins/video.php?href=https%3A%2F%2Fwww.facebook.com%2Fx%2Fvideos%2F1%2F").unwrap();
/// assert!(matches!(classify(&plugin), Some(Target::Plugin(_))));
/// ```
pub fn classify(url: &Url) -> Option<Target> {
    if !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    if url.host == "fb.watch" {
        return crate::re!(r"^/[\w-]+").is_match(&url.path).then_some(Target::Redirect);
    }
    if !crate::re!(r"^(?:[\w-]+\.)?facebook\.com$").is_match(&url.host) {
        return None;
    }
    let full = url.to_string();
    if let Some(c) = crate::re!(r"^https?://[^/]+/reel/(\d+)").captures(&full) {
        return Some(Target::Reel(c[1].to_string()));
    }
    if crate::re!(r"^https?://[^/]+/plugins/video\.php\?.*?\bhref=https").is_match(&full) {
        // yt-dlp takes everything after `href=`; the parameter alone is cleaner
        return url
            .query_param("href")
            .filter(|h| h.starts_with("https"))
            .map(Target::Plugin);
    }
    if let Some(c) = crate::re!(
        r"^https?://[^/]+/(?:[^#]*?#!/)?(?:(?:permalink\.php|video/video\.php|photo\.php|video\.php|video/embed|story\.php|watch(?:/live)?/?)\?(?:.*?)(?:v|video_id|story_fbid)=|[^/]+/videos/(?:[^/]+/)?|[^/]+/posts/|events/(?:[^/]+/)?|groups/[^/]+/(?:permalink|posts)/(?:[\da-f]+/)?|watchparty/)(pfbid[A-Za-z0-9]+|\d+)"
    )
    .captures(&full)
    {
        return Some(Target::Video(c[1].to_string()));
    }
    crate::re!(r"^/share/(?:[vrp]/)?[\w-]+").is_match(&url.path).then_some(Target::Redirect)
}

/// The social media website's GraphQL sometimes gives one object where a list is expected: normalises both (and
/// `null`) to a vector.
fn variadic(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v) if !v.is_null() => vec![v],
        _ => Vec::new(),
    }
}

/// An integer at `path`, accepting JSON numbers and numeric strings.
fn int(v: &Value, path: &[&str]) -> Option<i64> {
    match json_get(v, path)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A float at `path`, accepting JSON numbers and numeric strings.
fn float(v: &Value, path: &[&str]) -> Option<f64> {
    match json_get(v, path)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A string at `path`, unless empty.
fn nonempty_text(v: &Value, path: &[&str]) -> Option<String> {
    str_at(v, path).filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// The page's script blocks
// ---------------------------------------------------------------------------

/// Every `data-sjs` JSON block that matches `pattern` (which captures it),
/// parsed; blocks that are not valid JSON are skipped.
fn script_blocks(page: &str, pattern: &regex::Regex) -> Vec<Value> {
    pattern
        .captures_iter(page)
        .filter_map(|c| serde_json::from_str::<Value>(&c[1]).ok())
        .collect()
}

/// yt-dlp's `extract_relay_prefetched_data`: the first `result.data` object,
/// inside a `RelayPrefetchedStreamCache` entry, that holds a video, event,
/// node(s) or media set.
fn relay_data(v: &Value, depth: u32) -> Option<&Value> {
    if depth > 16 {
        return None;
    }
    match v {
        Value::Array(a) => {
            if a.iter()
                .any(|e| e.as_str().is_some_and(|s| s.starts_with("RelayPrefetchedStreamCache")))
            {
                for inner in a.iter().filter_map(Value::as_array) {
                    for item in inner {
                        let data = json_get(item, &["__bbox", "result", "data"]);
                        if let Some(d) = data.filter(|d| {
                            ["video", "event", "nodes", "node", "mediaset"]
                                .iter()
                                .any(|k| d.get(k).is_some())
                        }) {
                            return Some(d);
                        }
                    }
                }
            }
            a.iter().find_map(|e| relay_data(e, depth + 1))
        }
        Value::Object(m) => m.values().find_map(|e| relay_data(e, depth + 1)),
        _ => None,
    }
}

/// Every `__bbox.result.data` object of the script blocks, in document order
/// (yt-dlp's `post` list).
fn post_data<'a>(v: &'a Value, depth: u32, out: &mut Vec<&'a Value>) {
    if depth > 16 {
        return;
    }
    match v {
        Value::Array(a) => a.iter().for_each(|e| post_data(e, depth + 1, out)),
        Value::Object(m) => {
            if let Some(d) = m.get("__bbox").and_then(|b| json_get(b, &["result", "data"])) {
                if d.is_object() {
                    out.push(d);
                }
            }
            m.values().for_each(|e| post_data(e, depth + 1, out));
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Formats
// ---------------------------------------------------------------------------

/// `sd` and `hd` files carry no resolution, so they rank below DASH
/// (yt-dlp: `qualities(['sd', 'hd'])(id) - 3`).
fn progressive(id: &str, url: &str) -> Ranked {
    let quality = match id {
        "sd" => -3.0,
        "hd" => -2.0,
        _ => -4.0,
    };
    let mut f = crate::scrape::format_from_url(id, url);
    f.ext = "mp4".into();
    f.protocol = Some("https".into());
    ranked(f, Some(quality), None)
}

/// DASH representations of an inline manifest, with the manifest URL as base for relative
/// segment URLs (the page URL when none is given). An unparsable manifest yields nothing.
fn dash_formats(manifest_xml: &str, mpd_url: Option<&str>, page: &Url) -> Vec<Ranked> {
    // yt-dlp unquote_plus()es the manifest; real manifests are plain XML, so
    // only do that when the text does not look like XML already.
    let decoded;
    let xml = if manifest_xml.trim_start().starts_with('<') {
        manifest_xml
    } else {
        decoded = crate::url::form_decode(manifest_xml);
        &decoded
    };
    let base = mpd_url.and_then(|u| Url::parse(u).ok()).unwrap_or_else(|| page.clone());
    let Ok(mpd) = parse_mpd(xml, &base, &MpdOptions { mpd_id: None }) else {
        return Vec::new();
    };
    mpd.usable()
        .map(|f| Ranked {
            format: f.format.clone(),
            extra: f.extra.clone(),
        })
        .collect()
}

/// Downloads a DASH manifest and parses it; a failed download only drops these formats.
fn fetch_dash(ctx: &Context<'_>, url: &str, page: &Url) -> Vec<Ranked> {
    match get_ok(ctx.fetcher, &Request::get(url)) {
        Ok(resp) => dash_formats(&resp.text(), Some(&resp.final_url), page),
        Err(_) => Vec::new(),
    }
}

/// The manifest text of a delivery object (`dash_manifest`, `playlist`,
/// `dash_manifest_xml_string` or `manifest_xml`).
fn manifest_text(v: &Value) -> Option<String> {
    ["dash_manifest", "playlist", "dash_manifest_xml_string", "manifest_xml"]
        .iter()
        .find_map(|k| nonempty_text(v, &[k]))
}

/// Every format of one video object, from the legacy `playable_url*` fields and from the newer
/// `videoDeliveryResponse`, ranked and given the media headers.
fn video_formats(ctx: &Context<'_>, video: &Value, page: &Url) -> Vec<Format> {
    let mut items: Vec<Ranked> = Vec::new();

    // Legacy fields
    let legacy = video
        .get("videoDeliveryLegacyFields")
        .filter(|l| l.is_object())
        .unwrap_or(video);
    for (key, id) in [
        ("playable_url", "sd"),
        ("playable_url_quality_hd", "hd"),
        ("playable_url_dash", "dash"),
        ("browser_native_hd_url", "hd"),
        ("browser_native_sd_url", "sd"),
    ] {
        let Some(url) = nonempty_text(legacy, &[key]) else {
            continue;
        };
        if crate::scrape::determine_ext(&url).as_deref() == Some("mpd") {
            items.extend(fetch_dash(ctx, &url, page));
        } else {
            items.push(progressive(id, &url));
        }
    }
    if let Some(xml) = manifest_text(legacy) {
        items.extend(dash_formats(&xml, str_at(legacy, &["dash_manifest_url"]).and_then(|u| url_or_none(&u)).as_deref(), page));
    }

    // videoDeliveryResponse
    if let Some(delivery) = json_get(video, &["videoDeliveryResponseFragment", "videoDeliveryResponseResult"]) {
        let mpd_urls: Vec<String> = variadic(delivery.get("dash_manifest_urls"))
            .iter()
            .filter_map(|u| str_at(u, &["manifest_url"]).and_then(|u| url_or_none(&u)))
            .collect();
        let manifests: Vec<&Value> = variadic(delivery.get("dash_manifests"))
            .into_iter()
            .filter(|m| nonempty_text(m, &["manifest_xml"]).is_some())
            .collect();
        for (idx, m) in manifests.iter().enumerate() {
            if let Some(xml) = manifest_text(m) {
                items.extend(dash_formats(&xml, mpd_urls.get(idx).map(String::as_str), page));
            }
        }
        if manifests.is_empty() {
            // Only fetch the MPD URLs when the manifests are not already inline.
            for u in &mpd_urls {
                items.extend(fetch_dash(ctx, u, page));
            }
        }
        for prog in variadic(delivery.get("progressive_urls")) {
            let Some(url) = nonempty_text(prog, &["progressive_url"]) else {
                continue;
            };
            let id = str_at(prog, &["metadata", "quality"]).unwrap_or_default().to_lowercase();
            items.push(progressive(&id, &url));
        }
        for h in variadic(delivery.get("hls_playlist_urls")) {
            if let Some(url) = str_at(h, &["hls_playlist_url"]).and_then(|u| url_or_none(&u)) {
                items.extend(
                    hls_formats(ctx.fetcher, &url, "hls", false)
                        .into_iter()
                        .map(|f| ranked(f, None, None)),
                );
            }
        }
    }

    let mut formats = sort_ranked(items, &[]);
    for f in &mut formats {
        f.http_headers
            .insert("User-Agent".into(), MEDIA_USER_AGENT.into());
        f.http_chunk_size = Some(CHUNK_SIZE);
    }
    formats
}

// ---------------------------------------------------------------------------
// Videos found in the relay data
// ---------------------------------------------------------------------------

/// One video found in the relay data.
struct Found {
    /// The video id.
    id: String,
    /// Formats, worst to best.
    formats: Vec<Format>,
    /// Preview image URL.
    thumbnail: Option<String>,
    /// Unix creation time.
    timestamp: Option<i64>,
    /// Length in seconds.
    duration: Option<f64>,
    /// Title (may be empty).
    title: String,
    /// Description.
    description: Option<String>,
}

/// yt-dlp's `parse_graphql_video`.
fn parse_graphql_video(ctx: &Context<'_>, video: &Value, video_id: &str, page: &Url) -> Option<Found> {
    let v_id = str_at(video, &["videoId"])
        .or_else(|| str_at(video, &["id"]))
        .unwrap_or_else(|| video_id.to_string());
    // Reels keep the playable video inside the story.
    let reel = json_get(video, &["creation_story", "short_form_video_context", "playback_video"])
        .filter(|r| r.is_object());
    let merged;
    let video = match reel {
        Some(reel) => {
            let mut story = video.get("creation_story").cloned().unwrap_or(Value::Null);
            story["owner"] = json_get(&story, &["short_form_video_context", "video_owner"])
                .cloned()
                .unwrap_or(Value::Null);
            if let (Some(dst), Some(src)) = (story.as_object_mut(), reel.as_object()) {
                dst.extend(src.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            merged = story;
            &merged
        }
        None => video,
    };
    let formats = video_formats(ctx, video, page);
    if formats.is_empty() {
        return None; // a false positive without any stream
    }
    let description = nonempty_text(video, &["savable_description", "text"]);
    let (title, description) = match nonempty_text(video, &["name"]) {
        Some(name) => (name, description),
        None => (
            description.clone().unwrap_or_else(|| format!("Facebook video #{v_id}")),
            None,
        ),
    };
    Some(Found {
        thumbnail: nonempty_text(video, &["thumbnailImage", "uri"])
            .or_else(|| nonempty_text(video, &["preferred_thumbnail", "image", "uri"])),
        timestamp: int(video, &["publish_time"]).or_else(|| int(video, &["creation_time"])),
        duration: float(video, &["playable_duration_in_ms"])
            .map(|ms| ms / 1000.0)
            .or_else(|| float(video, &["length_in_second"])),
        id: v_id,
        formats,
        title,
        description,
    })
}

fn parse_attachment(
    ctx: &Context<'_>,
    attachment: &Value,
    key: &str,
    video_id: &str,
    page: &Url,
    out: &mut Vec<Found>,
) {
    let Some(media) = attachment.get(key).filter(|m| m.is_object()) else {
        return;
    };
    if str_at(media, &["__typename"]).as_deref() == Some("Video") {
        out.extend(parse_graphql_video(ctx, media, video_id, page));
    }
}

/// Attachments of feed nodes: `comet_sections.content.story[.attached_story]
/// .attachments[*].(styles|style_type_renderer|throwbackStyles|
/// attachment_target_renderer).attachment`.
fn node_attachments(node: &Value) -> Vec<&Value> {
    let story = json_get(node, &["comet_sections", "content", "story"]);
    let mut out = Vec::new();
    for s in [story, story.and_then(|s| s.get("attached_story"))].into_iter().flatten() {
        for att in variadic(s.get("attachments")) {
            for k in ["styles", "style_type_renderer", "throwbackStyles", "attachment_target_renderer"] {
                if let Some(a) = json_get(att, &[k, "attachment"]).filter(|a| a.is_object()) {
                    out.push(a);
                }
            }
        }
    }
    out
}

fn found_videos(ctx: &Context<'_>, data: &Value, video_id: &str, page: &Url) -> Vec<Found> {
    let mut entries = Vec::new();
    let nodes = variadic(data.get("nodes").or_else(|| data.get("node")));
    for attachment in nodes.iter().flat_map(|n| node_attachments(n)) {
        let mut subs: Vec<&Value> = variadic(json_get(attachment, &["all_subattachments", "nodes"]));
        for t in variadic(json_get(attachment, &["target", "attachments"])) {
            if let Some(a) = json_get(t, &["styles", "attachment"]) {
                subs.push(a);
            }
        }
        for n in subs {
            parse_attachment(ctx, n, "media", video_id, page, &mut entries);
        }
        parse_attachment(ctx, attachment, "media", video_id, page, &mut entries);
    }
    for edge in variadic(json_get(data, &["mediaset", "currMedia", "edges"])) {
        parse_attachment(ctx, edge, "node", video_id, page, &mut entries);
    }
    let video = json_get(data, &["event", "cover_media_renderer", "cover_video"])
        .or_else(|| data.get("video"))
        .filter(|v| v.is_object());
    if let Some(video) = video {
        let attachments = json_get(video, &["story", "attachments"])
            .or_else(|| json_get(video, &["creation_story", "attachments"]));
        for attachment in variadic(attachments) {
            parse_attachment(ctx, attachment, "media", video_id, page, &mut entries);
        }
        if entries.is_empty() {
            entries.extend(parse_graphql_video(ctx, video, video_id, page));
        }
    }
    entries
}

// ---------------------------------------------------------------------------
// The page's own metadata
// ---------------------------------------------------------------------------

/// Post-level metadata read from the page's script blocks (takes precedence over the video's).
#[derive(Default)]
struct Meta {
    /// Post title.
    title: String,
    /// Post text.
    description: Option<String>,
    /// Page or person that owns the post.
    uploader: Option<String>,
    /// Unix creation time.
    timestamp: Option<i64>,
    /// Preview image URL.
    thumbnail: Option<String>,
    /// Views, when shown.
    view_count: Option<u64>,
}

/// The first owner object that has a name.
fn named_owner<'a>(candidates: impl Iterator<Item = &'a Value>) -> Option<&'a Value> {
    candidates.into_iter().find(|o| nonempty_text(o, &["name"]).is_some())
}

/// yt-dlp's `extract_metadata`.
fn page_metadata(page: &str, video_id: &str) -> Meta {
    let blocks = script_blocks(page, crate::re!(r"data-sjs>(\{.*?ScheduledServerJS.*?\})</script>"));
    let mut posts: Vec<&Value> = Vec::new();
    blocks.iter().for_each(|b| post_data(b, 0, &mut posts));
    let media: Vec<&Value> = posts
        .iter()
        .flat_map(|p| variadic(p.get("attachments")))
        .filter_map(|a| a.get("media"))
        .filter(|m| {
            str_at(m, &["__typename"]).as_deref() == Some("Video")
                && (str_at(m, &["id"]).as_deref() == Some(video_id)
                    || int(m, &["id"]).is_some_and(|i| i.to_string() == video_id))
        })
        .collect();

    let html = |names: &[&str]| crate::html::meta_content(page, names);
    let title = media.iter().find_map(|m| nonempty_text(m, &["title", "text"]));
    let page_title = title.clone().or_else(|| {
        crate::re!(r#"(?s)<h2\s+[^>]*class="uiHeaderTitle"[^>]*>([^<]*)</h2>"#)
            .captures(page)
            .map(|c| html_unescape(&c[1]).into_owned())
            .filter(|t| !t.is_empty())
            .or_else(|| html(&["og:title", "twitter:title"]))
            .or_else(|| crate::html::title(page))
    });
    let description = media
        .iter()
        .find_map(|m| nonempty_text(m, &["creation_story", "comet_sections", "message", "story", "message", "text"]))
        .or_else(|| html(&["description", "og:description", "twitter:description"]));

    let owner = media
        .iter()
        .find_map(|m| m.get("owner").filter(|o| o.is_object()))
        .or_else(|| {
            named_owner(posts.iter().flat_map(|p| {
                variadic(json_get(p, &["video", "creation_story", "attachments"]))
                    .into_iter()
                    .filter_map(|a| json_get(a, &["media", "owner"]))
            }))
        })
        .or_else(|| named_owner(posts.iter().filter_map(|p| json_get(p, &["video", "owner"]))))
        .or_else(|| {
            named_owner(posts.iter().flat_map(|p| {
                variadic(json_get(p, &["node", "actors"]))
            }))
        })
        .or_else(|| named_owner(posts.iter().filter_map(|p| json_get(p, &["event", "event_creator"]))))
        .or_else(|| {
            named_owner(posts.iter().filter_map(|p| {
                json_get(p, &["video", "creation_story", "short_form_video_context", "video_owner"])
            }))
        });
    let uploader = owner
        .and_then(|o| nonempty_text(o, &["name"]))
        .or_else(|| {
            crate::re!(r#"ownerName\s*:\s*"([^"]+)""#)
                .captures(page)
                .map(|c| c[1].to_string())
        })
        .or_else(|| html(&["og:title"]));

    let timestamp = crate::re!(r#"<abbr[^>]+data-utime=["'](\d+)"#)
        .captures(page)
        .and_then(|c| c[1].parse().ok());
    // some pages carry thumbnail URLs that cannot be fetched (no image extension)
    let thumbnail = html(&["og:image", "twitter:image"])
        .filter(|t| crate::re!(r"\.(?:jpg|png)").is_match(t));
    let view_count = crate::re!(r#"\bviewCount\s*:\s*["']([\d,.]+)"#)
        .captures(page)
        .or_else(|| crate::re!(r#"video_view_count["']\s*:\s*(\d+)"#).captures(page))
        .and_then(|c| c[1].replace([',', '.'], "").parse().ok());

    let cleaned = crate::re!(r"\s*\|\s*Facebook$")
        .replace(title.or(page_title).as_deref().unwrap_or(""), "")
        .into_owned();
    let title = if cleaned.is_empty() {
        let d = description.as_deref().unwrap_or("").replace('\n', " ");
        if d.is_empty() {
            format!("Facebook video #{video_id}")
        } else {
            d
        }
    } else {
        cleaned
    };
    Meta {
        title,
        description,
        uploader,
        timestamp,
        thumbnail,
        view_count,
    }
}

// ---------------------------------------------------------------------------

/// Downloads the page with browser-like headers (minus the User-Agent, which the fetcher
/// supplies). `m.facebook.com` URLs are rewritten to `www.facebook.com` first (yt-dlp does the same, and the
/// reel route below starts on the `m.` watch page).
fn fetch_page(ctx: &Context<'_>, url: &Url) -> Result<String> {
    let mut req = Request::get(url.to_string().replacen("://m.facebook.com/", "://www.facebook.com/", 1));
    for (k, v) in crate::http::std_headers() {
        if !k.eq_ignore_ascii_case("user-agent") {
            req = req.header(&k, &v);
        }
    }
    Ok(get_ok(ctx.fetcher, &req)?.text())
}

/// Explains, in the most specific words the page allows, why it has no video.
fn no_video_error(page: &str) -> Error {
    if let Some(c) = crate::re!(r#"class="[^"]*uiInterstitialContent[^"]*"><div>(.*?)</div>"#).captures(page) {
        return Error::extractor(
            KEY,
            format!("The video is not available, Facebook said: \"{}\"", html_unescape(&c[1])),
        );
    }
    if [">You must log in to continue", "id=\"login_form\"", "id=\"loginbutton\""]
        .iter()
        .any(|p| page.contains(p))
    {
        return Error::extractor(KEY, "This video is only available for registered users");
    }
    if crate::re!(r#""is_age_gated"\s*:\s*true"#).is_match(page) {
        return Error::extractor(KEY, "This video is age-restricted and requires authentication");
    }
    Error::extractor(
        KEY,
        "No video found. Check if this post is accessible in your browser without being logged-in",
    )
}

/// Extracts the video (or playlist of videos) of a post page.
fn extract_video(ctx: &Context<'_>, url: &Url, video_id: &str) -> Result<Extracted> {
    let page = fetch_page(ctx, url)?;
    let relay = script_blocks(
        &page,
        crate::re!(r#"data-sjs>(\{.*?"(?:dash_manifest|playable_url(?:_quality_hd)?).*?\})</script>"#),
    );
    let Some(data) = relay.iter().find_map(|b| relay_data(b, 0)) else {
        return Err(no_video_error(&page));
    };
    let mut entries = found_videos(ctx, data, video_id, url);
    if entries.len() > 1 {
        return Ok(Extracted::Playlist(Playlist {
            kind: "playlist".into(),
            title: video_id.to_string(),
            extractor: NAME.into(),
            entries: entries
                .iter()
                .map(|e| Entry {
                    id: e.id.clone(),
                    title: e.title.clone(),
                    url: format!("https://www.facebook.com/watch/?v={}", e.id),
                    webpage_url: format!("https://www.facebook.com/watch/?v={}", e.id),
                    ..Entry::default()
                })
                .collect(),
        }));
    }
    let found = entries.pop();
    let meta = page_metadata(&page, video_id);
    // yt-dlp merge_dicts(webpage_info, video_info): the page's values come first
    let id = found.as_ref().map_or_else(|| video_id.to_string(), |f| f.id.clone());
    let mut info = new_info(NAME, KEY, &id, &meta.title, &url.to_string());
    info.description = meta
        .description
        .or_else(|| found.as_ref().and_then(|f| f.description.clone()));
    info.uploader = meta.uploader;
    info.view_count = meta.view_count;
    info.thumbnail = found
        .as_ref()
        .and_then(|f| f.thumbnail.clone())
        .or(meta.thumbnail);
    info.upload_date = meta
        .timestamp
        .or_else(|| found.as_ref().and_then(|f| f.timestamp))
        .map(date_from_timestamp);
    info.duration = found
        .as_ref()
        .and_then(|f| f.duration)
        .map(|d| d.round() as u64);
    if let Some(f) = found {
        info.formats = f.formats;
    }
    finish_ordered(KEY, info)
}

/// Follows a short or share link with a GET and extracts the page it leads to.
fn extract_redirect(ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
    // Facebook answers HEAD with 400, so follow the redirect with a GET. It also answers 400 to a
    // browser's User-Agent without the other headers a browser sends (Sec-Fetch-Mode).
    let resp = get_ok(ctx.fetcher, &Request::page(url.to_string()))?;
    let target = Url::parse(&resp.final_url)?;
    if classify(&target) == Some(Target::Redirect) || classify(&target).is_none() {
        return Err(Error::Unsupported(resp.final_url));
    }
    delegate(ctx, KEY, &resp.final_url)
}

impl Extractor for Facebook {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Target::Video(id) => extract_video(ctx, url, &id),
            Target::Reel(id) => {
                // yt-dlp: FacebookIE on the m. watch page
                let page = Url::parse(&format!("https://m.facebook.com/watch/?v={id}&_rdr"))?;
                extract_video(ctx, &page, &id)
            }
            Target::Plugin(href) => delegate(ctx, KEY, &href),
            Target::Redirect => extract_redirect(ctx, url),
        }
    }
}
