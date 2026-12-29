//! The HTTP downloader against loopback servers built on `std` only: resume,
//! retries, refusals, unknown sizes, slow bodies, ranged chunks.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use telluride::download::progress::Reporter;
use telluride::download::transfer::{
    download_file, merge_headers, parse_content_range, part_path, reason, Job, TransferConfig,
};
use telluride::error::Error;
use telluride::http::{HttpTimeouts, UreqFetcher};

/// What the server saw of one request.
#[derive(Clone, Debug)]
struct Seen {
    range: Option<String>,
    headers: BTreeMap<String, String>,
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// Content-Length to announce; `None` omits it, bigger than the body
    /// simulates a connection that dies mid-body.
    declared_len: Option<usize>,
    /// Pause between 1 KiB writes.
    trickle: Option<Duration>,
}

impl Reply {
    fn ok(body: &[u8]) -> Self {
        Reply {
            status: 200,
            headers: vec![],
            body: body.to_vec(),
            declared_len: Some(body.len()),
            trickle: None,
        }
    }
    fn status(status: u16) -> Self {
        Reply {
            status,
            ..Reply::ok(b"")
        }
    }
    /// A 206 for `bytes=start-` (or `start-end`) of `full`.
    fn partial(full: &[u8], range: &str) -> Self {
        let spec = range.trim_start_matches("bytes=");
        let (a, b) = spec.split_once('-').unwrap_or((spec, ""));
        let start: usize = a.parse().unwrap_or(0);
        let end: usize = b
            .parse::<usize>()
            .map_or(full.len() - 1, |e| e.min(full.len() - 1));
        let mut r = Reply::ok(&full[start..=end]);
        r.status = 206;
        r.headers.push((
            "Content-Range".into(),
            format!("bytes {start}-{end}/{}", full.len()),
        ));
        r
    }
}

type Handler = Box<dyn Fn(usize, &Seen) -> Reply + Send + Sync>;

struct Server {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    fn start(handler: Handler) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        thread::spawn(move || {
            for (i, conn) in listener.incoming().enumerate() {
                let Ok(stream) = conn else { return };
                let Some(req) = read_request(&stream) else {
                    continue;
                };
                log.lock().unwrap().push(req.clone());
                let reply = handler(i, &req);
                write_reply(stream, &reply);
            }
        });
        Server { base, seen }
    }

    fn url(&self) -> String {
        format!("{}/media.bin", self.base)
    }

    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn read_request(mut stream: &TcpStream) -> Option<Seen> {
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
    let headers: BTreeMap<String, String> = text
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Some(Seen {
        range: headers.get("range").cloned(),
        headers,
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
    let _ = stream.write_all(head.as_bytes());
    for piece in r.body.chunks(1024) {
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

fn body(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 % 251) as u8).collect()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("telluride-dl-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fast() -> TransferConfig {
    TransferConfig {
        retries: 3,
        backoff: Duration::ZERO,
        progress_interval: Duration::ZERO,
    }
}

struct Outcome {
    result: Result<u64, Error>,
    log: String,
}

fn run_job(url: &str, dest: &Path, chunk: Option<u64>, cfg: &TransferConfig) -> Outcome {
    run_job_with(
        &UreqFetcher::new(false),
        url,
        dest,
        chunk,
        cfg,
        &BTreeMap::new(),
    )
}

fn run_job_with(
    fetcher: &UreqFetcher,
    url: &str,
    dest: &Path,
    chunk: Option<u64>,
    cfg: &TransferConfig,
    headers: &BTreeMap<String, String>,
) -> Outcome {
    let mut out = Vec::new();
    let result = {
        let mut rep = Reporter::new(&mut out, cfg.progress_interval);
        let job = Job {
            url,
            headers,
            chunk_size: chunk,
            dest,
        };
        download_file(fetcher, &job, cfg, &mut rep)
    };
    Outcome {
        result,
        log: String::from_utf8(out).unwrap(),
    }
}

fn err_text(o: &Outcome) -> String {
    o.result.as_ref().unwrap_err().to_string()
}

#[test]
fn test_full_download_prints_destination_progress_and_renames() {
    let data = body(300_000);
    let d = data.clone();
    let srv = Server::start(Box::new(move |_, _| Reply::ok(&d)));
    let dir = scratch("full");
    let dest = dir.join("a.mp4");
    let o = run_job(&srv.url(), &dest, None, &fast());
    assert_eq!(o.result.clone().unwrap(), 300_000);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert!(!part_path(&dest).exists());
    let lines: Vec<&str> = o.log.lines().collect();
    assert_eq!(
        lines[0],
        format!("[download] Destination: {}", dest.display())
    );
    assert!(lines
        .iter()
        .any(|l| l.contains("% of ") && l.contains(" ETA ")));
    assert!(lines.last().unwrap().starts_with("[download] 100% of"));
    assert!(!o.log.contains("ERROR:"));
}

#[test]
fn test_request_asks_for_identity_encoding_and_forwards_headers() {
    let srv = Server::start(Box::new(|_, _| Reply::ok(b"hello")));
    let dir = scratch("hdr");
    let base = BTreeMap::from([("referer".to_string(), "https://old/".to_string())]);
    let over = BTreeMap::from([("Referer".to_string(), "https://site/".to_string())]);
    let headers = merge_headers(&base, &over);
    assert_eq!(headers.len(), 1);
    let o = run_job_with(
        &UreqFetcher::new(false),
        &srv.url(),
        &dir.join("h.bin"),
        None,
        &fast(),
        &headers,
    );
    o.result.clone().unwrap();
    let seen = &srv.requests()[0];
    assert_eq!(seen.headers["accept-encoding"], "identity");
    assert_eq!(seen.headers["referer"], "https://site/");
}

#[test]
fn test_resume_continues_from_the_part_file_with_a_range_request() {
    let data = body(50_000);
    let d = data.clone();
    let srv = Server::start(Box::new(move |_, s| match &s.range {
        Some(r) => Reply::partial(&d, r),
        None => Reply::ok(&d),
    }));
    let dir = scratch("resume");
    let dest = dir.join("r.mp4");
    std::fs::write(part_path(&dest), &data[..1000]).unwrap();
    let o = run_job(&srv.url(), &dest, None, &fast());
    assert_eq!(o.result.clone().unwrap(), 50_000);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert_eq!(srv.requests()[0].range.as_deref(), Some("bytes=1000-"));
}

#[test]
fn test_server_ignoring_range_restarts_the_download() {
    let data = body(20_000);
    let d = data.clone();
    let srv = Server::start(Box::new(move |_, _| Reply::ok(&d)));
    let dir = scratch("norange");
    let dest = dir.join("n.mp4");
    std::fs::write(part_path(&dest), b"stale bytes that must go").unwrap();
    let o = run_job(&srv.url(), &dest, None, &fast());
    o.result.clone().unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), data);
}

#[test]
fn test_206_at_the_wrong_offset_restarts_cleanly() {
    let data = body(8_000);
    let d = data.clone();
    let srv = Server::start(Box::new(move |i, s| match (i, &s.range) {
        (0, Some(_)) => {
            let mut r = Reply::partial(&d, "bytes=10-");
            r.headers = vec![("Content-Range".into(), "bytes 10-7999/8000".into())];
            r
        }
        _ => Reply::ok(&d),
    }));
    let dir = scratch("wrongoff");
    let dest = dir.join("w.mp4");
    std::fs::write(part_path(&dest), &data[..500]).unwrap();
    let o = run_job(&srv.url(), &dest, None, &fast());
    o.result.clone().unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert!(o.log.contains("Got error"));
}

#[test]
fn test_refusals_are_meaningful_and_not_retried() {
    for (status, text) in [
        (403u16, "HTTP Error 403: Forbidden"),
        (404, "HTTP Error 404: Not Found"),
        (
            429,
            "HTTP Error 429: Too Many Requests (rate limited, try again later)",
        ),
        (416, "HTTP Error 416: Requested Range Not Satisfiable"),
    ] {
        let srv = Server::start(Box::new(move |_, _| Reply::status(status)));
        let dir = scratch(&format!("s{status}"));
        let o = run_job(&srv.url(), &dir.join("x.mp4"), None, &fast());
        assert_eq!(
            err_text(&o),
            format!("unable to download video data: {text}")
        );
        assert_eq!(srv.requests().len(), 1, "{status} must not be retried");
        assert!(!dir.join("x.mp4").exists());
    }
}

#[test]
fn test_416_when_the_part_is_already_complete_finishes_the_file() {
    let data = body(4_000);
    let srv = Server::start(Box::new(|_, _| {
        let mut r = Reply::status(416);
        r.headers = vec![("Content-Range".into(), "bytes */4000".into())];
        r
    }));
    let dir = scratch("done416");
    let dest = dir.join("d.mp4");
    std::fs::write(part_path(&dest), &data).unwrap();
    let o = run_job(&srv.url(), &dest, None, &fast());
    assert_eq!(o.result.clone().unwrap(), 4_000);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
}

#[test]
fn test_416_on_a_stale_part_discards_it_and_starts_over() {
    let data = body(3_000);
    let d = data.clone();
    let srv = Server::start(Box::new(move |i, _| {
        if i == 0 {
            let mut r = Reply::status(416);
            r.headers = vec![("Content-Range".into(), "bytes */3000".into())];
            r
        } else {
            Reply::ok(&d)
        }
    }));
    let dir = scratch("stale416");
    let dest = dir.join("s.mp4");
    std::fs::write(part_path(&dest), body(9_999)).unwrap();
    let o = run_job(&srv.url(), &dest, None, &fast());
    o.result.clone().unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), data);
}

#[test]
fn test_truncated_body_is_retried_with_a_resume() {
    let data = body(10_000);
    let d = data.clone();
    let srv = Server::start(Box::new(move |i, s| {
        if i == 0 {
            let mut r = Reply::ok(&d[..4_000]);
            r.declared_len = Some(10_000);
            r
        } else {
            Reply::partial(&d, s.range.as_deref().unwrap())
        }
    }));
    let dir = scratch("trunc");
    let dest = dir.join("t.mp4");
    let o = run_job(&srv.url(), &dest, None, &fast());
    assert_eq!(o.result.clone().unwrap(), 10_000);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert_eq!(srv.requests()[1].range.as_deref(), Some("bytes=4000-"));
    assert!(o.log.contains("Got error"));
    assert!(o.log.contains("Retrying (1/3)"));
    assert!(
        !o.log.contains("ERROR:"),
        "retry notices must not look like errors"
    );
}

#[test]
fn test_server_errors_are_retried_then_succeed() {
    let d = body(2_000);
    let dd = d.clone();
    let srv = Server::start(Box::new(move |i, _| {
        if i < 2 {
            Reply::status(503)
        } else {
            Reply::ok(&dd)
        }
    }));
    let dir = scratch("5xx");
    let o = run_job(&srv.url(), &dir.join("e.mp4"), None, &fast());
    assert_eq!(o.result.clone().unwrap(), 2_000);
    assert_eq!(srv.requests().len(), 3);
}

#[test]
fn test_retry_budget_is_finite() {
    let srv = Server::start(Box::new(|_, _| Reply::status(500)));
    let dir = scratch("budget");
    let o = run_job(&srv.url(), &dir.join("b.mp4"), None, &fast());
    assert!(err_text(&o).contains("HTTP Error 500: Internal Server Error"));
    assert_eq!(srv.requests().len(), 4, "1 try + 3 retries");
}

#[test]
fn test_connection_refused_is_a_download_error_after_retries() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = scratch("refused");
    let cfg = TransferConfig {
        retries: 1,
        ..fast()
    };
    let o = run_job(
        &format!("http://127.0.0.1:{port}/m"),
        &dir.join("c.mp4"),
        None,
        &cfg,
    );
    assert!(matches!(o.result, Err(Error::Download(_))));
    assert!(o.log.contains("Retrying (1/1)"));
}

#[test]
fn test_body_without_content_length_prints_the_unknown_variant() {
    let data = body(30_000);
    let mut reply = Reply::ok(&data);
    reply.declared_len = None;
    reply.trickle = Some(Duration::from_millis(2));
    let srv = Server::start(Box::new(move |_, _| Reply {
        body: reply.body.clone(),
        headers: vec![],
        ..reply
    }));
    let dir = scratch("nocl");
    let dest = dir.join("u.mp4");
    let o = run_job(&srv.url(), &dest, None, &fast());
    assert_eq!(o.result.clone().unwrap(), 30_000);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    let progress: Vec<&str> = o
        .log
        .lines()
        .filter(|l| l.starts_with("[download]") && l.contains(" at ") && !l.contains("100%"))
        .collect();
    assert!(!progress.is_empty());
    assert!(
        progress
            .iter()
            .all(|l| !l.contains('%') && !l.contains(" ETA ")),
        "{progress:?}"
    );
}

#[test]
fn test_slow_download_ignoring_range_finishes_in_one_request() {
    let data = body(20 * 1024);
    let mut r = Reply::ok(&data);
    r.trickle = Some(Duration::from_millis(75));
    let srv = Server::start(Box::new(move |_, _| Reply {
        body: r.body.clone(),
        headers: vec![],
        ..r
    }));
    let dir = scratch("slow");
    let fetcher = UreqFetcher::with_timeouts(
        false,
        HttpTimeouts {
            fetch: Duration::from_millis(300),
            ..HttpTimeouts::default()
        },
    );
    let dest = dir.join("s.mp4");
    let o = run_job_with(
        &fetcher,
        &srv.url(),
        &dest,
        Some(1024),
        &fast(),
        &BTreeMap::new(),
    );
    assert_eq!(srv.requests().len(), 1);
    assert!(srv.requests()[0].range.is_some());
    assert!(!o.log.contains("Got error"), "{}", o.log);
    assert_eq!(std::fs::read(dest).unwrap(), data);
    assert_eq!(o.result.clone().unwrap(), 20 * 1024);
    let n = o.log.lines().filter(|l| l.contains("% of")).count();
    assert!(n >= 5, "expected several progress lines, got {n}");
}

#[test]
fn test_chunked_mode_fetches_the_file_in_ranged_pieces() {
    let data = body(3_500);
    let d = data.clone();
    let srv = Server::start(Box::new(move |_, s| {
        Reply::partial(&d, s.range.as_deref().unwrap())
    }));
    let dir = scratch("chunks");
    let dest = dir.join("c.mp4");
    let o = run_job(&srv.url(), &dest, Some(1_000), &fast());
    assert_eq!(o.result.clone().unwrap(), 3_500);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    let ranges: Vec<String> = srv.requests().into_iter().filter_map(|s| s.range).collect();
    assert_eq!(
        ranges,
        [
            "bytes=0-999",
            "bytes=1000-1999",
            "bytes=2000-2999",
            "bytes=3000-3999"
        ]
    );
}

#[test]
fn test_chunked_mode_with_an_unknown_total_stops_on_a_short_chunk() {
    let data = body(2_500);
    let d = data.clone();
    let srv = Server::start(Box::new(move |_, s| {
        let mut r = Reply::partial(&d, s.range.as_deref().unwrap());
        r.headers = vec![(
            "Content-Range".into(),
            r.headers[0]
                .1
                .rsplit_once('/')
                .map(|(a, _)| format!("{a}/*"))
                .unwrap(),
        )];
        r
    }));
    let dir = scratch("chunks-unknown");
    let dest = dir.join("c.mp4");
    let o = run_job(&srv.url(), &dest, Some(1_000), &fast());
    assert_eq!(o.result.clone().unwrap(), 2_500);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
}

#[test]
fn test_chunked_mode_against_a_server_that_ignores_range() {
    let data = body(5_000);
    let d = data.clone();
    let srv = Server::start(Box::new(move |_, _| Reply::ok(&d)));
    let dir = scratch("chunks-ignored");
    let dest = dir.join("c.mp4");
    let o = run_job(&srv.url(), &dest, Some(1_000), &fast());
    assert_eq!(o.result.clone().unwrap(), 5_000);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert_eq!(srv.requests().len(), 1);
}

#[test]
fn test_unwritable_destination_is_an_io_error() {
    let srv = Server::start(Box::new(|_, _| Reply::ok(b"data")));
    let dir = scratch("io");
    let dest = dir.join("missing-dir").join("f.mp4");
    let o = run_job(&srv.url(), &dest, None, &fast());
    assert!(matches!(o.result, Err(Error::Io(_))), "{:?}", o.result);
}

#[test]
fn test_existing_file_is_not_downloaded_again() {
    let srv = Server::start(Box::new(|_, _| Reply::ok(b"new")));
    let dir = scratch("exists");
    let dest = dir.join("e.mp4");
    std::fs::write(&dest, b"already here").unwrap();
    let o = run_job(&srv.url(), &dest, None, &fast());
    assert_eq!(o.result.clone().unwrap(), 12);
    assert!(o.log.contains("has already been downloaded"));
    assert!(srv.requests().is_empty());
    assert_eq!(std::fs::read(&dest).unwrap(), b"already here");
}

#[test]
fn test_a_stream_that_dies_mid_body_without_a_length_header_keeps_what_arrived() {
    // Chunked-less, length-less bodies end at EOF and are accepted as complete.
    let mut r = Reply::ok(&body(1_500));
    r.declared_len = None;
    let srv = Server::start(Box::new(move |_, _| Reply {
        body: r.body.clone(),
        headers: vec![],
        ..r
    }));
    let dir = scratch("eof");
    let o = run_job(&srv.url(), &dir.join("f.mp4"), None, &fast());
    assert_eq!(o.result.clone().unwrap(), 1_500);
}

#[test]
fn test_content_range_parser_and_reason_phrases() {
    assert_eq!(
        parse_content_range("bytes 5-9/10"),
        Some((Some(5), Some(10)))
    );
    assert_eq!(parse_content_range("bytes */10"), Some((None, Some(10))));
    assert_eq!(parse_content_range("bytes 5-9/*"), Some((Some(5), None)));
    assert_eq!(parse_content_range("items 5-9/10"), None);
    assert_eq!(parse_content_range("garbage"), None);
    for s in [
        400u16, 401, 403, 404, 410, 416, 429, 451, 500, 502, 503, 504, 418,
    ] {
        assert!(!reason(s).is_empty());
    }
}
