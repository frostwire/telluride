//! Tolerant HTML scraping: meta tags, `<video>`/`<source>` tags, JSON-LD.
//!
//! These are regex scanners, not a DOM. They never panic and never recurse,
//! and are a fuzz target (`fuzz/fuzz_targets/html_scrape.rs`).

use crate::util::html_unescape;
use regex::Regex;
use std::sync::OnceLock;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex is valid"))
}

/// Parses the attributes of one start tag (`<meta a="b" c=d>`), names lower-cased,
/// values HTML-unescaped.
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

/// The value of attribute `name` in `tag`.
pub fn attr(tag: &str, name: &str) -> Option<String> {
    attributes(tag)
        .into_iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
}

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
/// equals one of `names` (checked in the order given).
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

/// The page `<title>`, unescaped and whitespace-collapsed.
pub fn title(html: &str) -> Option<String> {
    static TITLE: OnceLock<Regex> = OnceLock::new();
    let r = re(&TITLE, r"(?is)<title[^>]*>(.*?)</title>");
    r.captures(html)
        .map(|c| crate::util::clean_text(&html_unescape(&c[1])))
        .filter(|t| !t.is_empty())
}

/// A media element source found in the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaSource {
    /// The (possibly relative) URL.
    pub url: String,
    /// The `type` attribute, if present.
    pub mime: Option<String>,
}

/// `src` of every `<video>`, `<audio>` and `<source>` tag, in document order
/// of tag kind (video, audio, source).
pub fn media_sources(html: &str) -> Vec<MediaSource> {
    ["video", "audio", "source"]
        .iter()
        .flat_map(|kind| tags(html, kind))
        .filter_map(|tag| {
            let attrs = attributes(tag);
            let src = attrs
                .iter()
                .find(|(k, _)| k == "src")
                .map(|(_, v)| v.clone())?;
            let mime = attrs
                .iter()
                .find(|(k, _)| k == "type")
                .map(|(_, v)| v.clone());
            (!src.is_empty() && !src.starts_with("blob:") && !src.starts_with("data:"))
                .then_some(MediaSource { url: src, mime })
        })
        .collect()
}

/// Every JSON object inside `<script type="application/ld+json">`. Arrays and
/// `@graph` wrappers are flattened.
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
