//! Twitch videos (`twitch.tv/videos/ID`, `twitch.tv/CHANNEL/v/ID`) and a
//! channel's video list (`twitch.tv/CHANNEL/videos`), ported from yt-dlp's
//! `twitch.py` (`TwitchVodIE`, `TwitchVideosIE`). Metadata and the playback
//! access token come from GraphQL; the stream is the usher HLS master. Clips
//! live in `twitch_clips`; live streams, collections, schedules and
//! subscriber-only content are not ported (the latter fail with Twitch's own
//! error).

use super::twitch_clips::{CLIENT_ID, GQL};
use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::formats::m3u8::{parse_master, M3u8Options};
use crate::http::{Fetcher, Request};
use crate::model::{Entry, Extracted, Playlist};
use crate::scrape::{f64_at, finish, json_get, new_info, parse_json, str_at, u64_at, url_or_none};
use crate::url::{percent_encode, Url};
use crate::util::unified_date;
use serde_json::{json, Value};

/// Twitch VOD and channel-video URLs.
pub struct TwitchVod;

/// Registered automatically by `build.rs`.
pub static EXTRACTOR: TwitchVod = TwitchVod;

const KEY: &str = "TwitchVod";
const USHER: &str = "https://usher.ttvnw.net";
const PAGE_LIMIT: usize = 100;
const METADATA_OPS: [(&str, &str, &str); 3] = [
    ("VideoMetadata", "45111672eea2e507f8ba44d101a61862f9c56b11dee09a15634cb75cb9b9084d", "meta"),
    ("VideoPlayer_ChapterSelectButtonVideo", "71835d5ef425e154bf282453a926d99b328cdc5e32f36d3a209d0f4778b41203", "chapters"),
    ("VideoPlayer_VODSeekbarPreviewVideo", "07e99e4d56c5a7c67117a154777b0baf85a5ffefa393b213f4bc712ccaf85dd6", "seekbar"),
];
const VIDEOS_HASH: &str = "67004f7881e65c297936f32c75246470629557a393788fb5a69d6d9a25a8fd5f";

/// What a matched URL names.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A VOD id.
    Vod(String),
    /// A channel's videos: (login, GraphQL broadcast type).
    Channel(String, Option<&'static str>),
}

/// Classifies `url` with yt-dlp's `TwitchVodIE` and `TwitchVideosIE` patterns.
pub fn classify(url: &Url) -> Option<Target> {
    let s = url.to_string();
    let vod = crate::re!(r"^https?://(?:(?:(?:www|go|m)\.)?twitch\.tv/(?:[^/]+/v(?:ideo)?|videos)/|player\.twitch\.tv/\?.*?\bvideo=v?|www\.twitch\.tv/[^/]+/schedule\?vodID=)(\d+)");
    if let Some(c) = vod.captures(&s) {
        return Some(Target::Vod(c[1].to_string()));
    }
    let c = crate::re!(r"^https?://(?:(?:www|go|m)\.)?twitch\.tv/([^/]+)/(?:videos|profile)").captures(&s)?;
    let filter = url.query_param("filter");
    if matches!(filter.as_deref(), Some("clips" | "collections")) {
        return None;
    }
    let kind = match filter.as_deref() {
        Some("archives") => Some("ARCHIVE"),
        Some("highlights") => Some("HIGHLIGHT"),
        Some("uploads") => Some("UPLOAD"),
        Some("past_premieres") => Some("PAST_PREMIERE"),
        _ => None,
    };
    Some(Target::Channel(c[1].to_string(), kind))
}

fn gql(fetcher: &dyn Fetcher, body: &Value) -> Result<Value> {
    let mut req = Request::post_json(GQL, &body.to_string());
    req.headers.insert("Content-Type".into(), "text/plain;charset=UTF-8".into());
    req.headers.insert("Client-ID".into(), CLIENT_ID.into());
    parse_json(&crate::http::get_ok(fetcher, &req)?.text())
}

fn persisted(op: &str, hash: &str, variables: Value) -> Value {
    json!({"operationName": op, "variables": variables,
           "extensions": {"persistedQuery": {"version": 1, "sha256Hash": hash}}})
}

fn access_token(fetcher: &dyn Fetcher, vod_id: &str) -> Result<(String, String)> {
    let query = format!(
        "{{\n  videoPlaybackAccessToken(\n    id: \"{vod_id}\",\n    params: {{\n      platform: \"web\",\n      playerBackend: \"mediaplayer\",\n      playerType: \"site\"\n    }}\n  )\n  {{\n    value\n    signature\n  }}\n}}"
    );
    let data = gql(fetcher, &json!({ "query": query }))?;
    let t = json_get(&data, &["data", "videoPlaybackAccessToken"]).filter(|t| t.is_object());
    let value = t.and_then(|t| str_at(t, &["value"]));
    let sig = t.and_then(|t| str_at(t, &["signature"]));
    value.zip(sig).ok_or_else(|| Error::extractor(KEY, "Unable to get the playback access token"))
}

/// The usher master URL for a VOD, with yt-dlp's query (the `p` cache buster
/// is derived from the id, which keeps the extractor deterministic).
pub fn usher_url(vod_id: &str, token: &str, sig: &str) -> String {
    let p = 1_000_000 + vod_id.bytes().fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(u64::from(b))) % 9_000_000;
    format!(
        "{USHER}/vod/{vod_id}.m3u8?allow_source=true&allow_audio_only=true&allow_spectre=true&p={p}&platform=web&player=twitchweb&supported_codecs=av1,h265,h264&playlist_include_framerate=true&sig={}&token={}",
        percent_encode(sig),
        percent_encode(token)
    )
}

fn vod_formats(fetcher: &dyn Fetcher, url: &str) -> Result<Vec<crate::model::Format>> {
    let resp = fetcher.fetch(&Request::get(url))?;
    if resp.status == 403 {
        let body: Option<Value> = serde_json::from_slice(&resp.body).ok();
        let first = body.as_ref().and_then(|b| b.get(0).or(Some(b)));
        let code = first.and_then(|e| str_at(e, &["error_code"]));
        if matches!(code.as_deref(), Some("vod_manifest_restricted" | "unauthorized_entitlements")) {
            return Err(Error::extractor(KEY, "You must be logged into an account that has access to this subscriber-only content"));
        }
        let msg = [first.and_then(|e| str_at(e, &["error_code"])), first.and_then(|e| str_at(e, &["error"]))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(": ");
        return Err(if msg.is_empty() { Error::Http { status: 403, url: "usher".into() } } else { Error::extractor(KEY, msg) });
    }
    if !(200..300).contains(&resp.status) {
        return Err(Error::Http { status: resp.status, url: "usher".into() });
    }
    let base = Url::parse(&resp.final_url).or_else(|_| Url::parse(url))?;
    let opts = M3u8Options { m3u8_id: None, live: false };
    Ok(parse_master(&resp.text(), &base, &opts)?.formats.into_iter().map(|f| f.format).collect())
}

fn extract_vod(ctx: &Context<'_>, page_url: &str, vod_id: &str) -> Result<Extracted> {
    let ops: Vec<Value> = METADATA_OPS
        .iter()
        .map(|(op, hash, kind)| {
            let vars = if *kind == "meta" {
                json!({"channelLogin": "", "videoID": vod_id})
            } else {
                json!({"includePrivate": false, "videoID": vod_id})
            };
            persisted(op, hash, vars)
        })
        .collect();
    let answer = gql(ctx.fetcher, &Value::Array(ops))?;
    let video = answer
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|a| json_get(a, &["data", "video"]).filter(|v| v.is_object()))
        .ok_or_else(|| Error::extractor(KEY, format!("Video {vod_id} does not exist")))?;
    let meta = answer
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| json_get(a, &["data", "video"]))
        .find(|v| v.get("title").is_some())
        .unwrap_or(video);
    let (token, sig) = access_token(ctx.fetcher, vod_id)?;
    let formats = vod_formats(ctx.fetcher, &usher_url(vod_id, &token, &sig))?;
    let title = str_at(meta, &["title"]).unwrap_or_else(|| "Untitled Broadcast".into());
    let mut info = new_info("twitch:vod", KEY, &format!("v{vod_id}"), &title, page_url);
    info.formats = formats;
    info.description = str_at(meta, &["description"]);
    info.duration = u64_at(meta, &["lengthSeconds"]);
    info.uploader = str_at(meta, &["owner", "displayName"]);
    info.upload_date = str_at(meta, &["publishedAt"]).and_then(|d| unified_date(&d));
    info.view_count = u64_at(meta, &["viewCount"]);
    info.thumbnail = str_at(meta, &["previewThumbnailURL"])
        .and_then(|t| url_or_none(&t))
        .filter(|t| !crate::re!(r"/404_processing_[^.?#]+\.png").is_match(t));
    finish(KEY, info)
}

fn extract_channel(ctx: &Context<'_>, login: &str, kind: Option<&str>, url: &Url) -> Result<Extracted> {
    let sort = url.query_param("sort").unwrap_or_else(|| "time".into()).to_ascii_uppercase();
    let mut entries = Vec::new();
    let mut cursor: Option<String> = None;
    while entries.len() < ctx.max_entries {
        let mut vars = json!({"channelOwnerLogin": login, "broadcastType": kind, "videoSort": sort, "limit": PAGE_LIMIT});
        if let Some(c) = &cursor {
            vars["cursor"] = json!(c);
        }
        let page = gql(ctx.fetcher, &json!([persisted("FilterableVideoTower_Videos", VIDEOS_HASH, vars)]))?;
        if json_get(&page, &["0", "data", "user", "id"]).and_then(Value::as_str) == Some("") {
            return Err(Error::extractor(KEY, format!("Channel \"{login}\" not found")));
        }
        let edges = json_get(&page, &["0", "data", "user", "videos", "edges"]).and_then(Value::as_array);
        let Some(edges) = edges.filter(|e| !e.is_empty()) else { break };
        cursor = None;
        for edge in edges {
            if str_at(edge, &["__typename"]).as_deref() != Some("VideoEdge") {
                continue;
            }
            let Some(node) = edge.get("node").filter(|n| str_at(n, &["__typename"]).as_deref() == Some("Video")) else { continue };
            let Some(id) = str_at(node, &["id"]) else { continue };
            cursor = str_at(edge, &["cursor"]);
            let page_url = format!("https://www.twitch.tv/videos/{id}");
            entries.push(Entry {
                id: format!("v{id}"),
                title: str_at(node, &["title"]).unwrap_or_default(),
                webpage_url: page_url.clone(),
                url: page_url,
                thumbnail: str_at(node, &["previewThumbnailURL"]),
                duration: f64_at(node, &["lengthSeconds"]).map(|d| d as u64),
                view_count: u64_at(node, &["viewCount"]),
                ..Entry::default()
            });
        }
        if cursor.is_none() {
            break;
        }
    }
    entries.truncate(ctx.max_entries);
    Ok(Extracted::Playlist(Playlist {
        kind: "playlist".into(),
        title: format!("{login} - {} sorted by {}", broadcast_label(kind), if sort == "VIEWS" { "Popular" } else { "Date" }),
        extractor: KEY.into(),
        entries,
    }))
}

fn broadcast_label(kind: Option<&str>) -> &'static str {
    match kind {
        Some("ARCHIVE") => "Past Broadcasts",
        Some("HIGHLIGHT") => "Highlights",
        Some("UPLOAD") => "Uploads",
        Some("PAST_PREMIERE") => "Past Premieres",
        _ => "All Videos",
    }
}

impl Extractor for TwitchVod {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        classify(url).is_some()
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        match classify(url).ok_or_else(|| Error::Unsupported(url.to_string()))? {
            Target::Vod(id) => extract_vod(ctx, &url.to_string(), &id),
            Target::Channel(login, kind) => extract_channel(ctx, &login, kind, url),
        }
    }
}
