//! Scraping YouTube's HTML pages: the embedded `ytcfg`, the initial player
//! response and the initial data blob that every watch/channel page carries.

use crate::http::{Request, USER_AGENT};
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

/// Sent with every web request: the `SOCS` cookie answers EU consent walls and
/// `PREF` pins English and UTC so the text we parse is stable (as yt-dlp does).
pub const COOKIES: &str = "SOCS=CAI; PREF=f6=40000000&hl=en&tz=UTC";

/// A GET for a YouTube web page with the headers that keep it parseable.
pub fn web_request(url: &str) -> Request {
    Request::get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept-Language", "en-US,en;q=0.5")
        .header("Cookie", COOKIES)
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

/// The first JSON value that starts right after a match of `marker`.
///
/// Pages embed `var ytInitialData = {...};` followed by arbitrary script, so
/// the value is read with a streaming deserializer that stops at its end.
pub fn json_after(text: &str, marker: &Regex) -> Option<Value> {
    marker.find_iter(text).find_map(|m| json_at(&text[m.end()..]))
}

/// Parses the JSON object that starts at the beginning of `text`.
pub fn json_at(text: &str) -> Option<Value> {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') {
        return None;
    }
    serde_json::Deserializer::from_str(trimmed)
        .into_iter::<Value>()
        .next()?
        .ok()
}

/// What a watch page tells us.
#[derive(Debug, Clone, Default)]
pub struct WatchPage {
    /// Merged `ytcfg.set({...})` objects.
    pub ytcfg: Value,
    /// `ytInitialPlayerResponse` (web client: metadata and microformat).
    pub player_response: Option<Value>,
    /// Absolute URL of the player script (`base.js`).
    pub player_url: Option<String>,
    /// `VISITOR_DATA`, sent as `X-Goog-Visitor-Id`.
    pub visitor_data: Option<String>,
    /// The player's signature timestamp (`STS`), at most 5 digits (YouTube
    /// rejects longer ones with "the page needs to be reloaded").
    pub sts: Option<u64>,
    /// The page mentions "made for kids", which `visionos` cannot play.
    pub made_for_kids: bool,
}

/// Parses a watch page.
pub fn parse_watch_page(html: &str) -> WatchPage {
    static CFG: OnceLock<Regex> = OnceLock::new();
    static PR: OnceLock<Regex> = OnceLock::new();
    let ytcfg = merge_ytcfg(html, regex(&CFG, r"ytcfg\.set\s*\(\s*"));
    let player_response = json_after(html, regex(&PR, r"ytInitialPlayerResponse\s*=\s*"));
    let player_url = ytcfg
        .get("PLAYER_JS_URL")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            ytcfg
                .get("WEB_PLAYER_CONTEXT_CONFIGS")
                .and_then(Value::as_object)
                .and_then(|m| m.values().find_map(|c| c.get("jsUrl")?.as_str()))
                .map(str::to_string)
        })
        .and_then(|u| absolute_youtube_url(&u));
    let visitor_data = ytcfg
        .get("VISITOR_DATA")
        .and_then(Value::as_str)
        .or_else(|| {
            ytcfg
                .pointer("/INNERTUBE_CONTEXT/client/visitorData")
                .and_then(Value::as_str)
        })
        .map(str::to_string);
    let sts = ytcfg
        .get("STS")
        .and_then(super::jv::as_u64)
        .and_then(|s| s.to_string().chars().take(5).collect::<String>().parse().ok());
    WatchPage {
        made_for_kids: html.contains("made for kids"),
        ytcfg,
        player_response,
        player_url,
        visitor_data,
        sts,
    }
}

fn merge_ytcfg(html: &str, marker: &Regex) -> Value {
    let mut merged = serde_json::Map::new();
    for m in marker.find_iter(html) {
        if let Some(Value::Object(o)) = json_at(&html[m.end()..]) {
            for (k, v) in o {
                merged.entry(k).or_insert(v);
            }
        }
    }
    Value::Object(merged)
}

/// `/s/player/..` -> `https://www.youtube.com/s/player/..`; absolute YouTube
/// URLs pass; anything else is refused (the player must come from YouTube).
pub fn absolute_youtube_url(u: &str) -> Option<String> {
    if u.starts_with("//") {
        return absolute_youtube_url(&format!("https:{u}"));
    }
    if u.starts_with('/') {
        return Some(format!("https://www.youtube.com{u}"));
    }
    let url = crate::url::Url::parse(u).ok()?;
    (url.scheme == "https" && url.host_is("youtube.com")).then(|| u.to_string())
}

/// The `ytInitialData` blob of a page.
pub fn initial_data(html: &str) -> Option<Value> {
    static RE: OnceLock<Regex> = OnceLock::new();
    json_after(
        html,
        regex(
            &RE,
            r#"(?:var\s+ytInitialData|window\["ytInitialData"\]|ytInitialData)\s*=\s*"#,
        ),
    )
}

/// The `ytcfg` of a non-watch page (needed for the API key-less browse calls).
pub fn page_ytcfg(html: &str) -> Value {
    static CFG: OnceLock<Regex> = OnceLock::new();
    merge_ytcfg(html, regex(&CFG, r"ytcfg\.set\s*\(\s*"))
}
