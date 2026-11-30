//! HTTP access behind a trait, so extractors are tested against recorded
//! fixtures (`rs/tests/common`) and never touch the network in CI.

use crate::error::{Error, Result};
use std::collections::BTreeMap;
use std::time::Duration;

/// The User-Agent used for page and API requests.
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
     Chrome/133.0.0.0 Safari/537.36";

/// yt-dlp's `std_headers`: what it sends with every request, and puts in the
/// `http_headers` of every format. FrostWire copies the allow-listed ones
/// (`User-Agent`, `Accept`, `Accept-Language`, `Sec-Fetch-Mode`, `Referer`,
/// ...) onto its own media requests.
pub fn std_headers() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("User-Agent".to_string(), USER_AGENT.to_string()),
        (
            "Accept".to_string(),
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".to_string(),
        ),
        ("Accept-Language".to_string(), "en-us,en;q=0.5".to_string()),
        ("Sec-Fetch-Mode".to_string(), "navigate".to_string()),
    ])
}

/// HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// GET
    Get,
    /// POST
    Post,
    /// HEAD
    Head,
}

/// A request description.
#[derive(Debug, Clone)]
pub struct Request {
    /// Method.
    pub method: Method,
    /// Absolute URL.
    pub url: String,
    /// Extra headers (case-insensitive names are the caller's business).
    pub headers: BTreeMap<String, String>,
    /// Request body for POST.
    pub body: Vec<u8>,
    /// Overall time limit for this request; the fetcher's default when `None`.
    pub timeout: Option<Duration>,
}

impl Request {
    /// A plain GET.
    pub fn get(url: impl Into<String>) -> Self {
        Request {
            method: Method::Get,
            url: url.into(),
            headers: BTreeMap::new(),
            body: Vec::new(),
            timeout: None,
        }
    }

    /// A GET of a web page with yt-dlp's standard headers, as yt-dlp sends on
    /// every request. Some sites (Threads, Instagram) only put a post's data in
    /// the page for a request that carries them.
    pub fn page(url: impl Into<String>) -> Self {
        let mut r = Request::get(url);
        r.headers = std_headers();
        r
    }

    /// A POST with a JSON body.
    pub fn post_json(url: impl Into<String>, json: &str) -> Self {
        let mut r = Request::get(url);
        r.method = Method::Post;
        r.body = json.as_bytes().to_vec();
        r.headers
            .insert("Content-Type".into(), "application/json".into());
        r
    }

    /// Adds a header.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.insert(name.to_string(), value.to_string());
        self
    }

    /// Limits the whole request to `limit` (connect, send and receive).
    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }
}

/// A response, fully read into memory (pages and manifests only; media goes
/// through [`Fetcher::open`]).
#[derive(Debug, Clone)]
pub struct Response {
    /// Status code.
    pub status: u16,
    /// URL after redirects.
    pub final_url: String,
    /// Lower-cased header names.
    pub headers: BTreeMap<String, String>,
    /// Body bytes.
    pub body: Vec<u8>,
}

impl Response {
    /// The body as text (lossy UTF-8).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// A header by lower-case name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// Anything that can perform requests.
pub trait Fetcher: Sync {
    /// Performs `req` and reads the whole body.
    ///
    /// # Errors
    /// [`Error::Network`] for transport failures. Non-2xx statuses are **not**
    /// errors here; use [`Response::status`] or [`get_ok`].
    fn fetch(&self, req: &Request) -> Result<Response>;

    /// Opens `req` for streaming (media downloads).
    ///
    /// # Errors
    /// [`Error::Network`] / [`Error::Http`].
    fn open(&self, req: &Request) -> Result<Stream>;

    /// Whether answers worth keeping between runs (a site's public API key) may be stored on disk.
    /// Only the real network says yes: a test double must never write to the user's cache nor
    /// read what another test left there.
    fn persist_cache(&self) -> bool {
        false
    }
}

/// A streaming response body.
pub struct Stream {
    /// Status code.
    pub status: u16,
    /// Lower-cased header names.
    pub headers: BTreeMap<String, String>,
    /// The body.
    pub reader: Box<dyn std::io::Read + Send>,
}

/// Whether `resp` is Cloudflare's bot check ("Attention Required!", "Just a moment..."), which
/// only a real browser passes, and not the page that was asked for.
pub fn is_cloudflare_challenge(resp: &Response) -> bool {
    if !matches!(resp.status, 403 | 429 | 503) {
        return false;
    }
    if resp
        .headers
        .get("cf-mitigated")
        .is_some_and(|v| v.eq_ignore_ascii_case("challenge"))
    {
        return true;
    }
    let head = String::from_utf8_lossy(&resp.body[..resp.body.len().min(16 * 1024)]);
    head.contains("Attention Required! | Cloudflare")
        || head.contains("cdn-cgi/challenge-platform")
        || (head.contains("Just a moment...") && head.contains("cloudflare"))
}

/// GET `url` and require a 2xx answer. A Cloudflare bot check says so, in words, instead of a
/// bare "HTTP Error 403".
pub fn get_ok(fetcher: &dyn Fetcher, req: &Request) -> Result<Response> {
    let resp = fetcher.fetch(req)?;
    if (200..300).contains(&resp.status) {
        Ok(resp)
    } else if is_cloudflare_challenge(&resp) {
        let host = crate::url::Url::parse(&req.url).map_or_else(|_| "This site".into(), |u| u.host);
        Err(Error::Extractor {
            extractor: "Cloudflare",
            message: format!(
                "{host} is protected by Cloudflare's bot check, which only a browser passes: \
                 Telluride cannot open it"
            ),
        })
    } else {
        Err(Error::Http {
            status: resp.status,
            url: crate::util::truncate_for_log(&req.url, 200),
        })
    }
}

/// The real network, through one shared `ureq` agent (connection reuse).
pub struct UreqFetcher {
    agent: ureq::Agent,
}

impl UreqFetcher {
    /// Builds an agent with sane timeouts. `insecure` disables certificate
    /// verification (`--no-check-certificate`); it is off by default.
    pub fn new(insecure: bool) -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .disable_verification(insecure)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .user_agent(USER_AGENT)
            .tls_config(tls)
            .build()
            .into();
        UreqFetcher { agent }
    }

    fn send(&self, req: &Request) -> Result<ureq::http::Response<ureq::Body>> {
        let net =
            |e: ureq::Error| Error::Network(crate::util::truncate_for_log(&e.to_string(), 300));
        match req.method {
            Method::Get | Method::Head => {
                let b = if req.method == Method::Get {
                    self.agent.get(&req.url)
                } else {
                    self.agent.head(&req.url)
                };
                let mut b = match req.timeout {
                    Some(limit) => b.config().timeout_global(Some(limit)).build(),
                    None => b,
                };
                for (k, v) in &req.headers {
                    b = b.header(k, v);
                }
                b.call().map_err(net)
            }
            Method::Post => {
                let mut b = self.agent.post(&req.url);
                for (k, v) in &req.headers {
                    b = b.header(k, v);
                }
                b.send(&req.body[..]).map_err(net)
            }
        }
    }
}

/// Header names lower-cased; a header that appears several times (`Set-Cookie`
/// above all) keeps every value, joined by `\n`.
fn header_map(resp: &ureq::http::Response<ureq::Body>) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in resp.headers() {
        let Ok(v) = v.to_str() else { continue };
        map.entry(k.as_str().to_ascii_lowercase())
            .and_modify(|old| {
                old.push('\n');
                old.push_str(v);
            })
            .or_insert_with(|| v.to_string());
    }
    map
}

impl Fetcher for UreqFetcher {
    fn persist_cache(&self) -> bool {
        true
    }

    fn fetch(&self, req: &Request) -> Result<Response> {
        use ureq::ResponseExt;
        let mut resp = self.send(req)?;
        let status = resp.status().as_u16();
        let final_url = resp.get_uri().to_string();
        let headers = header_map(&resp);
        // A HEAD answer has no body, whatever `Content-Encoding` it advertises:
        // reading it would try to decompress nothing and fail.
        let body = if req.method == Method::Head {
            Vec::new()
        } else {
            resp.body_mut()
                .with_config()
                .limit(64 * 1024 * 1024)
                .read_to_vec()
                .map_err(|e| Error::Network(crate::util::truncate_for_log(&e.to_string(), 300)))?
        };
        Ok(Response {
            status,
            final_url,
            headers,
            body,
        })
    }

    fn open(&self, req: &Request) -> Result<Stream> {
        let resp = self.send(req)?;
        let status = resp.status().as_u16();
        let headers = header_map(&resp);
        let (_, body) = resp.into_parts();
        Ok(Stream {
            status,
            headers,
            reader: Box::new(body.into_reader()),
        })
    }
}
