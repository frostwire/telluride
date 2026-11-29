//! Small helpers shared by extractors: logging-safe truncation, HTML
//! unescaping, regex lookups, number and date parsing.

use regex::Regex;
use std::borrow::Cow;

/// Cuts `s` to at most `max` characters (on a char boundary) and appends
/// `...` when something was removed. Use it for any untrusted text that goes
/// into an error message: a response body can still carry a live token.
pub fn truncate_for_log(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}...", &s[..i]),
        None => s.to_string(),
    }
}

/// Decodes the HTML entities that appear in titles and attributes:
/// the five XML ones, `&nbsp;`, and numeric `&#NN;` / `&#xHH;` references.
pub fn html_unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        match tail.find(';').filter(|&semi| semi <= 10) {
            Some(semi) => {
                let entity = &tail[1..semi];
                match decode_entity(entity) {
                    Some(c) => {
                        out.push(c);
                        rest = &tail[semi + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &tail[1..];
                    }
                }
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn decode_entity(e: &str) -> Option<char> {
    match e {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let num = e.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

/// First capture group (or the whole match if the pattern has none) of the
/// first pattern that matches `text`.
pub fn search_regex<'a>(patterns: &[&Regex], text: &'a str) -> Option<&'a str> {
    patterns.iter().find_map(|re| {
        re.captures(text)
            .and_then(|c| c.get(1).or_else(|| c.get(0)))
            .map(|m| m.as_str())
    })
}

/// Parses `1234`, `1,234`, `1.234.567`-free integers, `12K`, `1.5M`, `2B`.
pub fn str_to_int(s: &str) -> Option<u64> {
    let t = s.trim().replace([',', ' '], "");
    if t.is_empty() {
        return None;
    }
    let (num, mult) = match t.chars().last()? {
        'k' | 'K' => (&t[..t.len() - 1], 1_000.0),
        'm' | 'M' => (&t[..t.len() - 1], 1_000_000.0),
        'b' | 'B' => (&t[..t.len() - 1], 1_000_000_000.0),
        _ => (&t[..], 1.0),
    };
    let v: f64 = num.parse().ok()?;
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    Some((v * mult) as u64)
}

/// Parses `90`, `1:30`, `01:02:03`, `PT1H2M3S`, `1h2m3s` into seconds.
pub fn parse_duration(s: &str) -> Option<u64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(n) = t.parse::<f64>() {
        return (n.is_finite() && n >= 0.0).then_some(n as u64);
    }
    if t.contains(':') {
        let mut total = 0u64;
        for part in t.split(':') {
            total = total
                .checked_mul(60)?
                .checked_add(part.trim().parse::<f64>().ok()? as u64)?;
        }
        return Some(total);
    }
    let body = t
        .strip_prefix("PT")
        .or_else(|| t.strip_prefix("pt"))
        .unwrap_or(t);
    let (mut total, mut num) = (0u64, String::new());
    for c in body.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let v: f64 = num.parse().ok()?;
        num.clear();
        let unit = match c.to_ascii_lowercase() {
            'h' => 3600.0,
            'm' => 60.0,
            's' => 1.0,
            _ => return None,
        };
        total = total.checked_add((v * unit) as u64)?;
    }
    num.is_empty().then_some(total)
}

/// Normalizes `2024-03-09`, `20240309`, `2024/03/09`, `2024-03-09T10:00:00Z`
/// to `YYYYMMDD`, the shape of yt-dlp's `upload_date`.
pub fn unified_date(s: &str) -> Option<String> {
    let digits: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '/' | '.'))
        .filter(char::is_ascii_digit)
        .collect();
    (digits.len() >= 8).then(|| digits[..8].to_string())
}

/// Collapses whitespace runs and trims.
pub fn clean_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
