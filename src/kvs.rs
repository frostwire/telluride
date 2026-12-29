//! KVS (Kernel Video Sharing) pages: the `kt_player` that hundreds of tube sites run.
//!
//! Port of yt-dlp's `GenericIE._extract_kvs`, `_kvs_get_real_url` and
//! `_kvs_get_license_token`. The page carries `var flashvars = { ... }` with `video_url`,
//! `video_alt_url`, ... Their `get_file` links may be obfuscated (`function/0/...`): 32
//! characters of the hash segment are permuted by a key derived from `license_code`. The plain
//! `contentUrl` / `og:video` of such a page is a trap (it redirects to an "ip-limit" video), so
//! this runs before the other generic scraping.
//!
//! Deviation from yt-dlp: the title is `flashvars.video_title` when the page has one, which is
//! the video's own name; yt-dlp reads the page's `<h1>`/`<title>`, which sites often suffix.
//!
//! This is not an [`Extractor`](crate::extractor::Extractor) of its own: a KVS site can be on any
//! domain, so [`scrape`] is called by [`extractor::generic`](crate::extractor::generic) first, and
//! by site extractors that know their site runs KVS. [`is_kvs_page`] is the cheap test,
//! [`license_token`] and [`real_url`] are the de-obfuscation, exposed because they are pure
//! functions worth testing (and fuzzing) alone.
//!
//! # Examples
//!
//! ```
//! use telluride::kvs::is_kvs_page;
//!
//! let page = r#"<script src="https://cdn.example.com/player/kt_player.js?v=5.5.1"></script>"#;
//! assert!(is_kvs_page(page));
//! assert!(!is_kvs_page("<html>plain page</html>"));
//! ```

use crate::html;
use crate::model::{Format, Info};
use crate::scrape::{ranked, sort_ranked};
use crate::url::Url;
use crate::util::{clean_text, parse_duration, unified_date};
use regex::Regex;
use std::sync::OnceLock;

/// Length of the obfuscated hash KVS permutes.
const HASH_LENGTH: usize = 32;
/// Marks a `video_url` whose hash segment is permuted.
const OBFUSCATED_PREFIX: &str = "function/0/";

/// Compiles `pattern` once and caches it in `cell` (literals only: cannot fail on input).
fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex"))
}

/// Whether the page loads KVS's player: yt-dlp's two markers, the `kt_player.js?v=` script and
/// the older `kt_player('id', '.../kt_player.swf?v=...', ...)` call. A cheap regex test; no
/// network, linear time.
pub fn is_kvs_page(page: &str) -> bool {
    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    static SWF: OnceLock<Regex> = OnceLock::new();
    re(
        &SCRIPT,
        r#"(?s)<script\b[^>]+?\bsrc\s*=\s*["']https?://[^?#"']+/kt_player\.js\?v=\d+(?:\.\d+)+["'][^>]*>"#,
    )
    .is_match(page)
        || re(
            &SWF,
            r#"kt_player\s*\(\s*["'][^"']+["']\s*,\s*["']https?://[^?#"']+/kt_player\.swf\?v=\d+(?:\.\d+)+["']\s*,"#,
        )
        .is_match(page)
}

/// yt-dlp's `_kvs_get_license_token`: the swap key derived from `license_code` (`$` and digits).
/// `None` for a code that is not all digits or too long to compute (more than 19 digits, which
/// would overflow the arithmetic: a hostile page cannot panic it).
///
/// # Examples
///
/// ```
/// use telluride::kvs::license_token;
///
/// assert!(license_token("$123456789012345").is_some());
/// assert_eq!(license_token("not-digits"), None);
/// assert_eq!(license_token(""), None);
/// ```
pub fn license_token(license_code: &str) -> Option<Vec<u32>> {
    let code = license_code.replace('$', "");
    if code.is_empty() || code.len() > 19 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let values: Vec<u32> = code.bytes().map(|b| u32::from(b - b'0')).collect();
    let modlicense = code.replace('0', "1");
    let center = modlicense.len() / 2;
    let front: u64 = modlicense[..=center.min(modlicense.len() - 1)]
        .parse()
        .ok()?;
    let back: u64 = modlicense[center..].parse().ok()?;
    let product = 4u64.checked_mul(front.abs_diff(back))?.to_string();
    let digits: Vec<u32> = product
        .bytes()
        .take(center + 1)
        .map(|b| u32::from(b - b'0'))
        .collect();
    let mut token = Vec::with_capacity(digits.len() * 4);
    for (index, current) in digits.iter().enumerate() {
        for offset in 0..4 {
            token.push((values.get(index + offset)? + current) % 10);
        }
    }
    Some(token)
}

/// yt-dlp's `_kvs_get_real_url`: `function/0/<url>` is decoded by permuting the first 32
/// characters of the URL path's fourth segment; anything else is returned unchanged. `None` when
/// the URL or the license code cannot be decoded (a short code, a path without the hash).
///
/// # Examples
///
/// ```
/// use telluride::kvs::real_url;
///
/// // A plain link needs no decoding, whatever the license says.
/// assert_eq!(
///     real_url("https://cdn.example.com/get_file/1/abc/1/2/2.mp4/", "").as_deref(),
///     Some("https://cdn.example.com/get_file/1/abc/1/2/2.mp4/")
/// );
/// // An obfuscated one with a bad license code cannot be decoded.
/// assert_eq!(real_url("function/0/https://cdn.example.com/get_file/1/h/1/2/2.mp4/", "x"), None);
/// ```
pub fn real_url(video_url: &str, license_code: &str) -> Option<String> {
    let Some(rest) = video_url.strip_prefix(OBFUSCATED_PREFIX) else {
        return Some(video_url.to_string());
    };
    let token = license_token(license_code)?;
    if token.len() < HASH_LENGTH {
        return None;
    }
    let scheme_end = rest.find("://")? + 3;
    let path_start = scheme_end + rest[scheme_end..].find('/')?;
    let path_end = rest[path_start..]
        .find(['?', '#'])
        .map_or(rest.len(), |i| path_start + i);
    let (head, path, tail) = (
        &rest[..path_start],
        &rest[path_start..path_end],
        &rest[path_end..],
    );

    let mut parts: Vec<String> = path.split('/').map(str::to_string).collect();
    let segment = parts.get(3)?;
    let hash: Vec<char> = segment.chars().take(HASH_LENGTH).collect();
    if hash.len() < HASH_LENGTH {
        return None;
    }
    let mut indices: Vec<usize> = (0..HASH_LENGTH).collect();
    let mut accum = 0usize;
    for src in (0..HASH_LENGTH).rev() {
        accum += token[src] as usize;
        let dest = (src + accum) % HASH_LENGTH;
        indices.swap(src, dest);
    }
    let permuted: String = indices.iter().map(|&i| hash[i]).collect();
    let remainder: String = segment.chars().skip(HASH_LENGTH).collect();
    parts[3] = format!("{permuted}{remainder}");
    Some(format!("{head}{}{tail}", parts.join("/")))
}

/// The `key: value` pairs of the page's `var flashvars = { ... }`, in order. Values are decoded
/// JavaScript strings, or the raw text of a bare token.
fn flashvars(page: &str) -> Option<Vec<(String, String)>> {
    static START: OnceLock<Regex> = OnceLock::new();
    let m = re(&START, r"\bvar\s+flashvars\s*=\s*\{").find(page)?;
    let body = object_body(&page[m.end()..])?;
    Some(pairs(body))
}

/// The text up to the `}` that closes an object whose `{` was just consumed.
fn object_body(text: &str) -> Option<&str> {
    let (mut depth, mut quote, mut esc) = (1usize, None::<u8>, false);
    for (i, &b) in text.as_bytes().iter().enumerate() {
        if let Some(q) = quote {
            match (esc, b) {
                (true, _) => esc = false,
                (false, b'\\') => esc = true,
                (false, c) if c == q => quote = None,
                _ => {}
            }
            continue;
        }
        match b {
            b'\'' | b'"' => quote = Some(b),
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[..i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn pairs(body: &str) -> Vec<(String, String)> {
    let b = body.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b',') {
            i += 1;
        }
        let key_start = i;
        let key = if i < b.len() && (b[i] == b'\'' || b[i] == b'"') {
            let (s, end) = js_string(body, i);
            i = end;
            s
        } else {
            while i < b.len() && b[i] != b':' && !b[i].is_ascii_whitespace() {
                i += 1;
            }
            body[key_start..i].to_string()
        };
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b':' {
            // not a pair: skip to the next separator
            while i < b.len() && b[i] != b',' {
                i += 1;
            }
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < b.len() && (b[i] == b'\'' || b[i] == b'"') {
            let (s, end) = js_string(body, i);
            i = end;
            out.push((key, s));
            // anything after the string (a concatenation) up to the separator is ignored
            while i < b.len() && b[i] != b',' {
                i += 1;
            }
        } else {
            let start = i;
            let (mut depth, mut quote) = (0usize, None::<u8>);
            while i < b.len() {
                let c = b[i];
                if let Some(q) = quote {
                    if c == b'\\' {
                        i += 1;
                    } else if c == q {
                        quote = None;
                    }
                } else if c == b'\'' || c == b'"' {
                    quote = Some(c);
                } else if matches!(c, b'{' | b'[' | b'(') {
                    depth += 1;
                } else if matches!(c, b'}' | b']' | b')') {
                    depth = depth.saturating_sub(1);
                } else if c == b',' && depth == 0 {
                    break;
                }
                i += 1;
            }
            out.push((key, body[start..i.min(body.len())].trim().to_string()));
        }
    }
    out
}

/// Read one UTF-16 unit after the escape prefix. A sign is not a hex digit.
fn hex_unit(text: &str) -> Option<u16> {
    let digits = text.get(..4)?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(digits, 16).ok()
}

/// Consume a second escape only if it completes a surrogate pair.
fn unicode_escape(text: &str) -> Option<(char, usize)> {
    let first = hex_unit(text)?;
    let mut len = 4;
    let mut scalar = u32::from(first);
    if (0xd800..=0xdbff).contains(&first) {
        if let Some(low) = text[4..]
            .strip_prefix(r"\u")
            .and_then(hex_unit)
            .filter(|unit| (0xdc00..=0xdfff).contains(unit))
        {
            scalar = 0x10000 + ((scalar - 0xd800) << 10) + (u32::from(low) - 0xdc00);
            len += 6;
        }
    }
    Some((
        char::from_u32(scalar).unwrap_or(char::REPLACEMENT_CHARACTER),
        len,
    ))
}

/// Decodes the JavaScript string literal that starts at `start` (a quote); returns it and the
/// index after the closing quote.
fn js_string(text: &str, start: usize) -> (String, usize) {
    let b = text.as_bytes();
    let quote = b[start];
    let mut out = String::new();
    let mut i = start + 1;
    while i < b.len() && b[i] != quote {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            match b[i] {
                b'n' => out.push('\n'),
                b't' => out.push('\t'),
                b'r' => {}
                b'u' if i + 4 < b.len() => {
                    if let Some((c, len)) = unicode_escape(&text[i + 1..]) {
                        out.push(c);
                        i += len;
                    }
                }
                b'x' if i + 2 < b.len() => {
                    if let Some(c) = text
                        .get(i + 1..i + 3)
                        .and_then(|h| u8::from_str_radix(h, 16).ok())
                    {
                        out.push(char::from(c));
                        i += 2;
                    }
                }
                _ => {
                    let ch = text[i..].chars().next().unwrap_or('\\');
                    out.push(ch);
                    i += ch.len_utf8() - 1;
                }
            }
            i += 1;
        } else {
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, (i + 1).min(b.len()))
}

/// yt-dlp's `parse_resolution`: `WxH`, `720p`/`1080i`, `4k`/`8k`, as (width, height).
fn parse_resolution(s: &str) -> Option<(Option<u32>, Option<u32>)> {
    static WXH: OnceLock<Regex> = OnceLock::new();
    static P: OnceLock<Regex> = OnceLock::new();
    static K: OnceLock<Regex> = OnceLock::new();
    if let Some(c) = re(
        &WXH,
        r"(?:^|[^a-zA-Z0-9])(\d+)\s*[xX\u{d7},]\s*(\d+)(?:[^a-zA-Z0-9]|$)",
    )
    .captures(s)
    {
        return Some((c[1].parse().ok(), c[2].parse().ok()));
    }
    if let Some(c) = re(&P, r"\b(\d+)[pPiI]\b").captures(s) {
        return Some((None, c[1].parse().ok()));
    }
    if let Some(c) = re(&K, r"\b([48])[kK]\b").captures(s) {
        return Some((None, c[1].parse::<u32>().ok().map(|n| n * 540)));
    }
    None
}

fn get<'a>(vars: &'a [(String, String)], key: &str) -> Option<&'a str> {
    vars.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

fn is_url_key(key: &str) -> bool {
    let rest = key
        .strip_prefix("video_url")
        .or_else(|| key.strip_prefix("video_alt_url"));
    rest.is_some_and(|r| r.bytes().all(|b| b.is_ascii_digit()))
}

/// The video of a KVS page, or `None` when the page does not run kt_player or offers no
/// `get_file` stream. Formats are worst to best; one without a known resolution ranks above the
/// sized ones, as yt-dlp's `quality: 1` makes it. `page_url` is used to resolve relative links
/// and is sent as the `Referer` the CDN checks.
///
/// # Examples
///
/// ```
/// use telluride::{kvs::scrape, url::Url};
///
/// let url = Url::parse("https://tube.example/video/1/").unwrap();
/// assert!(scrape(&url, "<html>not a KVS page</html>").is_none());
/// ```
pub fn scrape(page_url: &Url, page: &str) -> Option<Info> {
    if !is_kvs_page(page) {
        return None;
    }
    let vars = flashvars(page)?;
    let license = get(&vars, "license_code").unwrap_or("");
    let referer = page_url.to_string();

    let mut items = Vec::new();
    for (key, value) in vars.iter().filter(|(k, _)| is_url_key(k)) {
        if !value.contains("/get_file/") {
            continue;
        }
        let Some(real) = real_url(value, license) else {
            continue;
        };
        let Ok(url) = page_url.join(&real) else {
            continue;
        };
        let format_id = get(&vars, &format!("{key}_text"))
            .unwrap_or(key)
            .to_string();
        let mut f = Format::new(format_id.clone(), url.to_string(), "mp4");
        f.vcodec = "unknown".into();
        f.acodec = "unknown".into();
        f.protocol = Some(url.scheme.clone());
        f.http_headers.insert("Referer".into(), referer.clone());
        let res = parse_resolution(&format_id).or_else(|| parse_resolution(value));
        if let Some((w, h)) = res {
            f.width = w;
            f.height = h;
        }
        let quality = f.height.is_none().then_some(1.0);
        items.push(ranked(f, quality, None));
    }
    if items.is_empty() {
        return None;
    }
    let formats = sort_ranked(items, &[]);

    let title = get(&vars, "video_title")
        .map(clean_text)
        .or_else(|| page_title(page))
        .or_else(|| get(&vars, "video_id").map(str::to_string))
        .unwrap_or_default();
    let id = get(&vars, "video_id").unwrap_or_default().to_string();
    let thumbnail = get(&vars, "preview_url").and_then(|t| {
        let t = if t.starts_with("//") {
            format!("{}:{t}", page_url.scheme)
        } else {
            t.to_string()
        };
        page_url.join(&t).ok().map(|u| u.to_string())
    });
    let ld = html::json_ld(page)
        .into_iter()
        .find(|v| v.get("@type").and_then(|t| t.as_str()) == Some("VideoObject"));
    let ld_str = |key: &str| {
        ld.as_ref()
            .and_then(|v| v.get(key))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    Some(Info {
        id,
        title,
        ext: "mp4".into(),
        extractor: "generic".into(),
        extractor_key: "Generic".into(),
        webpage_url: referer,
        thumbnail,
        description: html::meta_content(page, &["og:description", "description"]),
        duration: ld_str("duration").and_then(|d| parse_duration(&d)),
        upload_date: ld_str("uploadDate").and_then(|d| unified_date(&d)),
        formats,
        ..Info::default()
    })
}

/// yt-dlp's title: the page's `<h1>` or `<title>` without a `Video: ` prefix.
fn page_title(page: &str) -> Option<String> {
    static H1: OnceLock<Regex> = OnceLock::new();
    let from_h1 = re(&H1, r"(?is)<h1\b[^>]*>(.*?)</h1>")
        .captures(page)
        .map(|c| clean_text(&crate::util::html_unescape(&c[1])))
        .filter(|t| !t.is_empty());
    from_h1
        .or_else(|| html::title(page))
        .map(|t| t.strip_prefix("Video: ").map_or(t.clone(), str::to_string))
}
