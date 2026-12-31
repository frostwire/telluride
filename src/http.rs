//! HTTP access behind a trait, so extractors are tested against recorded
//! fixtures (`tests/common`) and never touch the network in CI.
//!
//! **Every byte of network traffic in Telluride goes through [`Fetcher`].** Extractors,
//! the probe, the HLS/DASH expanders and the downloader receive a `&dyn Fetcher` and never
//! build an HTTP client themselves. That one rule gives the project its testing story (a test
//! passes a map of canned responses), its portability (the Android library and the CLI share
//! the code and differ only in the fetcher they construct) and its safety (timeouts, size
//! limits and TLS settings live in one place).
//!
//! The module offers:
//!
//! - [`Fetcher::fetch`] for buffered responses, [`Fetcher::fetch_page`] for pages that might
//!   be direct media links, and [`Fetcher::open`] for streaming downloads;
//! - plain data types describing a call: [`Request`], [`Method`], and its answers
//!   [`Response`] and [`Stream`];
//! - [`UreqFetcher`], the real implementation over one shared `ureq` agent;
//! - helpers every extractor uses: [`get_ok`] (require 2xx, with a readable message for a
//!   Cloudflare bot check) and [`std_headers`] (what yt-dlp sends with every request).
//!
//! # Examples
//!
//! A fetcher over an in-memory map: the whole technique behind Telluride's offline tests. See
//! `examples/custom_fetcher.rs` for the full tutorial.
//!
//! ```
//! use std::collections::BTreeMap;
//! use telluride::error::{Error, Result};
//! use telluride::http::{get_ok, Fetcher, Request, Response, Stream};
//!
//! struct Canned(BTreeMap<String, String>);
//!
//! impl Fetcher for Canned {
//!     fn fetch(&self, req: &Request) -> Result<Response> {
//!         let (status, body) = match self.0.get(&req.url) {
//!             Some(text) => (200, text.clone().into_bytes()),
//!             None => (404, Vec::new()),
//!         };
//!         Ok(Response { status, final_url: req.url.clone(), headers: BTreeMap::new(), body })
//!     }
//!     fn open(&self, req: &Request) -> Result<Stream> {
//!         Err(Error::Network(format!("no media in this fake: {}", req.url)))
//!     }
//! }
//!
//! let fetcher = Canned(BTreeMap::from([("https://a.example/".to_string(), "hi".to_string())]));
//! assert_eq!(get_ok(&fetcher, &Request::get("https://a.example/")).unwrap().text(), "hi");
//! assert!(matches!(
//!     get_ok(&fetcher, &Request::get("https://a.example/missing")),
//!     Err(Error::Http { status: 404, .. })
//! ));
//! ```

use crate::error::{Error, Result};
use std::collections::BTreeMap;
use std::time::Duration;

/// The User-Agent used for page and API requests: a current desktop Chrome, because many sites
/// refuse or degrade unfamiliar clients. It is also what [`std_headers`] advertises, and so what
/// FrostWire sends on its own media requests.
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
     Chrome/153.0.0.0 Safari/537.36";

/// yt-dlp's `std_headers`: what it sends with every request, and puts in the
/// `http_headers` of every format. FrostWire copies the allow-listed ones
/// (`User-Agent`, `Accept`, `Accept-Language`, `Sec-Fetch-Mode`, `Referer`,
/// ...) onto its own media requests.
///
/// # Examples
///
/// ```
/// let h = telluride::http::std_headers();
/// assert_eq!(h["User-Agent"], telluride::http::USER_AGENT);
/// assert!(h.contains_key("Accept-Language"));
/// ```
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

/// HTTP method: the three Telluride uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// `GET`
    Get,
    /// `POST` (a JSON API call; see [`Request::post_json`]).
    Post,
    /// `HEAD`: headers only, the answer's body is empty.
    Head,
}

/// A request description: plain data, so a [`Fetcher`] (real or fake) can be a few lines.
///
/// Build one with [`Request::get`], [`Request::page`] or [`Request::post_json`] and add
/// headers or a timeout with the chainable [`header`](Request::header) and
/// [`timeout`](Request::timeout).
///
/// # Examples
///
/// ```
/// use std::time::Duration;
/// use telluride::http::{Method, Request};
///
/// let req = Request::get("https://api.example.com/v1/video/1")
///     .header("Authorization", "Bearer t")
///     .timeout(Duration::from_secs(5));
/// assert_eq!(req.method, Method::Get);
/// assert_eq!(req.headers["Authorization"], "Bearer t");
/// assert_eq!(req.timeout, Some(Duration::from_secs(5)));
/// ```
#[derive(Debug, Clone)]
pub struct Request {
    /// Method.
    pub method: Method,
    /// Absolute URL.
    pub url: String,
    /// Extra headers (case-insensitive names are the caller's business). Ordered by name.
    pub headers: BTreeMap<String, String>,
    /// Request body for POST; empty otherwise.
    pub body: Vec<u8>,
    /// Total deadline through the last body read. `None` uses the operation's defaults.
    pub timeout: Option<Duration>,
}

impl Request {
    /// A plain `GET` with no headers (the fetcher's own User-Agent applies).
    ///
    /// # Examples
    ///
    /// ```
    /// let r = telluride::http::Request::get("https://example.com/");
    /// assert!(r.headers.is_empty() && r.body.is_empty());
    /// ```
    pub fn get(url: impl Into<String>) -> Self {
        Request {
            method: Method::Get,
            url: url.into(),
            headers: BTreeMap::new(),
            body: Vec::new(),
            timeout: None,
        }
    }

    /// A `GET` of a web page with yt-dlp's standard headers ([`std_headers`]), as yt-dlp sends on
    /// every request. Some social media websites only put a post's data in
    /// the page for a request that carries them.
    ///
    /// # Examples
    ///
    /// ```
    /// let r = telluride::http::Request::page("https://example.com/");
    /// assert!(r.headers.contains_key("Accept"));
    /// ```
    pub fn page(url: impl Into<String>) -> Self {
        let mut r = Request::get(url);
        r.headers = std_headers();
        r
    }

    /// A `POST` with `json` as the body and `Content-Type: application/json`.
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::http::{Method, Request};
    ///
    /// let r = Request::post_json("https://api.example.com/q", r#"{"id":1}"#);
    /// assert_eq!(r.method, Method::Post);
    /// assert_eq!(r.body, br#"{"id":1}"#);
    /// ```
    pub fn post_json(url: impl Into<String>, json: &str) -> Self {
        let mut r = Request::get(url);
        r.method = Method::Post;
        r.body = json.as_bytes().to_vec();
        r.headers
            .insert("Content-Type".into(), "application/json".into());
        r
    }

    /// Adds (or replaces, by exact name) a header and returns the request.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.insert(name.to_string(), value.to_string());
        self
    }

    /// Limits both fetch and open from DNS lookup through body reads. The [`probe`](crate::probe)
    /// uses 3 s so a slow CDN cannot stall extraction.
    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }
}

/// A buffered response. [`Fetcher::fetch_page`] may omit the media body.
/// A non-2xx status is **not** an error at this level.
#[derive(Debug, Clone)]
pub struct Response {
    /// HTTP status code.
    pub status: u16,
    /// URL after redirects: relative links in the body resolve against it, not against the
    /// requested URL.
    ///
    /// (For a fake, repeat the request's URL.)
    pub final_url: String,
    /// Lower-cased header names; a header sent several times (`set-cookie`) has its values
    /// joined by `\n`.
    pub headers: BTreeMap<String, String>,
    /// Body bytes (at most 64 MiB with the real fetcher).
    pub body: Vec<u8>,
}

impl Response {
    /// The body as text; invalid UTF-8 is replaced by U+FFFD, never an error.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeMap;
    /// use telluride::http::Response;
    ///
    /// let r = Response { status: 200, final_url: String::new(), headers: BTreeMap::new(), body: b"ok".to_vec() };
    /// assert_eq!(r.text(), "ok");
    /// ```
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// A header by **lower-case** name (`"content-type"`), `None` when absent.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// Anything that can perform requests: the single door to the network.
///
/// Implement it to run Telluride over another HTTP stack, to add caching or logging, or to
/// replay recorded pages in tests (`tests/common::MockFetcher` does). The trait is `Sync`
/// because the probe and [`util::par_map`](crate::util::par_map) call one fetcher from several
/// threads at once; implementors must therefore be safe to share (interior mutability behind
/// a `Mutex`, as the test mock does).
///
/// Implementations should follow redirects, decompress `gzip`, apply
/// [`Request::timeout`] when set, and report **transport** failures as [`Error::Network`] while
/// returning every HTTP status as a normal [`Response`].
pub trait Fetcher: Sync {
    /// Performs `req` and reads the whole body into memory: for pages, API answers and manifests.
    ///
    /// # Errors
    /// [`Error::Network`] for transport failures. Non-2xx statuses are **not**
    /// errors here; use [`Response::status`] or [`get_ok`].
    fn fetch(&self, req: &Request) -> Result<Response>;

    /// Fetches a possible web page. For a 2xx audio or video response the headers
    /// and final URL suffice, so implementations may return an empty body.
    /// A successful binary body may be cut to the first 1 KiB unless it looks like HTML.
    /// Defaults to [`Self::fetch`]. Use that directly when a manifest body is required.
    ///
    /// # Errors
    /// Transport failures return [`Error::Network`], as for [`Self::fetch`].
    fn fetch_page(&self, req: &Request) -> Result<Response> {
        self.fetch(req)
    }

    /// Opens `req` for streaming (media downloads and the probe's first-bytes check): the
    /// caller reads the body and may stop early. Without an explicit timeout, limit
    /// individual waits for data so a progressing download can run indefinitely.
    ///
    /// # Errors
    /// [`Error::Network`] / [`Error::Http`].
    fn open(&self, req: &Request) -> Result<Stream>;

    /// Whether answers worth keeping between runs (a site's public API key) may be stored on disk.
    /// Only the real network says yes: a test double must never write to the user's cache nor
    /// read what another test left there. Defaults to `false`.
    fn persist_cache(&self) -> bool {
        false
    }
}

/// A streaming response body, returned by [`Fetcher::open`]. Unlike [`Response`] nothing has
/// been read yet: dropping the reader abandons the rest of the body.
pub struct Stream {
    /// Status code.
    pub status: u16,
    /// Lower-cased header names.
    pub headers: BTreeMap<String, String>,
    /// The body, to read incrementally. `Send` so the downloader can hand it to a worker thread.
    pub reader: Box<dyn std::io::Read + Send>,
}

/// Whether `resp` is Cloudflare's bot check ("Attention Required!", "Just a moment..."), which
/// only a real browser passes, and not the page that was asked for.
///
/// Recognized by status (403, 429 or 503) *and* either the `cf-mitigated: challenge` header or
/// a telltale string in the first 16 KiB of the body, so an ordinary 403 is not mistaken for it.
///
/// # Examples
///
/// ```
/// use std::collections::BTreeMap;
/// use telluride::http::{is_cloudflare_challenge, Response};
///
/// let challenge = Response {
///     status: 403,
///     final_url: String::new(),
///     headers: BTreeMap::from([("cf-mitigated".to_string(), "challenge".to_string())]),
///     body: Vec::new(),
/// };
/// assert!(is_cloudflare_challenge(&challenge));
/// assert!(!is_cloudflare_challenge(&Response { headers: BTreeMap::new(), ..challenge }));
/// ```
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

/// Performs `req` and requires a 2xx answer: the `fetch` extractors almost always want.
///
/// A Cloudflare bot check says so, in words ([`Error::Extractor`] with key `Cloudflare`),
/// instead of a bare "HTTP Error 403".
///
/// # Errors
/// [`Error::Network`] from the fetcher, [`Error::Extractor`] for a bot check, otherwise
/// [`Error::Http`] with the status and the (truncated) URL.
pub fn get_ok(fetcher: &dyn Fetcher, req: &Request) -> Result<Response> {
    require_ok(req, fetcher.fetch(req)?)
}

pub(crate) fn get_page_ok(fetcher: &dyn Fetcher, req: &Request) -> Result<Response> {
    require_ok(req, fetcher.fetch_page(req)?)
}

fn require_ok(req: &Request, resp: Response) -> Result<Response> {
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

/// Time limits for buffered requests and streaming downloads.
#[derive(Clone, Copy, Debug)]
pub struct HttpTimeouts {
    /// Limit for each DNS lookup and connection attempt.
    pub connect: Duration,
    /// Total time to fetch a buffered response. For a stream, the time to send the request, to
    /// send its body and to receive the response headers, each.
    pub fetch: Duration,
    /// Maximum wait for a read on a streaming response.
    pub stall: Duration,
}

impl Default for HttpTimeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(15),
            fetch: Duration::from_secs(60),
            stall: Duration::from_secs(30),
        }
    }
}

/// The real network, through one shared `ureq` agent (connection reuse).
///
/// Built once and shared (it is `Sync`): the CLI creates one in `main`, the JNI library keeps
/// one for the process. DNS and connect each get 15 s. [`Fetcher::fetch`] defaults to 60 s
/// total and caps bodies at 64 MiB. [`Fetcher::open`] waits up to 60 s for the response headers,
/// then 30 s for each network read of the body, with no total deadline. [`Request::timeout`] sets a total deadline for either operation.
///
/// Redirects are followed and `gzip` is decoded; TLS is `rustls` with the webpki roots.
///
/// # Examples
///
/// ```no_run
/// use telluride::http::{get_ok, Fetcher, Request, UreqFetcher};
///
/// let fetcher = UreqFetcher::new(false);
/// let page = get_ok(&fetcher, &Request::page("https://example.com/"))?;
/// println!("{} bytes from {}", page.body.len(), page.final_url);
/// # Ok::<(), telluride::Error>(())
/// ```
pub struct UreqFetcher {
    agent: ureq::Agent,
    timeouts: HttpTimeouts,
}

impl UreqFetcher {
    /// Builds an agent with sane timeouts. `insecure` disables certificate
    /// verification (`--no-check-certificate`); it is off by default and should only be turned on
    /// behind a TLS-inspecting proxy, because it removes protection against interception.
    pub fn new(insecure: bool) -> Self {
        Self::with_timeouts(insecure, HttpTimeouts::default())
    }

    /// Like [`Self::new`] with custom time limits.
    pub fn with_timeouts(insecure: bool, timeouts: HttpTimeouts) -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .disable_verification(insecure)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_resolve(Some(timeouts.connect))
            .timeout_connect(Some(timeouts.connect))
            .user_agent(USER_AGENT)
            .tls_config(tls)
            .build()
            .into();
        UreqFetcher { agent, timeouts }
    }

    fn configure<B>(
        &self,
        builder: ureq::RequestBuilder<B>,
        req: &Request,
        default_total: Option<Duration>,
    ) -> ureq::RequestBuilder<B> {
        let total = req.timeout.or(default_total);
        let streaming = total.is_none();
        let step = streaming.then_some(self.timeouts.fetch);
        let mut builder = builder
            .config()
            .timeout_global(total)
            .timeout_send_request(step)
            .timeout_send_body(step)
            .timeout_recv_response(step)
            .timeout_per_read(streaming.then_some(self.timeouts.stall))
            .build();
        for (k, v) in &req.headers {
            builder = builder.header(k, v);
        }
        builder
    }

    fn buffered(&self, req: &Request, page: bool) -> Result<Response> {
        use ureq::ResponseExt;
        let mut resp = self.send(req, Some(self.timeouts.fetch))?;
        let status = resp.status().as_u16();
        let final_url = resp.get_uri().to_string();
        let headers = header_map(&resp);
        let page_type = headers
            .get("content-type")
            .filter(|_| page && (200..300).contains(&status))
            .map_or("", String::as_str);
        // A HEAD answer has no body, whatever `Content-Encoding` it advertises:
        // reading it would try to decompress nothing and fail.
        let body = if req.method == Method::Head || media_kind(page_type).is_some() {
            Vec::new()
        } else {
            let config = resp.body_mut().with_config().limit(64 * 1024 * 1024);
            if is_binary_type(page_type) {
                binary_page(config.reader()).map_err(ureq::Error::from)
            } else {
                config.read_to_vec()
            }
            .map_err(|e| Error::Network(crate::util::truncate_for_log(&e.to_string(), 300)))?
        };
        Ok(Response {
            status,
            final_url,
            headers,
            body,
        })
    }

    /// Sends the request and leaves the body for the caller.
    fn send(
        &self,
        req: &Request,
        default_total: Option<Duration>,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        match req.method {
            Method::Get => self
                .configure(self.agent.get(&req.url), req, default_total)
                .call(),
            Method::Head => self
                .configure(self.agent.head(&req.url), req, default_total)
                .call(),
            Method::Post => self
                .configure(self.agent.post(&req.url), req, default_total)
                .send(&req.body[..]),
        }
        .map_err(|e| Error::Network(crate::util::truncate_for_log(&e.to_string(), 300)))
    }
}

pub(crate) enum MediaKind {
    Audio,
    Video,
}

pub(crate) fn is_binary_type(content_type: &str) -> bool {
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    mime.eq_ignore_ascii_case("application/octet-stream")
        || mime.eq_ignore_ascii_case("binary/octet-stream")
}

fn binary_page(mut reader: impl std::io::Read) -> std::io::Result<Vec<u8>> {
    use std::io::{ErrorKind, Read};
    let mut body = Vec::new();
    let result = reader.by_ref().take(1024).read_to_end(&mut body);
    if crate::probe::classify(None, &body) == crate::probe::Served::Page {
        result?;
        reader.read_to_end(&mut body)?;
    } else if let Err(e) = result {
        // A short prefix is enough even if the server closed before Content-Length.
        if body.is_empty() || e.kind() != ErrorKind::UnexpectedEof {
            return Err(e);
        }
    }
    Ok(body)
}

pub(crate) fn media_kind(content_type: &str) -> Option<MediaKind> {
    let (kind, _) = content_type.trim_start().split_once('/')?;
    if kind.eq_ignore_ascii_case("audio") {
        Some(MediaKind::Audio)
    } else if kind.eq_ignore_ascii_case("video") {
        Some(MediaKind::Video)
    } else {
        None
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
        self.buffered(req, false)
    }

    fn fetch_page(&self, req: &Request) -> Result<Response> {
        self.buffered(req, true)
    }

    fn open(&self, req: &Request) -> Result<Stream> {
        let resp = self.send(req, None)?;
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
