//! A `std`-only loopback HTTP server for download tests: path-aware, honours
//! `Range`, can drop connections mid-body, and records what it was asked.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// One request as the server saw it.
#[derive(Clone, Debug)]
pub struct Req {
    /// Request path (no query).
    pub path: String,
    /// Raw `Range` header.
    pub range: Option<String>,
    /// Lower-cased header names.
    pub headers: BTreeMap<String, String>,
    /// 0-based arrival index.
    pub index: usize,
}

/// A canned answer.
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// `Content-Length` to announce (`None` omits it; larger than the body
    /// simulates a connection that dies mid-body).
    pub declared_len: Option<usize>,
    /// Pause after every 1 KiB.
    pub trickle: Option<Duration>,
}

impl Reply {
    pub fn ok(body: Vec<u8>) -> Self {
        Reply {
            status: 200,
            headers: vec![],
            declared_len: Some(body.len()),
            body,
            trickle: None,
        }
    }

    pub fn status(status: u16) -> Self {
        Reply {
            status,
            ..Reply::ok(Vec::new())
        }
    }

    pub fn not_found() -> Self {
        Reply::status(404)
    }

    /// The first `n` bytes of `body` while announcing its full length: the
    /// connection dies mid-body.
    pub fn dropped_after(body: &[u8], n: usize) -> Self {
        Reply {
            declared_len: Some(body.len()),
            body: body[..n.min(body.len())].to_vec(),
            ..Reply::ok(Vec::new())
        }
    }
}

/// Parses `bytes=a-b`, `bytes=a-`, `bytes=-n` against a resource of `len`.
pub fn parse_range(spec: &str, len: u64) -> Option<(u64, u64)> {
    let spec = spec.trim().strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        return (n > 0 && len > 0).then(|| (len.saturating_sub(n), len - 1));
    }
    let start: u64 = a.parse().ok()?;
    let end = b
        .parse::<u64>()
        .map_or(len.saturating_sub(1), |e| e.min(len.saturating_sub(1)));
    (start < len && start <= end).then_some((start, end))
}

/// Answers like a real static file server: 200 without `Range`, 206 with a
/// `Content-Range` for a satisfiable one, 416 with `bytes */len` otherwise.
pub fn serve_bytes(full: &[u8], range: Option<&str>) -> Reply {
    let len = full.len() as u64;
    let Some(spec) = range else {
        return Reply::ok(full.to_vec());
    };
    match parse_range(spec, len) {
        Some((s, e)) => {
            let mut r = Reply::ok(full[s as usize..=e as usize].to_vec());
            r.status = 206;
            r.headers
                .push(("Content-Range".into(), format!("bytes {s}-{e}/{len}")));
            r
        }
        None => {
            let mut r = Reply::status(416);
            r.headers
                .push(("Content-Range".into(), format!("bytes */{len}")));
            r
        }
    }
}

/// Deterministic pseudo-random bytes whose first byte is never 0x47 (so they
/// are not mistaken for MPEG-TS).
pub fn pattern(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut v: Vec<u8> = (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    if let Some(b) = v.first_mut() {
        if *b == 0x47 {
            *b = 0x46;
        }
    }
    v
}

pub type Handler = Box<dyn Fn(&Req) -> Reply + Send + Sync>;

pub struct Server {
    pub base: String,
    seen: Arc<Mutex<Vec<Req>>>,
}

impl Server {
    pub fn start(handler: Handler) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(stream) = conn else { return };
                let index = log.lock().expect("log").len();
                let Some(req) = read_request(&stream, index) else {
                    continue;
                };
                log.lock().expect("log").push(req.clone());
                write_reply(stream, &handler(&req));
            }
        });
        Server { base, seen }
    }

    /// `base` + `path`.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub fn requests(&self) -> Vec<Req> {
        self.seen.lock().expect("log").clone()
    }

    /// Paths requested, in arrival order.
    pub fn paths(&self) -> Vec<String> {
        self.requests().into_iter().map(|r| r.path).collect()
    }
}

fn read_request(mut stream: &TcpStream, index: usize) -> Option<Req> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 2048];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let target = text.lines().next()?.split_whitespace().nth(1)?.to_string();
    let path = target.split('?').next().unwrap_or("/").to_string();
    let headers: BTreeMap<String, String> = text
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Some(Req {
        path,
        range: headers.get("range").cloned(),
        headers,
        index,
    })
}

fn write_reply(mut stream: TcpStream, r: &Reply) {
    let mut head = format!("HTTP/1.1 {} X\r\nConnection: close\r\n", r.status);
    if let Some(n) = r.declared_len {
        head.push_str(&format!("Content-Length: {n}\r\n"));
    }
    for (k, v) in &r.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    for piece in r.body.chunks(64 * 1024) {
        if stream.write_all(piece).is_err() {
            return;
        }
        if let Some(d) = r.trickle {
            let _ = stream.flush();
            thread::sleep(d);
        }
    }
    let _ = stream.flush();
}

/// Serves the files of `dir` (no subdirectories above it), with `Range`.
pub fn serve_dir(dir: std::path::PathBuf) -> Handler {
    Box::new(move |req| {
        let rel = req.path.trim_start_matches('/');
        if rel.contains("..") {
            return Reply::status(400);
        }
        match std::fs::read(dir.join(rel)) {
            Ok(bytes) => serve_bytes(&bytes, req.range.as_deref()),
            Err(_) => Reply::not_found(),
        }
    })
}
