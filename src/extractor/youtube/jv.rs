//! Tolerant readers for InnerTube JSON.
//!
//! The video website changes its renderer layout all the time, so every accessor returns `Option` and
//! never panics, whatever shape the value has. Paths are JSON pointers (`/a/b/0/c`).
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::youtube::jv;
//! use serde_json::json;
//!
//! let v = json!({"videoDetails": {"viewCount": "449771505", "title": {"runs": [{"text": "A"}, {"text": "B"}]}}});
//! assert_eq!(jv::u64_at(&v, "/videoDetails/viewCount"), Some(449_771_505));
//! assert_eq!(jv::text_at(&v, "/videoDetails/title").as_deref(), Some("AB"));
//! assert_eq!(jv::str_at(&v, "/missing"), None);
//! ```

use serde_json::Value;

/// The string at JSON pointer `ptr` (`/a/b/0/c`).
pub fn str_at<'a>(v: &'a Value, ptr: &str) -> Option<&'a str> {
    v.pointer(ptr)?.as_str()
}

/// A count stored as a JSON number or a numeric string (`"449771505"`): The video website uses both.
pub fn u64_at(v: &Value, ptr: &str) -> Option<u64> {
    as_u64(v.pointer(ptr)?)
}

/// A JSON number or numeric string as `u64`. Negative, non-finite and non-numeric values give
/// `None`; a float is truncated.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::jv::as_u64;
/// use serde_json::json;
///
/// assert_eq!(as_u64(&json!("42")), Some(42));
/// assert_eq!(as_u64(&json!(7.9)), Some(7));
/// assert_eq!(as_u64(&json!(-1)), None);
/// assert_eq!(as_u64(&json!(null)), None);
/// ```
pub fn as_u64(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0)
                .map(|f| f as u64)
        }),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A JSON number or numeric string as a finite `f64`.
pub fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|f| f.is_finite())
}

/// The video website's text objects: `{"simpleText": ".."}` or `{"runs": [{"text": ".."}]}`
/// (a plain string is accepted too). Empty `runs` give `None`.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::jv::text;
/// use serde_json::json;
///
/// assert_eq!(text(&json!({"simpleText": "Hello"})).as_deref(), Some("Hello"));
/// assert_eq!(text(&json!({"runs": [{"text": "a"}, {"text": "b"}]})).as_deref(), Some("ab"));
/// assert_eq!(text(&json!({"runs": []})), None);
/// ```
pub fn text(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_string());
    }
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return Some(s.to_string());
    }
    let runs = v.get("runs")?.as_array()?;
    let joined: String = runs
        .iter()
        .filter_map(|r| r.get("text").and_then(Value::as_str))
        .collect();
    (!joined.is_empty()).then_some(joined)
}

/// [`text`] of the value at `ptr`.
pub fn text_at(v: &Value, ptr: &str) -> Option<String> {
    text(v.pointer(ptr)?)
}

/// Parses view counts as the video website prints them: `449,771,505 views`, `1.2M views`,
/// `12K`, `No views`, `1 view`. Abbreviated counts round down like yt-dlp's
/// `parse_count`. `None` when no number can be read.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::jv::parse_count;
///
/// assert_eq!(parse_count("449,771,505 views"), Some(449_771_505));
/// assert_eq!(parse_count("1.2M views"), Some(1_200_000));
/// assert_eq!(parse_count("No views"), Some(0));
/// assert_eq!(parse_count("views"), None);
/// ```
pub fn parse_count(s: &str) -> Option<u64> {
    let lower = s.trim().to_ascii_lowercase();
    if lower.starts_with("no ") {
        return Some(0);
    }
    let token = lower.split_whitespace().next()?;
    let (digits, mult) = match token.chars().last()? {
        'k' => (&token[..token.len() - 1], 1_000.0),
        'm' => (&token[..token.len() - 1], 1_000_000.0),
        'b' => (&token[..token.len() - 1], 1_000_000_000.0),
        _ => (token, 1.0),
    };
    let clean: String = digits.chars().filter(|c| *c != ',').collect();
    let n: f64 = clean.parse().ok()?;
    (n.is_finite() && n >= 0.0).then_some((n * mult) as u64)
}

/// Converts an ISO-8601 timestamp such as `2005-04-23T20:31:52-07:00` to the
/// UTC calendar date `YYYYMMDD` (what yt-dlp reports as `upload_date`).
/// A bare date is returned as is. `None` for anything that is not a plausible date.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::jv::iso_to_utc_date;
///
/// // 20:31 at UTC-7 is already the next day in UTC.
/// assert_eq!(iso_to_utc_date("2005-04-23T20:31:52-07:00").as_deref(), Some("20050424"));
/// assert_eq!(iso_to_utc_date("2020-02-29").as_deref(), Some("20200229"));
/// assert_eq!(iso_to_utc_date("garbage"), None);
/// ```
pub fn iso_to_utc_date(s: &str) -> Option<String> {
    let s = s.trim();
    let date = s.get(..10)?;
    let mut parts = date.split('-');
    let (y, m, d): (i64, i64, i64) = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let offset_minutes = offset_of(s.get(10..).unwrap_or("")).unwrap_or((0, 0));
    let days = days_from_civil(y, m, d);
    let total_minutes = days * 1440 + offset_minutes.0 / 60 - offset_minutes.1;
    let (cy, cm, cd) = civil_from_days(total_minutes.div_euclid(1440));
    Some(format!("{cy:04}{cm:02}{cd:02}"))
}

/// `(seconds into the day, utc offset in minutes)` of `T20:31:52-07:00`.
fn offset_of(rest: &str) -> Option<(i64, i64)> {
    let t = rest.strip_prefix('T').or_else(|| rest.strip_prefix(' '))?;
    let clock = t.get(..8)?;
    let mut c = clock.split(':');
    let (h, mi, se): (i64, i64, i64) = (
        c.next()?.parse().ok()?,
        c.next()?.parse().ok()?,
        c.next()?.parse().ok()?,
    );
    let tz = t.get(8..).unwrap_or("");
    let tz = tz.trim_start_matches(|ch: char| ch == '.' || ch.is_ascii_digit());
    let off = match tz.chars().next() {
        Some(sign @ ('+' | '-')) => {
            let body: String = tz[1..].chars().filter(char::is_ascii_digit).collect();
            let (oh, om) = match body.len() {
                2 => (body.parse::<i64>().ok()?, 0),
                4 => (body[..2].parse::<i64>().ok()?, body[2..].parse::<i64>().ok()?),
                _ => return Some((h * 3600 + mi * 60 + se, 0)),
            };
            let minutes = oh * 60 + om;
            if sign == '-' {
                -minutes
            } else {
                minutes
            }
        }
        _ => 0,
    };
    Some((h * 3600 + mi * 60 + se, off))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}
