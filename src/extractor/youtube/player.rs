//! Player responses: parsing the JSON, reading metadata, and turning playability problems
//! (private, removed, age gate, bot check, ...) into typed errors worded like yt-dlp's.
//!
//! A `player` API answer carries `playabilityStatus` (`OK`, `UNPLAYABLE`, `LOGIN_REQUIRED`,
//! `LIVE_STREAM_OFFLINE`, ...), `videoDetails` and `streamingData`. When no client yields a
//! format, [`playability_error`] reads the statuses of every response and picks the most
//! informative explanation, because the message is all the user gets.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::youtube::player::{parse_player_response, playability_error, status};
//!
//! let body = br#"{"playabilityStatus":{"status":"ERROR","reason":"Video unavailable"}}"#;
//! let pr = parse_player_response(body).unwrap();
//! assert_eq!(status(&pr), Some("ERROR"));
//! assert_eq!(
//!     playability_error("abcdefghijk", &[&pr]).to_string(),
//!     "[youtube] abcdefghijk: Video unavailable"
//! );
//!
//! assert!(parse_player_response(b"not json").is_err());
//! ```

use super::jv;
use crate::error::{Error, Result};
use serde_json::Value;

/// The extractor key used in error lines (`[youtube] ID: ...`).
pub const KEY: &str = "youtube";

/// Parses the body of a `player` API answer.
///
/// An `error.message` field is returned as an extractor error (truncated, since it is
/// untrusted text).
///
/// # Errors
/// [`Error::Parse`] when the bytes are not a JSON object that looks like a
/// player response. Never panics, whatever the bytes.
pub fn parse_player_response(body: &[u8]) -> Result<Value> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| Error::Parse("player response is not valid JSON".into()))?;
    if !v.is_object() {
        return Err(Error::Parse("player response is not a JSON object".into()));
    }
    if let Some(msg) = jv::str_at(&v, "/error/message") {
        return Err(Error::extractor(
            KEY,
            format!("YouTube said: {}", crate::util::truncate_for_log(msg, 200)),
        ));
    }
    if v.get("playabilityStatus").is_none() && v.get("videoDetails").is_none() {
        return Err(Error::Parse(
            "player response has neither playabilityStatus nor videoDetails".into(),
        ));
    }
    Ok(v)
}

/// `playabilityStatus.status` (`OK`, `UNPLAYABLE`, `LOGIN_REQUIRED`, ...).
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::player::status;
/// use serde_json::json;
///
/// assert_eq!(status(&json!({"playabilityStatus": {"status": "OK"}})), Some("OK"));
/// assert_eq!(status(&json!({})), None);
/// ```
pub fn status(pr: &Value) -> Option<&str> {
    jv::str_at(pr, "/playabilityStatus/status")
}

/// True for the age-gate statuses and reasons (yt-dlp's `_is_agegated`).
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::player::is_age_gated;
/// use serde_json::json;
///
/// let gated = json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Sign in to confirm your age"}});
/// assert!(is_age_gated(&gated));
/// assert!(!is_age_gated(&json!({"playabilityStatus": {"status": "OK"}})));
/// ```
pub fn is_age_gated(pr: &Value) -> bool {
    if pr.pointer("/playabilityStatus/desktopLegacyAgeGateReason").is_some() {
        return true;
    }
    let status = status(pr).unwrap_or("");
    let reason = jv::str_at(pr, "/playabilityStatus/reason").unwrap_or("");
    ["age_verification_required", "age_check_required"]
        .iter()
        .any(|s| status.to_ascii_lowercase().contains(s))
        || ["confirm your age", "age-restricted", "inappropriate"]
            .iter()
            .any(|s| reason.to_ascii_lowercase().contains(s))
}

/// True when a client is asked to sign in with the plain reason `Please sign in` (yt-dlp's
/// `_is_gated_community`): not an age gate and not the "confirm you're not a bot" check, and
/// something the embedded player can often work around.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::player::is_gated_community;
/// use serde_json::json;
///
/// let gated = json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Please sign in"}});
/// assert!(is_gated_community(&gated));
/// assert!(!is_gated_community(&json!({"playabilityStatus": {"status": "OK"}})));
/// ```
pub fn is_gated_community(pr: &Value) -> bool {
    status(pr) == Some("LOGIN_REQUIRED")
        && jv::str_at(pr, "/playabilityStatus/reason") == Some("Please sign in")
}

/// True when the response describes a stream that is live right now (not a
/// finished broadcast with a DVR, which downloads like a video).
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::player::is_live_now;
/// use serde_json::json;
///
/// assert!(is_live_now(&json!({"videoDetails": {"isLive": true}})));
/// assert!(!is_live_now(&json!({"videoDetails": {"isLive": true, "isPostLiveDvr": true}})));
/// ```
pub fn is_live_now(pr: &Value) -> bool {
    let live = pr.pointer("/videoDetails/isLive").and_then(Value::as_bool) == Some(true);
    let post = pr.pointer("/videoDetails/isPostLiveDvr").and_then(Value::as_bool) == Some(true);
    live && !post
}

/// Strips tags from the small HTML snippets of error screens.
fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    crate::util::clean_text(&crate::util::html_unescape(&out))
}

/// The human reason and sub-reason of a playability problem, from the error screen, the plain
/// `reason`, or the interstitial view model (whichever the response uses), with markup stripped.
pub fn reasons(pr: &Value) -> (String, Option<String>) {
    let pemr = pr.pointer("/playabilityStatus/errorScreen/playerErrorMessageRenderer");
    let ivm = pr.pointer(
        "/playabilityStatus/errorScreen/playerInterstitialRenderer/content/interstitialViewModel",
    );
    let reason = pemr
        .and_then(|p| p.get("reason"))
        .and_then(jv::text)
        .or_else(|| jv::str_at(pr, "/playabilityStatus/reason").map(str::to_string))
        .or_else(|| ivm.and_then(|v| jv::str_at(v, "/title/content")).map(str::to_string))
        .unwrap_or_default();
    let sub = pemr
        .and_then(|p| p.get("subreason"))
        .and_then(jv::text)
        .or_else(|| ivm.and_then(|v| jv::str_at(v, "/description/content")).map(str::to_string))
        .map(|s| strip_html(&s))
        .filter(|s| !s.is_empty());
    (strip_html(&reason), sub)
}

/// yt-dlp's hint for sign-in walls. Telluride has no login, so it is informational only.
const LOGIN_HINT: &str = "Use --cookies-from-browser or --cookies for the authentication";

/// The error to report for `video_id` when no stream was found, from the
/// playability statuses of every response we got. Worded like yt-dlp: live streams, geo blocks
/// (with the VPN hint), sign-in walls (with the cookies hint), captchas and rate limits each
/// get their own text; an empty reason gives `No video formats found`.
pub fn playability_error(video_id: &str, responses: &[&Value]) -> Error {
    let informative = responses
        .iter()
        .copied()
        .find(|pr| {
            let (reason, sub) = reasons(pr);
            !reason.is_empty() || sub.is_some()
        })
        .or_else(|| responses.first().copied());
    let Some(pr) = informative else {
        return Error::extractor(KEY, format!("{video_id}: Failed to extract any player response"));
    };
    if is_live_now(pr) {
        return Error::extractor(
            KEY,
            format!("{video_id}: This is a live stream, and live streams are not supported"),
        );
    }
    let (mut reason, sub) = reasons(pr);
    if let Some(sub) = sub {
        if sub.starts_with("The uploader has not made this video available in your country") {
            return Error::extractor(
                KEY,
                format!(
                    "{video_id}: {sub}. You might want to use a VPN or a proxy server to work around the geo restriction"
                ),
            );
        }
        if sub != reason {
            reason = if reason.is_empty() {
                sub
            } else {
                format!("{reason}. {sub}")
            };
        }
    }
    let lower = reason.to_ascii_lowercase();
    if reason.is_empty() {
        return Error::extractor(KEY, format!("{video_id}: No video formats found"));
    }
    let message = if lower.contains("sign in") {
        let trimmed = reason.replace("This helps protect our community. Learn more", "");
        format!("{}. {LOGIN_HINT}", trimmed.trim().trim_end_matches('.'))
    } else if pr.pointer("/playabilityStatus/errorScreen/playerCaptchaViewModel").is_some() {
        format!("{reason}. YouTube is requiring a captcha challenge before playback")
    } else if lower.contains("this content isn't available, try again later") {
        format!(
            "{}. The current session has been rate-limited by YouTube for up to an hour",
            reason.trim().trim_end_matches('.')
        )
    } else if status(pr) == Some("LIVE_STREAM_OFFLINE") {
        format!("{reason} (live events are not supported)")
    } else {
        reason
    };
    Error::extractor(KEY, format!("{video_id}: {message}"))
}
