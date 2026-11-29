//! A small, panic-free URL type.
//!
//! The `url` crate pulls in the whole IDNA/ICU stack, which would be a large
//! share of this binary. Telluride only needs to split, join and percent
//! (de)code http(s) URLs, so that is all this module does. It is a fuzz
//! target (`fuzz/fuzz_targets/url_parse.rs`).

use crate::error::{Error, Result};
use std::fmt;

/// A parsed `http`, `https` (or other `scheme://`) URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    /// Lower-cased scheme, without `://`.
    pub scheme: String,
    /// Lower-cased host (IPv6 literals keep their brackets).
    pub host: String,
    /// Explicit port, if any.
    pub port: Option<u16>,
    /// Path, always starting with `/` (may be just `/`).
    pub path: String,
    /// Query without the leading `?`.
    pub query: Option<String>,
    /// Fragment without the leading `#`.
    pub fragment: Option<String>,
}

impl Url {
    /// Parses an absolute URL.
    ///
    /// # Errors
    /// [`Error::InvalidUrl`] when there is no `scheme://host`, the host is
    /// empty, or the port is not a number.
    pub fn parse(input: &str) -> Result<Url> {
        let bad = || Error::InvalidUrl(crate::util::truncate_for_log(input, 200));
        let s = input.trim();
        let (scheme, rest) = s.split_once("://").ok_or_else(bad)?;
        if scheme.is_empty()
            || !scheme
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
            || !scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return Err(bad());
        }
        let (rest, fragment) = match rest.split_once('#') {
            Some((r, f)) => (r, Some(f.to_string())),
            None => (rest, None),
        };
        let (rest, query) = match rest.split_once('?') {
            Some((r, q)) => (r, Some(q.to_string())),
            None => (rest, None),
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], rest[i..].to_string()),
            None => (rest, "/".to_string()),
        };
        // Drop userinfo.
        let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let (host, port) = split_host_port(authority).ok_or_else(bad)?;
        if !valid_host(host) {
            return Err(bad());
        }
        Ok(Url {
            scheme: scheme.to_ascii_lowercase(),
            host: host.to_ascii_lowercase(),
            port,
            path,
            query,
            fragment,
        })
    }

    /// The host without a leading `www.`.
    pub fn bare_host(&self) -> &str {
        self.host.strip_prefix("www.").unwrap_or(&self.host)
    }

    /// True when the host is `domain` or a subdomain of it.
    pub fn host_is(&self, domain: &str) -> bool {
        self.host == domain
            || self
                .host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    }

    /// The decoded value of the first query parameter called `key`.
    pub fn query_param(&self, key: &str) -> Option<String> {
        self.query_pairs()
            .into_iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// All query parameters, percent-decoded, in order.
    pub fn query_pairs(&self) -> Vec<(String, String)> {
        let Some(q) = &self.query else {
            return Vec::new();
        };
        q.split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (percent_decode(k), percent_decode(v))
            })
            .collect()
    }

    /// The last non-empty path segment, decoded.
    pub fn last_segment(&self) -> Option<String> {
        self.path
            .split('/')
            .rfind(|s| !s.is_empty())
            .map(percent_decode)
    }

    /// Resolves `reference` (absolute, scheme-relative, absolute-path,
    /// query-only or relative) against this URL, RFC 3986 style.
    pub fn join(&self, reference: &str) -> Result<Url> {
        let r = reference.trim();
        if r.contains("://") && Url::parse(r).is_ok() {
            return Url::parse(r);
        }
        if let Some(rest) = r.strip_prefix("//") {
            return Url::parse(&format!("{}://{rest}", self.scheme));
        }
        let (r_no_frag, fragment) = match r.split_once('#') {
            Some((a, b)) => (a, Some(b.to_string())),
            None => (r, None),
        };
        let (r_path, query) = match r_no_frag.split_once('?') {
            Some((a, b)) => (a, Some(b.to_string())),
            None => (r_no_frag, None),
        };
        let mut out = self.clone();
        out.fragment = fragment;
        if r_path.is_empty() {
            if query.is_some() {
                out.query = query;
            }
            return Ok(out);
        }
        out.query = query;
        out.path = if r_path.starts_with('/') {
            remove_dot_segments(r_path)
        } else {
            let base_dir = match self.path.rfind('/') {
                Some(i) => &self.path[..=i],
                None => "/",
            };
            remove_dot_segments(&format!("{base_dir}{r_path}"))
        };
        Ok(out)
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.scheme, self.host)?;
        if let Some(p) = self.port {
            write!(f, ":{p}")?;
        }
        write!(f, "{}", self.path)?;
        if let Some(q) = &self.query {
            write!(f, "?{q}")?;
        }
        if let Some(fr) = &self.fragment {
            write!(f, "#{fr}")?;
        }
        Ok(())
    }
}

/// A host is a bracketed IPv6 literal or a non-empty run of characters that
/// cannot be confused with URL delimiters. Control characters and whitespace
/// are rejected so a parsed URL always prints back to something that parses.
fn valid_host(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[') {
        return inner.strip_suffix(']').is_some_and(|i| {
            !i.is_empty()
                && i.chars()
                    .all(|c| c.is_ascii_hexdigit() || matches!(c, ':' | '.'))
        });
    }
    !host.is_empty()
        && !host.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '/' | '\\'
                        | '?'
                        | '#'
                        | '@'
                        | '['
                        | ']'
                        | ':'
                        | '<'
                        | '>'
                        | '"'
                        | '{'
                        | '}'
                        | '|'
                        | '^'
                        | '`'
                )
        })
}

fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if authority.starts_with('[') {
        let end = authority.find(']')?;
        let host = &authority[..=end];
        let tail = &authority[end + 1..];
        return match tail.strip_prefix(':') {
            Some(p) => Some((host, Some(p.parse().ok()?))),
            None if tail.is_empty() => Some((host, None)),
            None => None,
        };
    }
    match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() => Some((h, Some(p.parse().ok()?))),
        Some((h, _)) => Some((h, None)),
        None => Some((authority, None)),
    }
}

fn remove_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let trailing_slash = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    let mut joined = format!("/{}", out.join("/"));
    if trailing_slash && !joined.ends_with('/') {
        joined.push('/');
    }
    joined
}

/// Decodes `%XX` escapes (and `+` as space is **not** applied; use
/// [`form_decode`] for query values). Invalid escapes are kept as-is, and
/// invalid UTF-8 is replaced.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Like [`percent_decode`] but also turns `+` into a space
/// (`application/x-www-form-urlencoded`).
pub fn form_decode(s: &str) -> String {
    percent_decode(&s.replace('+', " "))
}

/// Percent-encodes everything except RFC 3986 unreserved characters.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
