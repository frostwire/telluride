//! `UreqFetcher` against a loopback HTTP server built on `std` only.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;
use telluride::error::Error;
use telluride::http::{get_ok, Fetcher, HttpTimeouts, Method, Request, UreqFetcher};

/// Serves `connections` requests, answering by path; returns the base URL.
fn serve(connections: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let base2 = base.clone();
    thread::spawn(move || {
        for _ in 0..connections {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            handle(stream, &base2);
        }
    });
    base
}

fn handle(mut stream: TcpStream, base: &str) {
    let mut buf = [0u8; 8192];
    let mut raw = Vec::new();
    loop {
        let n = stream.read(&mut buf).unwrap_or(0);
        raw.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&raw).to_string();
        if let Some(head_end) = text.find("\r\n\r\n") {
            let len = text
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if raw.len() >= head_end + 4 + len || n == 0 {
                break;
            }
        } else if n == 0 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let first = text.lines().next().unwrap_or("");
    let path = first.split_whitespace().nth(1).unwrap_or("/");
    let (status, extra, body): (&str, String, String) = match path {
        "/slow" | "/stall" => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 21\r\n\r\na");
            if path == "/stall" {
                thread::sleep(Duration::from_secs(4));
            }
            for _ in 0..20 {
                thread::sleep(Duration::from_millis(150));
                if stream.write_all(b"b").is_err() {
                    break;
                }
            }
            return;
        }
        "/silent" => {
            thread::sleep(Duration::from_secs(5));
            ("200 OK", String::new(), "late".into())
        }
        "/ok" => ("200 OK", String::new(), "hello".into()),
        "/echo-ua" => {
            let ua = text
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("user-agent:"))
                .unwrap_or("")
                .to_string();
            ("200 OK", String::new(), ua)
        }
        "/echo-post" => (
            "200 OK",
            String::new(),
            text.split("\r\n\r\n").nth(1).unwrap_or("").to_string(),
        ),
        "/redirect" => (
            "302 Found",
            format!("Location: {base}/ok\r\n"),
            String::new(),
        ),
        "/cookies" => (
            "200 OK",
            "Set-Cookie: ss=abc123; Path=/; HttpOnly\r\nSet-Cookie: bs=xyz; expires=Tue, 30 Nov 2027 05:14:38 GMT\r\n"
                .to_string(),
            "jar".into(),
        ),
        "/gzip" => (
            "200 OK",
            "Content-Encoding: gzip\r\n".into(),
            "not really gzip".into(),
        ),
        "/teapot" => ("418 I'm a teapot", String::new(), "short and stout".into()),
        _ => ("404 Not Found", String::new(), "nope".into()),
    };
    let head_only = first.starts_with("HEAD");
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{}",
        body.len(),
        if head_only { "" } else { &body }
    );
    let _ = stream.write_all(resp.as_bytes());
}

/// A plain GET returns status, body and lower-cased headers.
#[test]
fn test_get_reads_status_body_and_headers() {
    let base = serve(1);
    let r = UreqFetcher::new(false)
        .fetch(&Request::get(format!("{base}/ok")))
        .unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.text(), "hello");
    assert_eq!(r.header("content-type"), Some("text/plain"));
}

/// Non-2xx is data for `fetch`, an error for `get_ok`.
#[test]
fn test_non_success_statuses() {
    let base = serve(2);
    let f = UreqFetcher::new(false);
    assert_eq!(
        f.fetch(&Request::get(format!("{base}/teapot")))
            .unwrap()
            .status,
        418
    );
    assert!(matches!(
        get_ok(&f, &Request::get(format!("{base}/missing"))),
        Err(Error::Http { status: 404, .. })
    ));
}

/// Redirects are followed and the final URL is reported.
#[test]
fn test_redirect_final_url() {
    let base = serve(2);
    let r = UreqFetcher::new(false)
        .fetch(&Request::get(format!("{base}/redirect")))
        .unwrap();
    assert_eq!(r.text(), "hello");
    assert_eq!(r.final_url, format!("{base}/ok"));
}

/// Custom headers go out; the default User-Agent is a browser's.
#[test]
fn test_headers_and_default_user_agent() {
    let base = serve(2);
    let f = UreqFetcher::new(false);
    let r = f.fetch(&Request::get(format!("{base}/echo-ua"))).unwrap();
    assert!(r.text().contains("Mozilla/5.0"));
    let r = f
        .fetch(&Request::get(format!("{base}/echo-ua")).header("User-Agent", "Custom/1"))
        .unwrap();
    assert!(r.text().contains("Custom/1"));
}

/// POST sends the JSON body and content type.
#[test]
fn test_post_json_body() {
    let base = serve(1);
    let r = UreqFetcher::new(false)
        .fetch(&Request::post_json(
            format!("{base}/echo-post"),
            r#"{"a":1}"#,
        ))
        .unwrap();
    assert_eq!(r.text(), r#"{"a":1}"#);
}

/// HEAD returns headers without a body.
#[test]
fn test_head_has_no_body() {
    let base = serve(1);
    let mut req = Request::get(format!("{base}/ok"));
    req.method = Method::Head;
    let r = UreqFetcher::new(false).fetch(&req).unwrap();
    assert_eq!(r.status, 200);
    assert!(r.body.is_empty());
}

/// Streaming open yields the body through a reader.
#[test]
fn test_open_streams_body() {
    let base = serve(1);
    let mut s = UreqFetcher::new(false)
        .open(&Request::get(format!("{base}/ok")))
        .unwrap();
    let mut text = String::new();
    s.reader.read_to_string(&mut text).unwrap();
    assert_eq!((s.status, text.as_str()), (200, "hello"));
}

/// A refused connection is a Network error with no panic.
#[test]
fn test_connection_refused_is_network_error() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let err = UreqFetcher::new(false)
        .fetch(&Request::get(format!("http://127.0.0.1:{port}/")))
        .unwrap_err();
    assert!(matches!(err, Error::Network(_)));
}

/// The insecure flag only changes TLS verification, so it builds either way.
#[test]
fn test_insecure_constructor_builds() {
    let base = serve(1);
    let r = UreqFetcher::new(true)
        .fetch(&Request::get(format!("{base}/ok")))
        .unwrap();
    assert_eq!(r.status, 200);
}

/// Repeated headers are kept (joined by a newline), so every `Set-Cookie` of an
/// answer reaches the extractors, which turn them into a `Cookie` header.
#[test]
fn test_repeated_set_cookie_headers_are_all_kept() {
    let base = serve(1);
    let r = UreqFetcher::new(false)
        .fetch(&Request::get(format!("{base}/cookies")))
        .unwrap();
    let raw = r.header("set-cookie").unwrap();
    assert_eq!(raw.lines().count(), 2, "{raw:?}");
    assert_eq!(
        telluride::util::cookie_header(raw),
        "ss=abc123; bs=xyz",
        "names and values only, attributes dropped"
    );
}

/// A HEAD answer advertises `Content-Encoding: gzip` and has no body (TikTok's
/// short links do); there is nothing to decompress, so it must not fail.
#[test]
fn test_head_of_a_gzip_resource_does_not_try_to_decode_a_body() {
    let base = serve(1);
    let mut req = Request::get(format!("{base}/gzip"));
    req.method = Method::Head;
    let r = UreqFetcher::new(false).fetch(&req).unwrap();
    assert_eq!(r.status, 200);
    assert!(r.body.is_empty());
}

/// `Request::page` carries yt-dlp's standard headers; `Request::get` stays bare.
#[test]
fn test_page_requests_carry_the_standard_headers() {
    let page = telluride::http::Request::page("https://example.com/p");
    assert_eq!(page.headers, telluride::http::std_headers());
    assert!(telluride::http::Request::get("https://example.com/p")
        .headers
        .is_empty());
}

/// Shorter than the slow body takes, 3 s, and long enough for a busy machine to answer.
const SHORT: Duration = Duration::from_secs(1);

fn short_fetcher() -> UreqFetcher {
    UreqFetcher::with_timeouts(
        false,
        HttpTimeouts {
            fetch: SHORT,
            stall: Duration::from_secs(2),
            ..HttpTimeouts::default()
        },
    )
}

#[test]
fn test_open_keeps_reading_past_fetch_deadline() {
    let req = Request::get(format!("{}/slow", serve(1)));
    let mut stream = short_fetcher().open(&req).unwrap();
    let mut body = Vec::new();
    stream.reader.read_to_end(&mut body).unwrap();
    assert_eq!(body, b"abbbbbbbbbbbbbbbbbbbb");
}

#[test]
fn test_fetch_limits_total_time_despite_progress() {
    let req = Request::get(format!("{}/slow", serve(1)));
    assert!(matches!(
        short_fetcher().fetch(&req),
        Err(Error::Network(_))
    ));
}

#[test]
fn test_open_times_out_on_a_stalled_read() {
    let req = Request::get(format!("{}/stall", serve(1)));
    let mut stream = short_fetcher().open(&req).unwrap();
    let mut body = Vec::new();
    stream.reader.read_to_end(&mut body).unwrap_err();
    assert_eq!(body, b"a");
}

/// The body may take for ever, the answer may not.
#[test]
fn test_open_times_out_when_no_response_comes() {
    let req = Request::get(format!("{}/silent", serve(1)));
    let fetcher = UreqFetcher::with_timeouts(
        false,
        HttpTimeouts {
            fetch: SHORT,
            stall: Duration::from_secs(30),
            ..HttpTimeouts::default()
        },
    );
    assert!(matches!(fetcher.open(&req), Err(Error::Network(_))));
}

#[test]
fn test_explicit_timeout_limits_stream_even_with_progress() {
    let req = Request::get(format!("{}/slow", serve(1))).timeout(SHORT);
    let mut stream = UreqFetcher::new(false).open(&req).unwrap();
    let mut body = Vec::new();
    stream.reader.read_to_end(&mut body).unwrap_err();
    assert!(!body.is_empty());
}

#[test]
fn test_post_honors_explicit_timeout() {
    let req = Request::post_json(format!("{}/slow", serve(1)), "{}").timeout(SHORT);
    assert!(matches!(
        UreqFetcher::new(false).fetch(&req),
        Err(Error::Network(_))
    ));
}
