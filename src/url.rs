//! A small, panic-free URL type.
//!
//! The `url` crate pulls in the whole IDNA/ICU stack, which would be a large
//! share of this binary. Telluride only needs to split, join and percent
//! (de)code http(s) URLs, so that is all this module does. It is a fuzz
//! target (`fuzz/fuzz_targets/url_parse.rs`).
//!
//! [`Url`] is what every [`Extractor::suitable`](crate::extractor::Extractor::suitable) receives,
//! so the matching helpers ([`Url::host_is`], [`Url::bare_host`], [`Url::query_param`],
//! [`Url::last_segment`]) are the vocabulary of URL matching. [`Url::join`] resolves the relative links
//! found in pages and manifests. A parsed URL always prints back (`Display`) to something that
//! parses to the same value, which the fuzz target asserts.
//!
//! This is **not** a WHATWG URL implementation: there is no IDNA, no userinfo (it is dropped),
//! no normalization of the path or query beyond what is documented below.
//!
//! # Examples
//!
//! ```
//! use telluride::url::Url;
//!
//! let url = Url::parse("https://WWW.Example.com:8443/watch/abc?v=1&t=90#top").unwrap();
//! assert_eq!(url.host, "www.example.com");      // lower-cased
//! assert_eq!(url.bare_host(), "example.com");   // without www.
//! assert!(url.host_is("example.com"));          // the domain or a subdomain of it
//! assert_eq!(url.port, Some(8443));
//! assert_eq!(url.query_param("t").as_deref(), Some("90"));
//! assert_eq!(url.last_segment().as_deref(), Some("abc"));
//!
//! // Resolve a link found in the page, RFC 3986 style.
//! let next = url.join("../list?page=2").unwrap();
//! assert_eq!(next.to_string(), "https://www.example.com:8443/list?page=2");
//! ```

use crate::error::{Error, Result};
use std::fmt;

/// A parsed `http`, `https` (or other `scheme://`) URL.
///
/// A plain data struct with public fields (so extractors can read `path` and `query` directly);
/// construct one with [`Url::parse`] to get the invariants documented on each field.
/// `Display` reassembles it.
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
    /// Parses an absolute URL of the form `scheme://[userinfo@]host[:port][/path][?query][#fragment]`.
    ///
    /// Surrounding whitespace is trimmed, the scheme and host are lower-cased, userinfo is
    /// dropped, a missing path becomes `/`. Never panics, on any input.
    ///
    /// # Errors
    /// [`Error::InvalidUrl`] when there is no `scheme://host`, the host is
    /// empty or contains characters that cannot be in a host, or the port is not a number.
    /// The error carries the input truncated to 200 characters.
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::{url::Url, Error};
    ///
    /// let u = Url::parse("http://[::1]:8080/x").unwrap();
    /// assert_eq!(u.host, "[::1]");
    /// assert!(matches!(Url::parse("example.com/no-scheme"), Err(Error::InvalidUrl(_))));
    /// assert!(Url::parse("https://host:notaport/").is_err());
    /// ```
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
        // `at://` URIs (AT Protocol) carry a handle or a DID such as `did:plc:abc` as their
        // authority: the colons are part of the identifier, not a port.
        let at_identifier = scheme.eq_ignore_ascii_case("at")
            && !authority.is_empty()
            && authority
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '%' | '_' | '-'));
        let (host, port) = if at_identifier {
            (authority, None)
        } else {
            let (host, port) = split_host_port(authority).ok_or_else(bad)?;
            if !valid_host(host) {
                return Err(bad());
            }
            (host, port)
        };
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
    ///
    /// # Examples
    ///
    /// ```
    /// let u = telluride::url::Url::parse("https://www.example.com/1").unwrap();
    /// assert_eq!(u.bare_host(), "example.com");
    /// ```
    pub fn bare_host(&self) -> &str {
        self.host.strip_prefix("www.").unwrap_or(&self.host)
    }

    /// True when the host is `domain` or a subdomain of it, on a label boundary: `host_is("x.com")`
    /// is true for `x.com` and `m.x.com`, false for `notx.com`. `domain` must be lower-case.
    ///
    /// The right tool for [`Extractor::suitable`](crate::extractor::Extractor::suitable).
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::url::Url;
    ///
    /// let m = Url::parse("https://m.example.com/watch?v=1").unwrap();
    /// assert!(m.host_is("example.com"));
    /// assert!(!Url::parse("https://notexample.com/").unwrap().host_is("example.com"));
    /// ```
    pub fn host_is(&self, domain: &str) -> bool {
        self.host == domain
            || self
                .host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    }

    /// The decoded value of the first query parameter called `key` (`None` when absent; a
    /// parameter without `=` has the value `""`).
    ///
    /// # Examples
    ///
    /// ```
    /// let u = telluride::url::Url::parse("https://y.com/watch?v=abc&t=1%2C5").unwrap();
    /// assert_eq!(u.query_param("v").as_deref(), Some("abc"));
    /// assert_eq!(u.query_param("t").as_deref(), Some("1,5"));
    /// assert_eq!(u.query_param("x"), None);
    /// ```
    pub fn query_param(&self, key: &str) -> Option<String> {
        self.query_pairs()
            .into_iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// All query parameters, percent-decoded, in order; empty segments are skipped. `+` is **not**
    /// turned into a space (use [`form_decode`] on a value if the site means it).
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

    /// The last non-empty path segment, percent-decoded: usually the video id.
    ///
    /// # Examples
    ///
    /// ```
    /// let u = telluride::url::Url::parse("https://site.com/v/my%20clip/").unwrap();
    /// assert_eq!(u.last_segment().as_deref(), Some("my clip"));
    /// ```
    pub fn last_segment(&self) -> Option<String> {
        self.path
            .split('/')
            .rfind(|s| !s.is_empty())
            .map(percent_decode)
    }

    /// Resolves `reference` (absolute, scheme-relative, absolute-path,
    /// query-only or relative) against this URL, RFC 3986 style, removing `.` and `..`
    /// segments. Used for every relative link in a page or manifest.
    ///
    /// # Errors
    /// [`Error::InvalidUrl`] when the result is not a valid URL (for instance a scheme-relative
    /// reference with an empty host).
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::url::Url;
    ///
    /// let base = Url::parse("https://cdn.example.com/a/b/index.html?x=1").unwrap();
    /// assert_eq!(base.join("c.mp4").unwrap().to_string(), "https://cdn.example.com/a/b/c.mp4");
    /// assert_eq!(base.join("/root.mp4").unwrap().to_string(), "https://cdn.example.com/root.mp4");
    /// assert_eq!(base.join("//other.org/z").unwrap().to_string(), "https://other.org/z");
    /// assert_eq!(base.join("?y=2").unwrap().to_string(), "https://cdn.example.com/a/b/index.html?y=2");
    /// ```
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

/// Whether `host` is acceptable: a bracketed IPv6 literal or a non-empty run of characters that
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

/// Splits `host[:port]` (a bracketed IPv6 host keeps its brackets); `None` for a port that is not
/// a `u16` or text after the closing bracket.
fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if authority.starts_with('[') {
        let end = authority.find(']')?;
        let host = &authority[..=end];
        let tail = &authority[end + 1..];
        return match tail.strip_prefix(':') {
            Some(p) => Some((host, Some(parse_port(p)?))),
            None if tail.is_empty() => Some((host, None)),
            None => None,
        };
    }
    match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() => Some((h, Some(parse_port(p)?))),
        Some((h, _)) => Some((h, None)),
        None => Some((authority, None)),
    }
}

/// A port of digits only: `u16::from_str` alone also takes a leading `+`.
fn parse_port(port: &str) -> Option<u16> {
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    port.parse().ok()
}

/// RFC 3986 section 5.2.4, simplified: collapses `.`, `..` and empty segments and keeps a
/// trailing slash. `..` above the root is ignored instead of an error.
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

/// Decodes `%XX` escapes (`+` is **not** turned into a space; use [`form_decode`] for
/// query values). Invalid escapes are kept as-is, and invalid UTF-8 is replaced by U+FFFD, so it
/// cannot fail.
///
/// # Examples
///
/// ```
/// use telluride::url::percent_decode;
///
/// assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
/// assert_eq!(percent_decode("100%"), "100%");        // lone percent kept
/// assert_eq!(percent_decode("%zz"), "%zz");          // not hex: kept
/// assert_eq!(percent_decode("a+b"), "a+b");
/// ```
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
///
/// # Examples
///
/// ```
/// assert_eq!(telluride::url::form_decode("hello+world%21"), "hello world!");
/// ```
pub fn form_decode(s: &str) -> String {
    percent_decode(&s.replace('+', " "))
}

/// Percent-encodes everything except RFC 3986 unreserved characters (`A-Z a-z 0-9 - . _ ~`),
/// one `%XX` (uppercase hex) per UTF-8 byte: safe to use for a query value or a path segment.
///
/// # Examples
///
/// ```
/// use telluride::url::{percent_decode, percent_encode};
///
/// assert_eq!(percent_encode("a b&c/ü"), "a%20b%26c%2F%C3%BC");
/// assert_eq!(percent_decode(&percent_encode("a b&c/ü")), "a b&c/ü");
/// ```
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

/// The value of one hex digit.
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
