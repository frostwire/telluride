//! Tolerant HTML scraping: meta tags, `<video>`/`<source>` tags, JSON-LD.
//!
//! These are regex scanners, not a DOM. They never panic and never recurse,
//! and are a fuzz target (`fuzz/fuzz_targets/html_scrape.rs`).
//!
//! Real pages are not well-formed XML, and a full HTML parser would be a large dependency for
//! what extractors need: the `og:video` meta tag, the `<video src>` element, the JSON-LD blob.
//! So each function runs a compiled regular expression over the text and returns owned
//! strings. The `regex` crate matches in linear time, which is what makes "never panics, cannot
//! be made slow by a hostile page" true. Values are HTML-unescaped
//! ([`util::html_unescape`](crate::util::html_unescape)).
//!
//! # Examples
//!
//! ```
//! use telluride::html;
//!
//! let page = r#"<html><head><title> My  page </title>
//!   <meta property="og:video" content="https://cdn.example.com/v.mp4">
//!   <script type="application/ld+json">{"@type":"VideoObject","name":"Clip"}</script>
//!   </head><body><video src="/media/clip.webm"></video></body></html>"#;
//!
//! assert_eq!(html::title(page).as_deref(), Some("My page"));
//! assert_eq!(
//!     html::meta_content(page, &["og:video"]).as_deref(),
//!     Some("https://cdn.example.com/v.mp4")
//! );
//! assert_eq!(html::media_sources(page)[0].url, "/media/clip.webm");
//! assert_eq!(html::json_ld(page)[0]["name"], "Clip");
//! ```

use crate::util::html_unescape;
use regex::Regex;
use std::sync::OnceLock;

/// Compiles `pattern` once per process and caches it in `cell`. The patterns are literals in
/// this file, so the `expect` can only fail at the first test run, never on input.
fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex is valid"))
}

/// Parses the attributes of one start tag (`<meta a="b" c=d>`), names lower-cased,
/// values HTML-unescaped. Values may be double-quoted, single-quoted or bare; a repeated
/// attribute appears repeatedly, in order.
///
/// # Examples
///
/// ```
/// let attrs = telluride::html::attributes(r#"<meta Property="og:title" content='A &amp; B' x=1>"#);
/// assert_eq!(attrs[0], ("property".to_string(), "og:title".to_string()));
/// assert_eq!(attrs[1], ("content".to_string(), "A & B".to_string()));
/// assert_eq!(attrs[2], ("x".to_string(), "1".to_string()));
/// ```
pub fn attributes(tag: &str) -> Vec<(String, String)> {
    static ATTR: OnceLock<Regex> = OnceLock::new();
    let r = re(
        &ATTR,
        r#"(?s)([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#,
    );
    r.captures_iter(tag)
        .map(|c| {
            let value = c
                .get(2)
                .or_else(|| c.get(3))
                .or_else(|| c.get(4))
                .map_or("", |m| m.as_str());
            (c[1].to_ascii_lowercase(), html_unescape(value).into_owned())
        })
        .collect()
}

/// The value of attribute `name` (lower-case) in `tag`, the first one when repeated.
///
/// # Examples
///
/// ```
/// assert_eq!(
///     telluride::html::attr(r#"<source src="a.mp4" type="video/mp4">"#, "type").as_deref(),
///     Some("video/mp4")
/// );
/// ```
pub fn attr(tag: &str, name: &str) -> Option<String> {
    attributes(tag)
        .into_iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
}

/// All start tags named `name` (`meta`, `video`, `audio`; anything else means `source`), as text.
fn tags<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    static META: OnceLock<Regex> = OnceLock::new();
    static VIDEO: OnceLock<Regex> = OnceLock::new();
    static SOURCE: OnceLock<Regex> = OnceLock::new();
    static AUDIO: OnceLock<Regex> = OnceLock::new();
    let r = match name {
        "meta" => re(&META, r"(?is)<meta\s[^>]*>"),
        "video" => re(&VIDEO, r"(?is)<video\s[^>]*>"),
        "audio" => re(&AUDIO, r"(?is)<audio\s[^>]*>"),
        _ => re(&SOURCE, r"(?is)<source\s[^>]*>"),
    };
    r.find_iter(html).map(|m| m.as_str()).collect()
}

/// The `content` of the first `<meta>` whose `property`, `name` or `itemprop`
/// equals one of `names` (checked in the order given, compared case-insensitively). Empty
/// contents are skipped, so a placeholder `content=""` falls through to the next candidate.
///
/// # Examples
///
/// ```
/// use telluride::html::meta_content;
///
/// let page = r#"<meta name="og:description" content="T"><meta property="og:title" content="O">"#;
/// // The order of `names` decides, not the order in the page.
/// assert_eq!(meta_content(page, &["og:title", "og:description"]).as_deref(), Some("O"));
/// assert_eq!(meta_content(page, &["og:image"]), None);
/// ```
pub fn meta_content(html: &str, names: &[&str]) -> Option<String> {
    let metas: Vec<Vec<(String, String)>> =
        tags(html, "meta").into_iter().map(attributes).collect();
    names.iter().find_map(|wanted| {
        metas.iter().find_map(|attrs| {
            let matches = attrs.iter().any(|(k, v)| {
                matches!(k.as_str(), "property" | "name" | "itemprop")
                    && v.eq_ignore_ascii_case(wanted)
            });
            matches
                .then(|| {
                    attrs
                        .iter()
                        .find(|(k, _)| k == "content")
                        .map(|(_, v)| v.clone())
                })
                .flatten()
                .filter(|v| !v.is_empty())
        })
    })
}

/// The page `<title>`, unescaped and whitespace-collapsed; `None` when missing or empty.
///
/// # Examples
///
/// ```
/// assert_eq!(
///     telluride::html::title("<title>\n  Tom &amp; Jerry \n</title>").as_deref(),
///     Some("Tom & Jerry")
/// );
/// ```
pub fn title(html: &str) -> Option<String> {
    static TITLE: OnceLock<Regex> = OnceLock::new();
    let r = re(&TITLE, r"(?is)<title[^>]*>(.*?)</title>");
    r.captures(html)
        .map(|c| crate::util::clean_text(&html_unescape(&c[1])))
        .filter(|t| !t.is_empty())
}

/// A media element source found in the page, as returned by [`media_sources`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaSource {
    /// The `src` exactly as written: possibly relative, so resolve it with
    /// [`Url::join`](crate::url::Url::join).
    pub url: String,
    /// The `type` attribute, if present.
    pub mime: Option<String>,
    /// True for an `<audio>` tag, even when it omits its media type.
    pub is_audio: bool,
}

/// `src` of every `<video>`, `<audio>` and `<source>` tag, in document order
/// of tag kind (video tags first, then audio, then source). Tags without a `src`, and
/// `blob:` / `data:` sources (nothing a downloader can fetch), are skipped.
///
/// # Examples
///
/// ```
/// use telluride::html::media_sources;
///
/// let page = r#"<video src="blob:abc"></video><video><source src="a.mp4" type="video/mp4"></video>"#;
/// let found = media_sources(page);
/// assert_eq!(found.len(), 1);
/// assert_eq!(found[0].mime.as_deref(), Some("video/mp4"));
/// ```
pub fn media_sources(html: &str) -> Vec<MediaSource> {
    ["video", "audio", "source"]
        .into_iter()
        .flat_map(|kind| tags(html, kind).into_iter().map(move |tag| (kind, tag)))
        .filter_map(|(kind, tag)| {
            let attrs = attributes(tag);
            let src = attrs
                .iter()
                .find(|(k, _)| k == "src")
                .map(|(_, v)| v.clone())?;
            let mime = attrs
                .iter()
                .find(|(k, _)| k == "type")
                .map(|(_, v)| v.clone());
            (!src.is_empty() && !src.starts_with("blob:") && !src.starts_with("data:")).then_some(
                MediaSource {
                    url: src,
                    mime,
                    is_audio: kind == "audio",
                },
            )
        })
        .collect()
}

/// Every JSON object inside `<script type="application/ld+json">`. Arrays and
/// `@graph` wrappers are flattened (to a bounded depth); blocks that are not valid JSON are
/// ignored. Sites publish `VideoObject` data there, with a `contentUrl`.
///
/// # Examples
///
/// ```
/// let page = r#"<script type="application/ld+json">[{"a":1},{"@graph":[{"b":2}]}]</script>"#;
/// let objects = telluride::html::json_ld(page);
/// assert_eq!(objects.len(), 2);
/// assert_eq!(objects[1]["b"], 2);
/// ```
pub fn json_ld(html: &str) -> Vec<serde_json::Value> {
    static LD: OnceLock<Regex> = OnceLock::new();
    let r = re(
        &LD,
        r#"(?is)<script[^>]+type\s*=\s*["']application/ld\+json["'][^>]*>(.*?)</script>"#,
    );
    let mut out = Vec::new();
    for c in r.captures_iter(html) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(c[1].trim()) {
            flatten_ld(v, &mut out, 0);
        }
    }
    out
}

/// Flattens arrays and `@graph` wrappers into `out`; deeper than 4 levels is dropped, which bounds
/// the recursion whatever a hostile page nests.
fn flatten_ld(v: serde_json::Value, out: &mut Vec<serde_json::Value>, depth: u8) {
    if depth > 4 {
        return;
    }
    match v {
        serde_json::Value::Array(items) => items
            .into_iter()
            .for_each(|i| flatten_ld(i, out, depth + 1)),
        serde_json::Value::Object(ref m) if m.contains_key("@graph") => {
            if let Some(g) = m.get("@graph").cloned() {
                flatten_ld(g, out, depth + 1);
            }
        }
        other => out.push(other),
    }
}
