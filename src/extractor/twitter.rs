//! Social media website posts that carry a video, and the API plumbing the other social media extractor shares.
//!
//! Ported from yt-dlp's `twitter.py` (`TwitterIE` and the API half of `TwitterBaseIE`); see
//! `docs/PORTED.tsv`. [`twitter_broadcast`](super::twitter_broadcast) reuses
//! [`call_api`], [`call_graphql`] and [`API_BASE`] from here.
//!
//! # URLs handled
//!
//! * `https://x.com/USER/status/ID` and the same on `twitter.com`, with `www.`, `m.` or
//!   `mobile.` hosts;
//! * `https://x.com/i/web/status/ID` and `https://twitter.com/statuses/ID`;
//! * `.../status/ID/video/N` and `.../photo/N`, which select the N-th media item;
//! * `https://x.com/i/spaces/ID` is *claimed* so that the user gets a clear refusal
//!   (`[Twitter] Twitter Spaces are not supported`) instead of a generic-scraper failure.
//!
//! Broadcast URLs (`/i/broadcasts/ID`) belong to
//! [`twitter_broadcast`](super::twitter_broadcast).
//!
//! # How it extracts
//!
//! The flow is yt-dlp's default one, which needs no account:
//!
//! 1. a **guest token** from `guest/activate.json`, authorised with the public web client's
//!    bearer token ([`guest_token`]);
//! 2. the **`TweetResultByRestId` GraphQL query** ([`tweet_graphql_url`]), converted to the
//!    shape of the legacy REST status so one code path serves all sources;
//! 3. when the site rate-limits that call (HTTP 429) the **syndication endpoint** that serves embedded
//!    posts is used instead, authenticated with a token derived from the post id
//!    ([`syndication_token`]).
//!
//! Videos come from the post's media (HLS playlists and progressive MP4 variants), from
//! `unified_card`s and from the older vmap cards. Broadcast cards are handed to the
//! broadcast extractor and player/summary cards to whichever extractor claims their link.
//!
//! A post with several videos is a [`Playlist`] (one entry per video, each pointing at
//! `.../status/ID/video/N`), unless the URL selects one with `/video/N`.
//!
//! # Not ported, and failure modes
//!
//! The legacy REST API selection, Spaces, Amplify, events, `t.co` shorteners and the logged-in
//! code paths. Content that needs an account (sensitive media, protected or suspended
//! accounts, deleted posts) fails with yt-dlp's wording, for example `[Twitter] NSFW post
//! requires authentication`, or a message saying the post is not available to logged-out
//! viewers. A post with no video, quoted video or linkable card gives
//! `No video could be found in this tweet`. Guest-token and query ids rotate: when the site changes
//! them the symptom is an `Error(s) while querying API` or HTTP 400/404, and the fix is a sync
//! with yt-dlp.
//!
//! # What `Info` contains
//!
//! `id` (the post id), a title `<uploader> - <text>` (truncated), `description` (the post
//! text), `uploader` (the author's display name), `upload_date`,
//! `view_count`, `duration`, `thumbnail`, and HLS and MP4 formats ordered by resolution,
//! bitrate and size (HLS preferred last, like yt-dlp's `proto:m3u8`).
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::twitter::{status_id, is_spaces_url, EXTRACTOR};
//! use telluride::extractor::Extractor;
//! use telluride::url::Url;
//!
//! let u = Url::parse("https://x.com/jack/status/20/video/2").unwrap();
//! assert_eq!(status_id(&u), Some(("20".to_string(), Some(2))));
//! assert!(EXTRACTOR.suitable(&u));
//!
//! assert!(is_spaces_url("https://x.com/i/spaces/1abc"));
//! assert!(!EXTRACTOR.suitable(&Url::parse("https://x.com/jack").unwrap()));
//! ```

use super::{Context, Extractor};
use crate::error::{Error, Result};
use crate::http::{get_ok, Fetcher, Method, Request};
use crate::model::{Entry, Extracted, Format, Info, Playlist};
use crate::scrape::{
    date_from_timestamp, delegate, finish_ordered, format_from_url, hls_formats, json_get,
    new_info, str_at, truncate_string, url_or_none,
};
use crate::url::{percent_decode, percent_encode, Url};
use crate::util::unified_date;
use serde_json::{Map, Value};

/// The extractor for post URLs (and, to refuse them clearly, Spaces URLs).
pub struct Twitter;

/// Registered automatically by `build.rs`; see the [`extractor`](super) module docs.
pub static EXTRACTOR: Twitter = Twitter;

/// yt-dlp extractor key, also used in error messages.
const KEY: &str = "Twitter";
/// The `extractor` name reported in the output (yt-dlp's `IE_NAME`).
const NAME: &str = "twitter";

/// Base of the REST API (guest tokens, live stream status).
pub const API_BASE: &str = "https://api.x.com/1.1/";
/// Base of the GraphQL API.
pub const GRAPHQL_BASE: &str = "https://x.com/i/api/graphql/";
/// The public web client's bearer token, the one yt-dlp ships.
const AUTH: &str = "AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";
/// `TwitterIE._GRAPHQL_ENDPOINT`: query id and operation.
const TWEET_ENDPOINT: &str = "2ICDjqPd81tulZcYrtpTuQ/TweetResultByRestId";
/// The `features` flags the web client sends with the post query; the site rejects the call without them.
const TWEET_FEATURES: &str = r#"{"creator_subscriptions_tweet_preview_api_enabled":true,"tweetypie_unmention_optimization_enabled":true,"responsive_web_edit_tweet_api_enabled":true,"graphql_is_translatable_rweb_tweet_is_translatable_enabled":true,"view_counts_everywhere_api_enabled":true,"longform_notetweets_consumption_enabled":true,"responsive_web_twitter_article_tweet_consumption_enabled":false,"tweet_awards_web_tipping_enabled":false,"freedom_of_speech_not_reach_fetch_enabled":true,"standardized_nudges_misinfo":true,"tweet_with_visibility_results_prefer_gql_limited_actions_policy_enabled":true,"longform_notetweets_rich_text_read_enabled":true,"longform_notetweets_inline_media_enabled":true,"responsive_web_graphql_exclude_directive_enabled":true,"verified_phone_label_enabled":false,"responsive_web_media_download_video_enabled":false,"responsive_web_graphql_skip_user_profile_image_extensions_enabled":false,"responsive_web_graphql_timeline_navigation_enabled":true,"responsive_web_enhance_cards_enabled":false}"#;
/// The `fieldToggles` the web client sends with the post query.
const TWEET_FIELD_TOGGLES: &str = r#"{"withArticleRichContentState":false}"#;

/// The GraphQL statuses yt-dlp accepts as an answer (the body carries the reason).
const GRAPHQL_STATUSES: &[u16] = &[400, 401, 403, 404];

/// `(tweet id, selected media index)` of a post URL, or `None` for any other URL. The index is
/// the N of a `/video/N` or `/photo/N` suffix (1-based, as in the URL).
///
/// # Examples
///
/// ```
/// use telluride::extractor::twitter::status_id;
/// use telluride::url::Url;
///
/// let u = Url::parse("https://twitter.com/i/web/status/1580661436132757506").unwrap();
/// assert_eq!(status_id(&u), Some(("1580661436132757506".into(), None)));
/// ```
pub fn status_id(url: &Url) -> Option<(String, Option<usize>)> {
    let re = crate::re!(
        r"^https?://(?:(?:www|m(?:obile)?)\.)?(?:twitter|x)\.com/(?:(?:i/web|[^/]+)/status|statuses)/(\d+)(?:/(?:video|photo)/(\d+))?"
    );
    let s = url.to_string();
    let c = re.captures(&s)?;
    Some((c[1].to_string(), c.get(2).and_then(|m| m.as_str().parse().ok())))
}

/// Whether `url` (a string, not yet parsed) is `x.com/i/spaces/ID`: audio Spaces, which yt-dlp supports and we refuse with a clear message
/// (rather than letting the generic scraper fail on the page).
pub fn is_spaces_url(url: &str) -> bool {
    crate::re!(r"^https?://(?:(?:www|m(?:obile)?)\.)?(?:twitter|x)\.com/i/spaces/\w+").is_match(url)
}

/// What the user sees for an audio Space.
const SPACES_UNSUPPORTED: &str = "Twitter Spaces are not supported";

// ---------------------------------------------------------------------------
// API plumbing

/// Obtains a guest token from `guest/activate.json`, the credential every unauthenticated
/// API call carries as `x-guest-token`. Tokens are not cached: each call fetches a fresh one.
///
/// # Errors
/// Network and HTTP errors, or [`Error::Extractor`] without a token.
pub fn guest_token(fetcher: &dyn Fetcher) -> Result<String> {
    let mut req = Request::get(format!("{API_BASE}guest/activate.json"))
        .header("Authorization", &format!("Bearer {AUTH}"));
    req.method = Method::Post;
    let resp = get_ok(fetcher, &req)?;
    let body: Value = serde_json::from_slice(&resp.body)?;
    str_at(&body, &["guest_token"])
        .filter(|t| !t.is_empty())
        .ok_or_else(|| Error::extractor(KEY, "Could not retrieve guest token"))
}

/// One guest-authenticated API call (`TwitterBaseIE._call_api`): `allowed` are
/// the non-2xx statuses whose JSON body explains the failure. A 429 is
/// returned as [`Error::Http`] so callers can fall back.
///
/// # Errors
/// [`Error::Http`], [`Error::Parse`], or [`Error::Extractor`] with the API's own message
/// (`"... not authorized"` messages are the login-required wording).
pub fn call_api(fetcher: &dyn Fetcher, url: &str, allowed: &[u16]) -> Result<Value> {
    let token = guest_token(fetcher)?;
    let req = Request::get(url)
        .header("Authorization", &format!("Bearer {AUTH}"))
        .header("x-guest-token", &token);
    let resp = fetcher.fetch(&req)?;
    let ok = (200..300).contains(&resp.status);
    if resp.status == 429 || !(ok || allowed.contains(&resp.status)) {
        return Err(Error::Http {
            status: resp.status,
            url: url.to_string(),
        });
    }
    let result: Value = serde_json::from_slice(&resp.body).map_err(|e| {
        if ok {
            Error::from(e)
        } else {
            Error::Http {
                status: resp.status,
                url: url.to_string(),
            }
        }
    })?;
    let mut messages: Vec<String> = Vec::new();
    for m in result
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| str_at(e, &["message"]))
    {
        if !messages.contains(&m) {
            messages.push(m);
        }
    }
    if !messages.is_empty() {
        let msg = messages.join(", ");
        let lower = msg.to_lowercase();
        // https://github.com/yt-dlp/yt-dlp/issues/15963: a false positive.
        if lower == "dependency: unspecified" {
            return Ok(result);
        }
        if lower.contains("not authorized") {
            return Err(Error::extractor(KEY, msg.strip_suffix('.').unwrap_or(&msg)));
        }
        return Err(Error::extractor(
            KEY,
            format!("Error(s) while querying API: {msg}"),
        ));
    }
    Ok(result)
}

/// The URL of a GraphQL query: each part compact JSON, percent-encoded.
///
/// # Examples
///
/// ```
/// use telluride::extractor::twitter::graphql_url;
///
/// let url = graphql_url("abc/Op", r#"{"id":"1"}"#, None, None);
/// assert_eq!(url, "https://x.com/i/api/graphql/abc/Op?variables=%7B%22id%22%3A%221%22%7D");
/// ```
pub fn graphql_url(
    endpoint: &str,
    variables: &str,
    features: Option<&str>,
    field_toggles: Option<&str>,
) -> String {
    let mut url = format!("{GRAPHQL_BASE}{endpoint}?variables={}", percent_encode(variables));
    if let Some(f) = features {
        url.push_str(&format!("&features={}", percent_encode(f)));
    }
    if let Some(t) = field_toggles {
        url.push_str(&format!("&fieldToggles={}", percent_encode(t)));
    }
    url
}

/// Runs one GraphQL query through [`call_api`] and returns the answer's `data` (`null` when
/// absent). Mirrors yt-dlp's `_call_graphql_api`.
///
/// # Errors
/// As [`call_api`].
pub fn call_graphql(
    fetcher: &dyn Fetcher,
    endpoint: &str,
    variables: &str,
    features: Option<&str>,
    field_toggles: Option<&str>,
) -> Result<Value> {
    let url = graphql_url(endpoint, variables, features, field_toggles);
    let result = call_api(fetcher, &url, GRAPHQL_STATUSES)?;
    Ok(result.get("data").cloned().unwrap_or(Value::Null))
}

/// The GraphQL URL that fetches one post by id (`TweetResultByRestId`).
///
/// # Examples
///
/// ```
/// use telluride::extractor::twitter::tweet_graphql_url;
///
/// assert!(tweet_graphql_url("20").contains("TweetResultByRestId?variables="));
/// ```
pub fn tweet_graphql_url(twid: &str) -> String {
    graphql_url(
        TWEET_ENDPOINT,
        &tweet_variables(twid),
        Some(TWEET_FEATURES),
        Some(TWEET_FIELD_TOGGLES),
    )
}

/// The compact-JSON `variables` of the post query.
fn tweet_variables(twid: &str) -> String {
    format!(
        r#"{{"tweetId":"{twid}","withCommunity":false,"includePromotedContent":false,"withVoice":false}}"#
    )
}

// ---------------------------------------------------------------------------
// Syndication fallback

/// JavaScript's `Number.prototype.toString(36)` for a positive double
/// (yt-dlp's `js_number_to_string`).
fn js_number_to_string_36(value: f64) -> String {
    use std::collections::VecDeque;
    const RADIX: f64 = 36.0;
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let value = value.abs();
    if value == 0.0 {
        return "0".into();
    }
    let mut integer = value.trunc();
    let mut fraction = value - integer;
    let ulp = f64::from_bits(value.to_bits() + 1) - value;
    let mut delta = f64::from_bits(1).max(ulp / 2.0);
    // -2 stands for the radix point.
    let mut result: VecDeque<i32> = VecDeque::new();
    if fraction >= delta {
        result.push_back(-2);
    }
    while fraction >= delta {
        delta *= RADIX;
        let scaled = fraction * RADIX;
        let digit = scaled.trunc();
        fraction = scaled - digit;
        result.push_back(digit as i32);
        let needs_rounding = fraction > 0.5 || (fraction == 0.5 && (digit as i64) & 1 == 1);
        if needs_rounding && fraction + delta > 1.0 {
            let mut carried = false;
            for index in (1..result.len()).rev() {
                if result[index] + 1 < RADIX as i32 {
                    result[index] += 1;
                    carried = true;
                    break;
                }
                result.pop_back();
            }
            if !carried {
                integer += 1.0;
            }
            break;
        }
    }
    let mut int_part = integer as u64;
    let mut head: VecDeque<u8> = VecDeque::new();
    loop {
        head.push_front(DIGITS[(int_part % 36) as usize]);
        int_part /= 36;
        if int_part == 0 {
            break;
        }
    }
    let mut out: String = head.into_iter().map(char::from).collect();
    for d in result {
        out.push(if d == -2 { '.' } else { char::from(DIGITS[d as usize]) });
    }
    out
}

/// `_generate_syndication_token`: `((id / 1e15) * PI).toString(36)` without zeros and the radix
/// point. The syndication endpoint rejects requests whose `token` does not match the id. `None`
/// when `twid` is not a number.
///
/// # Examples
///
/// ```
/// use telluride::extractor::twitter::syndication_token;
///
/// assert!(syndication_token("1580661436132757506").is_some_and(|t| !t.is_empty()));
/// assert_eq!(syndication_token("not-a-number"), None);
/// ```
pub fn syndication_token(twid: &str) -> Option<String> {
    let id: f64 = twid.parse::<u64>().ok()? as f64;
    Some(
        js_number_to_string_36(id / 1e15 * std::f64::consts::PI)
            .chars()
            .filter(|c| !matches!(c, '0' | '.'))
            .collect(),
    )
}

/// The syndication endpoint's answer, reshaped like a legacy status.
fn syndication_status(fetcher: &dyn Fetcher, twid: &str) -> Result<Value> {
    let token = syndication_token(twid).ok_or_else(|| Error::extractor(KEY, "Invalid tweet id"))?;
    let url = format!("https://cdn.syndication.twimg.com/tweet-result?id={twid}&token={token}");
    let resp = get_ok(fetcher, &Request::get(url))?;
    let mut status: Value = serde_json::from_slice(&resp.body)?;
    if !status.is_object() || status.as_object().is_some_and(Map::is_empty) {
        return Err(Error::extractor(
            KEY,
            "Syndication endpoint returned empty JSON response",
        ));
    }
    let media_id = crate::re!(r"_video/(\d+)/");
    let mut media = Vec::new();
    let quoted = status.get("quoted_tweet").cloned();
    for source in [Some(status.clone()), quoted] {
        for detail in source
            .iter()
            .filter_map(|s| s.get("mediaDetails")?.as_array())
            .flatten()
            .filter(|d| d.is_object())
        {
            let mut detail = detail.clone();
            let id = detail
                .get("video_info")
                .and_then(|v| v.get("variants"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find_map(|v| {
                    let u = str_at(v, &["url"])?;
                    media_id.captures(&u).map(|c| c[1].to_string())
                })
                .unwrap_or_else(|| twid.to_string());
            detail["id_str"] = Value::String(id);
            media.push(detail);
        }
    }
    status["extended_entities"] = serde_json::json!({ "media": media });
    Ok(status)
}

// ---------------------------------------------------------------------------
// GraphQL result -> legacy status

/// An error whose message is the login-required wording.
fn login_required(message: &str) -> Error {
    Error::extractor(KEY, message)
}

/// `TwitterIE._graphql_to_legacy`: reshapes a GraphQL post result into the legacy status
/// object the rest of the extractor reads, turning tombstones (deleted, suspended, protected,
/// sensitive) into the matching error.
fn graphql_to_legacy(data: &Value) -> Result<Map<String, Value>> {
    let mut result = json_get(data, &["tweetResult", "result"])
        .filter(|r| r.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let typename = str_at(&result, &["__typename"]);
    if result.get("tombstone").is_some() {
        let cause = str_at(&result, &["tombstone", "text", "text"]);
        let cause = cause
            .as_deref()
            .map(|c| c.strip_suffix(". Learn more").unwrap_or(c).to_string())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| "Unknown error".into());
        return Err(Error::extractor(KEY, format!("Twitter API says: {cause}")));
    }
    if typename.as_deref() == Some("TweetTombstone") {
        // X answers a logged-out viewer with a bare tombstone (no text) for tweets it hides from
        // them: sensitive media, an age gate, a protected account, or a deleted tweet
        return Err(Error::extractor(
            KEY,
            "This tweet is not available to logged-out viewers (it may be age-restricted, \
             protected or deleted); X only shows it to a logged-in account",
        ));
    }
    if typename.as_deref() == Some("TweetUnavailable") {
        let reason = str_at(&result, &["reason"]);
        return Err(match reason.as_deref() {
            Some("NsfwLoggedOut" | "NsfwViewerHasNoStatedAge") => {
                login_required("NSFW tweet requires authentication")
            }
            Some("Protected") => {
                login_required("You are not authorized to view this protected tweet")
            }
            Some(r) => Error::extractor(KEY, r),
            None => Error::extractor(KEY, "Requested tweet is unavailable"),
        });
    }
    if typename.as_deref() == Some("TweetWithVisibilityResults") {
        result = result
            .get("tweet")
            .filter(|t| t.is_object())
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
    }
    let mut status = result
        .get("legacy")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let objects = [
        ("user", &["core", "user_results", "result", "legacy"][..]),
        ("card", &["card", "legacy"][..]),
        ("quoted_status", &["quoted_status_result", "result", "legacy"][..]),
    ];
    for (key, path) in objects {
        if let Some(v) = json_get(&result, path).filter(|v| v.is_object()) {
            status.insert(key.into(), v.clone());
        }
    }
    let retweeted = json_get(&result, &["legacy", "retweeted_status_result", "result", "legacy"])
        .filter(|v| v.is_object())
        .cloned();
    if let Some(mut rt) = retweeted {
        let user = json_get(
            &Value::Object(status.clone()),
            &["retweeted_status_result", "result", "core", "user_results", "result", "legacy"],
        )
        .filter(|u| u.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
        rt["user"] = user;
        status.insert("retweeted_status".into(), rt);
    }
    // The card's binding values are a list of {key, value} in the API.
    if let Some(card) = status.get_mut("card") {
        let bindings: Map<String, Value> = card
            .get("binding_values")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|b| Some((str_at(b, &["key"])?, b.get("value")?.clone())))
            .collect();
        if !bindings.is_empty() {
            card["binding_values"] = Value::Object(bindings);
        }
    }
    if let Some(count) = json_get(&result, &["views", "count"]).and_then(int_of) {
        status.insert("view_count".into(), Value::from(count));
    }
    Ok(status)
}

/// `int_or_none` for JSON numbers and numeric strings.
fn int_of(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The status to extract from (`retweeted_status` when it is a retweet).
fn extract_status(fetcher: &dyn Fetcher, twid: &str) -> Result<Value> {
    let status = match call_graphql(
        fetcher,
        TWEET_ENDPOINT,
        &tweet_variables(twid),
        Some(TWEET_FEATURES),
        Some(TWEET_FIELD_TOGGLES),
    ) {
        Ok(data) => Value::Object(graphql_to_legacy(&data)?),
        Err(Error::Http { status: 429, .. }) => syndication_status(fetcher, twid)?,
        Err(e) => return Err(e),
    };
    Ok(status
        .get("retweeted_status")
        .filter(|r| r.is_object())
        .cloned()
        .unwrap_or(status))
}

// ---------------------------------------------------------------------------
// Media

/// One extracted video (before it is merged into the post's metadata).
struct Video {
    id: Option<String>,
    formats: Vec<Format>,
    thumbnail: Option<String>,
    duration: Option<u64>,
}

/// `/WxH/` in a progressive variant's URL.
fn dimensions_in_url(url: &str) -> Option<(u32, u32)> {
    let c = crate::re!(r"/(\d+)x(\d+)/").captures(url)?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?))
}

/// `_extract_variant_formats`.
fn variant_formats(fetcher: &dyn Fetcher, variant_url: &str, bitrate: Option<u64>) -> Vec<Format> {
    if variant_url.contains(".m3u8") {
        let mut formats = hls_formats(fetcher, variant_url, "hls", false);
        let audio = crate::re!(r"^hls-[Aa]udio-(\d{4,})");
        for f in &mut formats {
            if f.vcodec == "none" && f.tbr.is_none() {
                if let Some(c) = audio.captures(&f.format_id) {
                    f.tbr = c[1].parse::<f64>().ok().map(|b| b / 1000.0);
                }
            }
        }
        return formats;
    }
    let tbr = bitrate.map(|b| b / 1000).filter(|b| *b > 0);
    let id = tbr.map_or_else(|| "http".to_string(), |t| format!("http-{t}"));
    let mut f = format_from_url(&id, variant_url);
    f.tbr = tbr.map(|t| t as f64);
    if let Some((w, h)) = dimensions_in_url(variant_url) {
        f.width = Some(w);
        f.height = Some(h);
    }
    vec![f]
}

fn variant_bitrate(variant: &Value) -> Option<u64> {
    ["bitrate", "bit_rate"]
        .iter()
        .find_map(|k| variant.get(*k).and_then(int_of))
        .filter(|b| *b > 0)
}

/// `extract_from_video_info`.
fn video_from_media(fetcher: &dyn Fetcher, media: &Value) -> Video {
    let mut formats = Vec::new();
    for variant in json_get(media, &["video_info", "variants"])
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(url) = str_at(variant, &["url"]).filter(|u| !u.is_empty()) {
            formats.extend(variant_formats(fetcher, &url, variant_bitrate(variant)));
        }
    }
    let thumbnail = str_at(media, &["media_url_https"])
        .or_else(|| str_at(media, &["media_url"]))
        .filter(|u| !u.is_empty())
        .map(|u| format!("{u}{}name=orig", if u.contains('?') { '&' } else { '?' }));
    Video {
        id: str_at(media, &["id_str"]).or_else(|| int_of_id(media)),
        formats,
        thumbnail,
        duration: json_get(media, &["video_info", "duration_millis"])
            .and_then(Value::as_u64)
            .map(|ms| ms / 1000),
    }
}

fn int_of_id(media: &Value) -> Option<String> {
    media.get("id").and_then(int_of).map(|i| i.to_string())
}

/// `_extract_formats_from_vmap_url`: the `videoVariant` elements and the
/// `MediaFile` of a vmap document.
fn vmap_formats(fetcher: &dyn Fetcher, vmap_url: &str) -> Vec<Format> {
    let Some(url) = url_or_none(vmap_url) else {
        return Vec::new();
    };
    let Ok(resp) = get_ok(fetcher, &Request::get(url)) else {
        return Vec::new();
    };
    let xml = resp.text();
    let variant = crate::re!(r"<(?:\w+:)?videoVariant\b([^>]*)>");
    let attr = |attrs: &str, name: &str| -> Option<String> {
        let re = regex::Regex::new(&format!(r#"\b{name}\s*=\s*"([^"]*)""#)).ok()?;
        re.captures(attrs).map(|c| c[1].to_string())
    };
    let mut formats = Vec::new();
    let mut seen = Vec::new();
    for c in variant.captures_iter(&xml) {
        let Some(raw) = attr(&c[1], "url") else { continue };
        let url = percent_decode(&crate::util::html_unescape(&raw));
        let bitrate = attr(&c[1], "bit_rate")
            .or_else(|| attr(&c[1], "bitrate"))
            .and_then(|b| b.parse().ok());
        formats.extend(variant_formats(fetcher, &url, bitrate));
        seen.push(url);
    }
    let media_file = crate::re!(r"(?s)<MediaFile[^>]*>\s*(?:<!\[CDATA\[)?\s*([^<\]\s][^<\]]*?)\s*(?:\]\]>)?\s*</MediaFile>");
    if let Some(c) = media_file.captures(&xml) {
        let url = c[1].trim().to_string();
        if !seen.contains(&url) {
            formats.extend(variant_formats(fetcher, &url, None));
        }
    }
    formats
}

/// What a card contributes (`extract_from_card_info`).
enum CardResult {
    /// A video the card carries itself (unified cards, vmap cards).
    Video(Video),
    /// The address of the page or player the card points at, to hand to another extractor.
    Link(String),
    /// An audio Space: yt-dlp has an extractor for it, we do not.
    Spaces,
}

/// The typed value of a card binding (`string_value`, `image_value`, ...), whatever its type.
fn binding<'a>(bindings: &'a Value, key: &str) -> Option<&'a Value> {
    let o = bindings.get(key)?;
    let kind = o.get("type")?.as_str()?.to_lowercase();
    o.get(format!("{kind}_value"))
}

/// A card binding as a non-empty string.
fn binding_str(bindings: &Value, key: &str) -> Option<String> {
    binding(bindings, key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// What the post's card yields, by card kind: player/summary/broadcast cards give a link,
/// `unified_card`s give their embedded videos, audio-space cards flag a Space.
fn card_results(fetcher: &dyn Fetcher, card: &Value) -> Vec<CardResult> {
    let name = str_at(card, &["name"]).unwrap_or_default();
    let card_name = name.rsplit(':').next().unwrap_or("").to_string();
    let empty = Value::Object(Map::new());
    let bindings = card.get("binding_values").unwrap_or(&empty);
    let link = |key: &str| binding_str(bindings, key).map(CardResult::Link);
    match card_name.as_str() {
        "player" => link("player_url").into_iter().collect(),
        "broadcast" => link("broadcast_url").into_iter().collect(),
        "summary" => link("card_url").into_iter().collect(),
        "audiospace" => vec![CardResult::Spaces],
        "unified_card" => {
            let Some(unified) = binding_str(bindings, "unified_card")
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            else {
                return Vec::new();
            };
            unified
                .get("media_entities")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(Map::values)
                .filter(|m| str_at(m, &["type"]).as_deref() == Some("video"))
                .map(|m| CardResult::Video(video_from_media(fetcher, m)))
                .collect()
        }
        _ => {
            let amplify = card_name == "amplify";
            let vmap = if amplify {
                binding_str(bindings, "amplify_url_vmap")
            } else {
                binding_str(bindings, "player_stream_url")
            };
            let formats = vmap.map(|u| vmap_formats(fetcher, &u)).unwrap_or_default();
            let thumbnail = ["_original", "_x_large", "_large", "", "_small"]
                .iter()
                .find_map(|suffix| {
                    let image = binding(bindings, &format!("player_image{suffix}"))?;
                    let u = str_at(image, &["url"])?;
                    (!u.contains("/player-placeholder")).then_some(u)
                });
            let duration = binding_str(bindings, "content_duration_seconds")
                .and_then(|d| d.parse().ok());
            vec![CardResult::Video(Video {
                id: None,
                formats,
                thumbnail,
                duration,
            })]
        }
    }
}

/// yt-dlp's `_format_sort_fields ('res', 'proto:m3u8', 'br', 'size')`,
/// worst first.
fn order_formats(formats: &mut [Format]) {
    formats.sort_by_key(|f| {
        (
            f.height.unwrap_or(0),
            f.protocol.as_deref().is_some_and(|p| p.starts_with("m3u8")),
            (f.tbr.unwrap_or(0.0) * 1000.0) as i64,
            f.filesize.unwrap_or(0),
        )
    });
}

// ---------------------------------------------------------------------------
// Dates and titles

/// `Fri Oct 07 11:55:44 +0000 2022` (legacy API) or an ISO date (syndication).
fn status_date(s: &str) -> Option<String> {
    let legacy = crate::re!(r"^\w{3} (\w{3}) (\d{1,2}) [\d:]{8} [+-]\d{4} (\d{4})$");
    if let Some(c) = legacy.captures(s.trim()) {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let month = MONTHS.iter().position(|m| *m == &c[1])? + 1;
        return Some(format!("{}{month:02}{:02}", &c[3], c[2].parse::<u32>().ok()?));
    }
    unified_date(s).or_else(|| s.trim().parse::<i64>().ok().map(date_from_timestamp))
}

/// `<author name> - <text without links>`, the text cut to 72 characters (yt-dlp's title).
fn tweet_title(status: &Value, text: &str) -> String {
    let links = crate::re!(r"\s+(https?://[^ ]+)");
    let title = truncate_string(&links.replace_all(text, ""), 72);
    match str_at(status, &["user", "name"]).filter(|n| !n.is_empty()) {
        Some(name) => format!("{name} - {title}"),
        None => title,
    }
}

/// Every media object of the status, then of the post it quotes: the
/// numbering `/video/N` URLs select from. (yt-dlp indexes the status first and
/// the quoted post only as a fallback, which makes a quoted video unreachable
/// by number; counting through both keeps every playlist entry resolvable.)
fn all_media(status: &Value) -> Vec<&Value> {
    [Some(status), status.get("quoted_status")]
        .into_iter()
        .flatten()
        .filter_map(|s| json_get(s, &["extended_entities", "media"])?.as_array())
        .flatten()
        .filter(|m| m.is_object())
        .collect()
}

fn is_photo(media: &Value) -> bool {
    str_at(media, &["type"]).as_deref() == Some("photo")
}

/// An [`Info`] with the post-level metadata; the video's own fields are added by [`with_video`].
fn base_info(status: &Value, twid: &str, title: &str, description: &str, url: &str) -> Info {
    let mut info = new_info(NAME, KEY, twid, title, url);
    info.description = Some(description.to_string()).filter(|d| !d.is_empty());
    info.uploader = str_at(status, &["user", "name"]).filter(|n| !n.is_empty());
    info.upload_date = str_at(status, &["created_at"]).and_then(|d| status_date(&d));
    info.view_count = status.get("view_count").and_then(int_of);
    info
}

/// Merges one extracted video (id, formats, thumbnail, duration) into the post's `Info`.
fn with_video(mut info: Info, video: Video) -> Info {
    if let Some(id) = video.id {
        info.id = id;
    }
    info.formats = video.formats;
    order_formats(&mut info.formats);
    info.thumbnail = video.thumbnail;
    info.duration = video.duration;
    info
}

impl Extractor for Twitter {
    fn key(&self) -> &'static str {
        KEY
    }

    fn suitable(&self, url: &Url) -> bool {
        status_id(url).is_some() || is_spaces_url(&url.to_string())
    }

    fn extract(&self, ctx: &Context<'_>, url: &Url) -> Result<Extracted> {
        if is_spaces_url(&url.to_string()) {
            return Err(Error::extractor(KEY, SPACES_UNSUPPORTED));
        }
        let (twid, selected) = status_id(url).ok_or_else(|| Error::Unsupported(url.to_string()))?;
        let page_url = url.to_string();
        let status = extract_status(ctx.fetcher, &twid)?;
        let text = ["full_text", "text"]
            .iter()
            .find_map(|k| str_at(&status, &[k]))
            .unwrap_or_default()
            .replace('\n', " ");
        let title = tweet_title(&status, &text);
        let media = all_media(&status);
        let videos: Vec<(usize, &Value)> = media
            .iter()
            .enumerate()
            .filter(|(_, m)| !is_photo(m))
            .map(|(i, m)| (i + 1, *m))
            .collect();

        if let Some(n) = selected {
            let desired = n
                .checked_sub(1)
                .and_then(|i| media.get(i))
                .ok_or_else(|| Error::extractor(KEY, format!("Video #{n} is unavailable")))?;
            if str_at(desired, &["type"]).as_deref() != Some("video") {
                return Err(Error::extractor(KEY, format!("Media #{n} is not a video")));
            }
            let mut title = title;
            if videos.len() != 1 {
                if let Some(i) = videos.iter().position(|(pos, _)| *pos == n) {
                    title.push_str(&format!(" #{}", i + 1));
                }
            }
            let info = base_info(&status, &twid, &title, &text, &page_url);
            let video = video_from_media(ctx.fetcher, desired);
            return finish_ordered(KEY, with_video(info, video));
        }

        // Card videos have no number of their own: their entries point at the tweet itself.
        let mut inline: Vec<(Video, Option<usize>)> = videos
            .iter()
            .map(|(pos, m)| (video_from_media(ctx.fetcher, m), Some(*pos)))
            .collect();
        let mut links: Vec<String> = Vec::new();
        let mut has_spaces = false;
        if let Some(card) = status.get("card").filter(|c| c.is_object()) {
            for r in card_results(ctx.fetcher, card) {
                match r {
                    CardResult::Video(v) => inline.push((v, None)),
                    CardResult::Link(l) => links.push(l),
                    CardResult::Spaces => has_spaces = true,
                }
            }
        }
        let info = base_info(&status, &twid, &title, &text, &page_url);
        match inline.len() {
            0 if has_spaces && links.is_empty() => {
                Err(Error::extractor(KEY, SPACES_UNSUPPORTED))
            }
            0 => {
                let target = links.into_iter().next().or_else(|| {
                    json_get(&status, &["entities", "urls", "0", "expanded_url"])
                        .and_then(Value::as_str)
                        .and_then(url_or_none)
                        .filter(|u| *u != page_url)
                });
                match target {
                    Some(t) => delegate(ctx, KEY, &t),
                    None => Err(Error::extractor(KEY, "No video could be found in this tweet")),
                }
            }
            1 => {
                let (video, _) = inline.remove(0);
                finish_ordered(KEY, with_video(info, video))
            }
            _ => {
                let entries = inline
                    .into_iter()
                    .enumerate()
                    .take(ctx.max_entries)
                    .map(|(i, (video, pos))| {
                        let link = match pos {
                            Some(n) => format!("https://x.com/i/web/status/{twid}/video/{n}"),
                            None => format!("https://x.com/i/web/status/{twid}"),
                        };
                        Entry {
                            id: video.id.clone().unwrap_or_else(|| twid.clone()),
                            title: format!("{title} #{}", i + 1),
                            url: link.clone(),
                            webpage_url: link,
                            thumbnail: video.thumbnail,
                            duration: video.duration,
                            upload_date: info.upload_date.clone(),
                            view_count: info.view_count,
                            ..Entry::default()
                        }
                    })
                    .collect();
                Ok(Extracted::Playlist(Playlist {
                    kind: "playlist".into(),
                    title,
                    extractor: KEY.into(),
                    entries,
                }))
            }
        }
    }
}

/// For tests: JavaScript's `Number.prototype.toString(36)`, the building block of
/// [`syndication_token`].
#[doc(hidden)]
pub fn js_radix36(value: f64) -> String {
    js_number_to_string_36(value)
}
