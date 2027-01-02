//! Small helpers shared by extractors: logging-safe truncation, HTML
//! unescaping, regex lookups, number and date parsing.
//!
//! Each function is a total function over untrusted text: it returns `None` or a best-effort
//! value instead of panicking, which is why extractors can feed them whatever a page says
//! (`"12K views"`, `"PT1H2M3S"`, `"Nov 07, 2017"`). They are exercised by a fuzz target
//! (`fuzz/fuzz_targets/util_parsers.rs`).
//!
//! # Examples
//!
//! ```
//! use telluride::util::{parse_duration, str_to_int, truncate_for_log, unified_date};
//!
//! assert_eq!(parse_duration("1:02:03"), Some(3723));
//! assert_eq!(parse_duration("PT1H2M3S"), Some(3723));
//! assert_eq!(str_to_int("1.5M"), Some(1_500_000));
//! assert_eq!(unified_date("2024-03-09T10:00:00Z").as_deref(), Some("20240309"));
//! assert_eq!(truncate_for_log("0123456789", 4), "0123...");
//! ```

use regex::Regex;
use std::borrow::Cow;

/// Most requests an extractor keeps in flight at once (the thread cap of [`par_map`]): enough
/// to hide round-trip latency, few enough not to look like an attack to a CDN or exhaust a phone.
pub const MAX_PARALLEL: usize = 8;

/// `f` over `items` on up to [`MAX_PARALLEL`] threads, the answers in the order of `items`.
/// For the network waits that would otherwise add up one after another (a master playlist per
/// quality, a manifest per format): on a phone, where each round trip is slow, that is the
/// difference between one wait and ten.
///
/// Zero or one item runs on the calling thread. `f` must not panic: a panic in a worker
/// propagates when the scope ends.
///
/// # Examples
///
/// ```
/// use telluride::util::par_map;
///
/// let squares = par_map(&[1, 2, 3, 4], |n| n * n);
/// assert_eq!(squares, vec![1, 4, 9, 16]); // same order as the input
/// ```
pub fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < 2 {
        return items.iter().map(&f).collect();
    }
    let f = &f;
    let mut out: Vec<Option<R>> = items.iter().map(|_| None).collect();
    for (chunk, slots) in items.chunks(MAX_PARALLEL).zip(out.chunks_mut(MAX_PARALLEL)) {
        std::thread::scope(|scope| {
            for (item, slot) in chunk.iter().zip(slots.iter_mut()) {
                scope.spawn(move || *slot = Some(f(item)));
            }
        });
    }
    out.into_iter().flatten().collect()
}

/// Cuts `s` to at most `max` characters (on a char boundary) and appends
/// `...` when something was removed. Use it for any untrusted text that goes
/// into an error message: a response body can still carry a live token.
///
/// `max` counts characters, not bytes, so multi-byte text is never split.
///
/// # Examples
///
/// ```
/// use telluride::util::truncate_for_log;
///
/// assert_eq!(truncate_for_log("short", 10), "short");
/// assert_eq!(truncate_for_log("abcdefgh", 3), "abc...");
/// assert_eq!(truncate_for_log("ééé", 2), "éé...");
/// ```
pub fn truncate_for_log(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}...", &s[..i]),
        None => s.to_string(),
    }
}

/// Keeps website text on one CLI error line and prevents terminal control sequences.
pub(crate) fn error_line(message: &str) -> String {
    message.replace(char::is_control, " ")
}

/// Decodes the HTML entities that appear in titles and attributes: named ones
/// (the HTML 4 set plus `&quest;`, `&excl;` and the other punctuation names
/// HTML5 added) and numeric `&#NN;` / `&#xHH;` references.
///
/// Returns the input borrowed (no allocation) when it contains nothing to decode. Unknown or
/// malformed entities are left as written; `&nbsp;` becomes a plain space.
///
/// # Examples
///
/// ```
/// use telluride::util::html_unescape;
///
/// assert_eq!(html_unescape("Tom &amp; Jerry &#8211; &#x1F600;"), "Tom & Jerry \u{2013} \u{1F600}");
/// assert_eq!(html_unescape("&bogus; stays"), "&bogus; stays");
/// ```
pub fn html_unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        match tail.find(';').filter(|&semi| semi <= 16) {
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

/// One entity body (between `&` and `;`) to its character.
fn decode_entity(e: &str) -> Option<char> {
    if let Some(num) = e.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(code);
    }
    let i = NAMED.binary_search_by(|(n, _)| (*n).cmp(e)).ok()?;
    char::from_u32(NAMED[i].1)
}

/// Named entities (the HTML 4 set plus the ASCII-punctuation and common HTML5
/// names), sorted by name for binary search. `nbsp` is a plain space, as
/// elsewhere in the crate.
const NAMED: &[(&str, u32)] = &[
    ("AElig", 0xc6),
    ("AMP", 0x26),
    ("Aacute", 0xc1),
    ("Acirc", 0xc2),
    ("Agrave", 0xc0),
    ("Alpha", 0x391),
    ("Aring", 0xc5),
    ("Atilde", 0xc3),
    ("Auml", 0xc4),
    ("Beta", 0x392),
    ("COPY", 0xa9),
    ("Ccedil", 0xc7),
    ("Chi", 0x3a7),
    ("Dagger", 0x2021),
    ("Delta", 0x394),
    ("ETH", 0xd0),
    ("Eacute", 0xc9),
    ("Ecirc", 0xca),
    ("Egrave", 0xc8),
    ("Epsilon", 0x395),
    ("Eta", 0x397),
    ("Euml", 0xcb),
    ("GT", 0x3e),
    ("Gamma", 0x393),
    ("Hat", 0x5e),
    ("Iacute", 0xcd),
    ("Icirc", 0xce),
    ("Igrave", 0xcc),
    ("Iota", 0x399),
    ("Iuml", 0xcf),
    ("Kappa", 0x39a),
    ("LT", 0x3c),
    ("Lambda", 0x39b),
    ("Mu", 0x39c),
    ("NewLine", 0xa),
    ("NoBreak", 0x2060),
    ("Ntilde", 0xd1),
    ("Nu", 0x39d),
    ("OElig", 0x152),
    ("Oacute", 0xd3),
    ("Ocirc", 0xd4),
    ("Ograve", 0xd2),
    ("Omega", 0x3a9),
    ("Omicron", 0x39f),
    ("Oslash", 0xd8),
    ("Otilde", 0xd5),
    ("Ouml", 0xd6),
    ("Phi", 0x3a6),
    ("Pi", 0x3a0),
    ("Prime", 0x2033),
    ("Psi", 0x3a8),
    ("QUOT", 0x22),
    ("REG", 0xae),
    ("Rho", 0x3a1),
    ("Scaron", 0x160),
    ("Sigma", 0x3a3),
    ("THORN", 0xde),
    ("Tab", 0x9),
    ("Tau", 0x3a4),
    ("Theta", 0x398),
    ("Uacute", 0xda),
    ("Ucirc", 0xdb),
    ("Ugrave", 0xd9),
    ("UnderBar", 0x5f),
    ("Upsilon", 0x3a5),
    ("Uuml", 0xdc),
    ("VerticalLine", 0x7c),
    ("Xi", 0x39e),
    ("Yacute", 0xdd),
    ("Yuml", 0x178),
    ("ZeroWidthSpace", 0x200b),
    ("Zeta", 0x396),
    ("aacute", 0xe1),
    ("acirc", 0xe2),
    ("acute", 0xb4),
    ("aelig", 0xe6),
    ("agrave", 0xe0),
    ("alefsym", 0x2135),
    ("alpha", 0x3b1),
    ("amp", 0x26),
    ("and", 0x2227),
    ("ang", 0x2220),
    ("apos", 0x27),
    ("aring", 0xe5),
    ("ast", 0x2a),
    ("asymp", 0x2248),
    ("atilde", 0xe3),
    ("auml", 0xe4),
    ("bdquo", 0x201e),
    ("beta", 0x3b2),
    ("brvbar", 0xa6),
    ("bsol", 0x5c),
    ("bull", 0x2022),
    ("cap", 0x2229),
    ("ccedil", 0xe7),
    ("cedil", 0xb8),
    ("cent", 0xa2),
    ("check", 0x2713),
    ("chi", 0x3c7),
    ("circ", 0x2c6),
    ("clubs", 0x2663),
    ("colon", 0x3a),
    ("comma", 0x2c),
    ("commat", 0x40),
    ("cong", 0x2245),
    ("copy", 0xa9),
    ("crarr", 0x21b5),
    ("cup", 0x222a),
    ("curren", 0xa4),
    ("dArr", 0x21d3),
    ("dagger", 0x2020),
    ("darr", 0x2193),
    ("dash", 0x2010),
    ("deg", 0xb0),
    ("delta", 0x3b4),
    ("diams", 0x2666),
    ("divide", 0xf7),
    ("dollar", 0x24),
    ("eacute", 0xe9),
    ("ecirc", 0xea),
    ("egrave", 0xe8),
    ("empty", 0x2205),
    ("emsp", 0x2003),
    ("ensp", 0x2002),
    ("epsilon", 0x3b5),
    ("equals", 0x3d),
    ("equiv", 0x2261),
    ("eta", 0x3b7),
    ("eth", 0xf0),
    ("euml", 0xeb),
    ("euro", 0x20ac),
    ("excl", 0x21),
    ("exist", 0x2203),
    ("fnof", 0x192),
    ("forall", 0x2200),
    ("frac12", 0xbd),
    ("frac14", 0xbc),
    ("frac34", 0xbe),
    ("frasl", 0x2044),
    ("gamma", 0x3b3),
    ("ge", 0x2265),
    ("grave", 0x60),
    ("gt", 0x3e),
    ("hArr", 0x21d4),
    ("half", 0xbd),
    ("harr", 0x2194),
    ("hearts", 0x2665),
    ("heartsuit", 0x2665),
    ("hellip", 0x2026),
    ("hyphen", 0x2010),
    ("iacute", 0xed),
    ("icirc", 0xee),
    ("iexcl", 0xa1),
    ("igrave", 0xec),
    ("image", 0x2111),
    ("infin", 0x221e),
    ("int", 0x222b),
    ("iota", 0x3b9),
    ("iquest", 0xbf),
    ("isin", 0x2208),
    ("iuml", 0xef),
    ("kappa", 0x3ba),
    ("lArr", 0x21d0),
    ("lambda", 0x3bb),
    ("lang", 0x2329),
    ("laquo", 0xab),
    ("larr", 0x2190),
    ("lbrace", 0x7b),
    ("lbrack", 0x5b),
    ("lceil", 0x2308),
    ("lcub", 0x7b),
    ("ldquo", 0x201c),
    ("le", 0x2264),
    ("lfloor", 0x230a),
    ("lowast", 0x2217),
    ("lowbar", 0x5f),
    ("loz", 0x25ca),
    ("lpar", 0x28),
    ("lrm", 0x200e),
    ("lsaquo", 0x2039),
    ("lsqb", 0x5b),
    ("lsquo", 0x2018),
    ("lt", 0x3c),
    ("macr", 0xaf),
    ("mdash", 0x2014),
    ("micro", 0xb5),
    ("midast", 0x2a),
    ("middot", 0xb7),
    ("minus", 0x2212),
    ("mldr", 0x2026),
    ("mu", 0x3bc),
    ("nabla", 0x2207),
    ("nbsp", 0x20),
    ("ndash", 0x2013),
    ("ne", 0x2260),
    ("ni", 0x220b),
    ("not", 0xac),
    ("notin", 0x2209),
    ("nsub", 0x2284),
    ("ntilde", 0xf1),
    ("nu", 0x3bd),
    ("num", 0x23),
    ("oacute", 0xf3),
    ("ocirc", 0xf4),
    ("oelig", 0x153),
    ("ograve", 0xf2),
    ("oline", 0x203e),
    ("omega", 0x3c9),
    ("omicron", 0x3bf),
    ("oplus", 0x2295),
    ("or", 0x2228),
    ("ordf", 0xaa),
    ("ordm", 0xba),
    ("oslash", 0xf8),
    ("otilde", 0xf5),
    ("otimes", 0x2297),
    ("ouml", 0xf6),
    ("para", 0xb6),
    ("part", 0x2202),
    ("percnt", 0x25),
    ("period", 0x2e),
    ("permil", 0x2030),
    ("perp", 0x22a5),
    ("phi", 0x3c6),
    ("pi", 0x3c0),
    ("piv", 0x3d6),
    ("plus", 0x2b),
    ("plusmn", 0xb1),
    ("pound", 0xa3),
    ("prime", 0x2032),
    ("prod", 0x220f),
    ("prop", 0x221d),
    ("psi", 0x3c8),
    ("quest", 0x3f),
    ("quot", 0x22),
    ("rArr", 0x21d2),
    ("radic", 0x221a),
    ("rang", 0x232a),
    ("raquo", 0xbb),
    ("rarr", 0x2192),
    ("rbrace", 0x7d),
    ("rbrack", 0x5d),
    ("rceil", 0x2309),
    ("rcub", 0x7d),
    ("rdquo", 0x201d),
    ("real", 0x211c),
    ("reg", 0xae),
    ("rfloor", 0x230b),
    ("rho", 0x3c1),
    ("rlm", 0x200f),
    ("rpar", 0x29),
    ("rsaquo", 0x203a),
    ("rsqb", 0x5d),
    ("rsquo", 0x2019),
    ("sbquo", 0x201a),
    ("scaron", 0x161),
    ("sdot", 0x22c5),
    ("sect", 0xa7),
    ("semi", 0x3b),
    ("shy", 0xad),
    ("sigma", 0x3c3),
    ("sigmaf", 0x3c2),
    ("sim", 0x223c),
    ("sol", 0x2f),
    ("spades", 0x2660),
    ("star", 0x2606),
    ("sub", 0x2282),
    ("sube", 0x2286),
    ("sum", 0x2211),
    ("sup", 0x2283),
    ("sup1", 0xb9),
    ("sup2", 0xb2),
    ("sup3", 0xb3),
    ("supe", 0x2287),
    ("szlig", 0xdf),
    ("tau", 0x3c4),
    ("there4", 0x2234),
    ("theta", 0x3b8),
    ("thetasym", 0x3d1),
    ("thinsp", 0x2009),
    ("thorn", 0xfe),
    ("tilde", 0x2dc),
    ("times", 0xd7),
    ("trade", 0x2122),
    ("uArr", 0x21d1),
    ("uacute", 0xfa),
    ("uarr", 0x2191),
    ("ucirc", 0xfb),
    ("ugrave", 0xf9),
    ("uml", 0xa8),
    ("upsih", 0x3d2),
    ("upsilon", 0x3c5),
    ("uuml", 0xfc),
    ("verbar", 0x7c),
    ("vert", 0x7c),
    ("weierp", 0x2118),
    ("xi", 0x3be),
    ("yacute", 0xfd),
    ("yen", 0xa5),
    ("yuml", 0xff),
    ("zeta", 0x3b6),
    ("zwj", 0x200d),
    ("zwnj", 0x200c),
];

/// First capture group (or the whole match if the pattern has none) of the
/// first pattern that matches `text`. Patterns are tried in the order given, which is how an
/// extractor expresses "the new page layout, else the old one".
///
/// # Examples
///
/// ```
/// use regex::Regex;
/// use telluride::util::search_regex;
///
/// let new = Regex::new(r#"data-id="(\d+)""#).unwrap();
/// let old = Regex::new(r"video_id=(\d+)").unwrap();
/// assert_eq!(search_regex(&[&new, &old], "x video_id=42 y"), Some("42"));
/// assert_eq!(search_regex(&[&new, &old], "nothing"), None);
/// ```
pub fn search_regex<'a>(patterns: &[&Regex], text: &'a str) -> Option<&'a str> {
    patterns.iter().find_map(|re| {
        re.captures(text)
            .and_then(|c| c.get(1).or_else(|| c.get(0)))
            .map(|m| m.as_str())
    })
}

/// Turns the `Set-Cookie` lines of an answer (joined by `\n`, as
/// `http::UreqFetcher` keeps repeated headers) into the value of a `Cookie`
/// header: `name=value` pairs only, a later line replacing an earlier one with
/// the same name, deleted (`=deleted`) and empty cookies left out. Attributes
/// (`Path`, `Expires`, `HttpOnly`, ...) are dropped. Used to carry a session from a first request to the
/// next.
///
/// # Examples
///
/// ```
/// use telluride::util::cookie_header;
///
/// let set_cookie = "a=1; Path=/; HttpOnly\nb=2; Secure\na=3\nold=deleted; Max-Age=0";
/// assert_eq!(cookie_header(set_cookie), "a=3; b=2");
/// ```
pub fn cookie_header(set_cookie_lines: &str) -> String {
    let mut jar: Vec<(&str, &str)> = Vec::new();
    for line in set_cookie_lines.lines() {
        let pair = line.split(';').next().unwrap_or("").trim();
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() || value.is_empty() || value == "deleted" {
            continue;
        }
        match jar.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = value,
            None => jar.push((name, value)),
        }
    }
    jar.iter()
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Parses a count as sites write it: `1234`, `1,234`, `12K`, `1.5M`, `2B` (case-insensitive
/// suffixes; thousands separators and spaces ignored). `None` for anything else, including
/// negative or non-finite numbers.
///
/// # Examples
///
/// ```
/// use telluride::util::str_to_int;
///
/// assert_eq!(str_to_int("1,234"), Some(1234));
/// assert_eq!(str_to_int("12k"), Some(12_000));
/// assert_eq!(str_to_int("2B"), Some(2_000_000_000));
/// assert_eq!(str_to_int("lots"), None);
/// assert_eq!(str_to_int("-5"), None);
/// ```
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

/// Parses `90`, `1:30`, `01:02:03`, `PT1H2M3S`, `1h2m3s` and spelled-out
/// `28 min`, `1 hour 2 minutes` into seconds. A bare number is seconds; `h:m:s` groups
/// are base 60. `None` when the text is not a duration (or overflows).
///
/// # Examples
///
/// ```
/// use telluride::util::parse_duration;
///
/// assert_eq!(parse_duration("90"), Some(90));
/// assert_eq!(parse_duration("1:30"), Some(90));
/// assert_eq!(parse_duration("PT1H2M3S"), Some(3723));
/// assert_eq!(parse_duration("1h2m3s"), Some(3723));
/// assert_eq!(parse_duration("28 min"), Some(1680));
/// assert_eq!(parse_duration("soon"), None);
/// ```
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
    parse_compact(body).or_else(|| parse_words(t))
}

/// `1h2m3s`: digits immediately followed by one unit letter.
fn parse_compact(body: &str) -> Option<u64> {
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

/// `1 hour 2 minutes`, `28 min`, `45 sec`, `2 days`: numbers with spelled-out
/// units, separated by spaces, commas or `and`. Anything else is rejected.
fn parse_words(t: &str) -> Option<u64> {
    let lower = t.to_ascii_lowercase();
    let unit = crate::re!(
        r"(\d+(?:\.\d+)?)\s*(days?|d|hours?|hrs?|h|minutes?|mins?|m|seconds?|secs?|s)\b"
    );
    let mut total = 0f64;
    let mut found = false;
    for c in unit.captures_iter(&lower) {
        let v: f64 = c[1].parse().ok()?;
        total += v * match c[2].chars().next()? {
            'd' => 86_400.0,
            'h' => 3_600.0,
            'm' => 60.0,
            _ => 1.0,
        };
        found = true;
    }
    let rest = unit.replace_all(&lower, "");
    let clean = rest
        .split(|c: char| c.is_whitespace() || c == ',')
        .all(|w| w.is_empty() || w == "and");
    (found && clean && total.is_finite()).then_some(total as u64)
}

/// Normalizes `2024-03-09`, `20240309`, `2024/03/09`, `2024-03-09T10:00:00Z`
/// to `YYYYMMDD`, the shape of yt-dlp's `upload_date`. Only the leading numeric date is read
/// (time and zone are ignored, no calendar validation); `None` when fewer than eight digits
/// lead the text. For month names see [`scrape::text_date`](crate::scrape::text_date).
///
/// # Examples
///
/// ```
/// use telluride::util::unified_date;
///
/// assert_eq!(unified_date("2024/03/09").as_deref(), Some("20240309"));
/// assert_eq!(unified_date("20240309").as_deref(), Some("20240309"));
/// assert_eq!(unified_date("March 9").as_deref(), None);
/// ```
pub fn unified_date(s: &str) -> Option<String> {
    let digits: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '/' | '.'))
        .filter(char::is_ascii_digit)
        .collect();
    (digits.len() >= 8).then(|| digits[..8].to_string())
}

/// Collapses whitespace runs (including newlines and tabs) into single spaces and trims.
///
/// # Examples
///
/// ```
/// assert_eq!(telluride::util::clean_text("  a \n\t b  "), "a b");
/// ```
pub fn clean_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
