//! Bluesky video posts (`bsky.app/profile/HANDLE/post/ID`, `at://` URIs),
//! ported from yt-dlp's `bluesky.py` (`BlueskyIE`). The public AppView API
//! returns the post thread; the video is the original blob on the author's
//! PDS (a direct MP4) plus the HLS playlist. Link-card embeds are delegated to
//! the extractor for the linked page; lists and feeds are not ported.

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{Fetcher, Request};
use crate::model::Extracted;
use crate::scrape::{
    finish, format_from_url, get_json, json_get, new_info, str_at, url_or_none,
};
use crate::url::{percent_encode, Url};
use crate::util::unified_date;
use serde_json::Value;

/// Bluesky post URLs.
pub struct Bluesky;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: Bluesky = Bluesky;

const KEY: &str = "Bluesky";

/// `(handle, post id)` per yt-dlp's `_VALID_URL`s.
pub fn handle_and_id(url: &Url) -> Option<(String, String)> {
    let s = url.to_string();
    let web = crate::re!(r"^https?://(?:www\.)?(?:bsky\.app|main\.bsky\.dev)/profile/([\w.:%-]+)/post/(\w+)");
    let at = crate::re!(r"^at://([\w.:%-]+)/app\.bsky\.feed\.post/(\w+)");
    let c = web.captures(&s).or_else(|| at.captures(&s))?;
    Some((c[1].to_string(), c[2].to_string()))
}

fn service_endpoint(fetcher: &dyn Fetcher, did: &str) -> String {
    let url = match did.strip_prefix("did:web:") {
        Some(host) => format!("https://{host}/.well-known/did.json"),
        None => format!("https://plc.directory/{did}"),
    };
    get_json(fetcher, &Request::get(url))
        .ok()
        .and_then(|doc| {
            doc.get("service")?
                .as_array()?
                .iter()
                .filter(|s| str_at(s, &["type"]).as_deref() == Some("AtprotoPersonalDataServer"))
                .find_map(|s| str_at(s, &["serviceEndpoint"]).and_then(|u| url_or_none(&u)))
        })
        .unwrap_or_else(|| "https://bsky.social".to_string())
}

/// Where the embed view and the record's embed live inside a post-like object.
struct Paths<'a> {
    embed: &'a [&'a str],
    record: &'a [&'a str],
    record_sub: &'a [&'a str],
}

fn at<'a>(root: &'a Value, parts: &[&[&str]], tail: &[&str]) -> Option<&'a Value> {
    let path: Vec<&str> = parts.iter().flat_map(|p| p.iter().copied()).chain(tail.iter().copied()).collect();
    json_get(root, &path)
}

fn truncate_title(text: &str) -> String {
    let flat = text.replace('\n', " ");
    // yt-dlp's `truncate_string(left=72)`: 69 characters and an ellipsis.
    if flat.chars().count() > 72 {
        format!("{}...", flat.chars().take(69).collect::<String>())
    } else {
        flat
    }
}

fn extract_one(
    ctx: &Context<'_>,
    root: &Value,
    post_id: &str,
    p: &Paths<'_>,
) -> (Option<String>, Option<crate::model::Info>) {
    let external = at(root, &[p.record, p.record_sub], &["external", "uri"])
        .or_else(|| at(root, &[p.embed], &["external", "uri"]))
        .and_then(Value::as_str)
        .and_then(url_or_none);
    let Some(playlist) = at(root, &[p.embed], &["playlist"]).and_then(Value::as_str).and_then(url_or_none) else {
        return (external, None);
    };
    let mut formats = crate::scrape::hls_formats(ctx.fetcher, &playlist, "hls", false);
    let cid = at(root, &[p.embed], &["cid"])
        .and_then(Value::as_str)
        .or_else(|| at(root, &[p.record, p.record_sub], &["video", "ref", "$link"]).and_then(Value::as_str));
    let did = str_at(root, &["author", "did"]);
    if let (Some(did), Some(cid)) = (&did, cid) {
        let endpoint = service_endpoint(ctx.fetcher, did);
        let url = format!(
            "{endpoint}/xrpc/com.atproto.sync.getBlob?did={}&cid={}",
            percent_encode(did),
            percent_encode(cid)
        );
        let mut f = format_from_url("blob", &url);
        f.ext = at(root, &[p.record, p.record_sub], &["video", "mimeType"])
            .and_then(Value::as_str)
            .and_then(|m| super::generic::ext_from_mime(m))
            .unwrap_or("mp4")
            .to_string();
        f.width = at(root, &[p.embed], &["aspectRatio", "width"]).and_then(|v| v.as_u64()).and_then(|w| u32::try_from(w).ok());
        f.height = at(root, &[p.embed], &["aspectRatio", "height"]).and_then(|v| v.as_u64()).and_then(|h| u32::try_from(h).ok());
        f.filesize = at(root, &[p.record, p.record_sub], &["video", "size"]).and_then(Value::as_u64);
        formats.push(f);
    }
    let id = str_at(root, &["uri"])
        .and_then(|u| u.rsplit('/').next().map(str::to_string))
        .unwrap_or_else(|| post_id.to_string());
    let text = at(root, &[p.record], &["text"]).and_then(Value::as_str).unwrap_or("");
    let title = if text.is_empty() { id.clone() } else { truncate_title(text) };
    let mut info = new_info("Bluesky", KEY, &id, &title, "");
    info.formats = formats;
    info.thumbnail = at(root, &[p.embed], &["thumbnail"]).and_then(Value::as_str).and_then(url_or_none);
    info.description = Some(text.to_string()).filter(|t| !t.is_empty());
    info.uploader = str_at(root, &["author", "displayName"]);
    info.upload_date = str_at(root, &["indexedAt"]).and_then(|d| unified_date(&d));
    (external, Some(info))
}

impl Extractor for Bluesky {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        handle_and_id(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        let (handle, id) = handle_and_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let uri = format!("at://{handle}/app.bsky.feed.post/{id}");
        let api = format!(
            "https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?uri={}&depth=0&parentHeight=0",
            percent_encode(&uri)
        );
        let thread = get_json(ctx.fetcher, &Request::get(api))?;
        let post = json_get(&thread, &["thread", "post"])
            .filter(|p| p.is_object())
            .ok_or_else(|| Error::extractor(KEY, "Unable to find the post in the API answer"))?;
        let nested = json_get(post, &["embed", "record", "record"])
            .or_else(|| json_get(post, &["embed", "record"]))
            .filter(|n| n.is_object());
        let mut externals = Vec::new();
        let mut videos = Vec::new();
        let attempts: [(&Value, Paths<'_>); 3] = [
            (post, Paths { embed: &["embed"], record: &["record"], record_sub: &["embed"] }),
            (post, Paths { embed: &["embed", "media"], record: &["record"], record_sub: &["embed", "media"] }),
            (nested.unwrap_or(&Value::Null), Paths { embed: &["embeds", "0"], record: &["value"], record_sub: &["embed"] }),
        ];
        for (root, paths) in &attempts {
            let (ext, vid) = extract_one(ctx, root, &id, paths);
            externals.extend(ext);
            videos.extend(vid);
        }
        let Some(mut info) = videos.into_iter().next() else {
            return match externals.into_iter().next() {
                Some(link) => crate::scrape::delegate(ctx, KEY, &link),
                None => Err(Error::extractor(KEY, "No video could be found in this post")),
            };
        };
        info.webpage_url = format!("https://bsky.app/profile/{handle}/post/{id}");
        finish(KEY, info)
    }
}
