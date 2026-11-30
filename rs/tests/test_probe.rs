//! The central dead-link check: every direct link a video offers is tried with a
//! one-byte request, and the ones the server refuses are dropped.

mod common;
use common::{fixture, MockFetcher};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use telluride::app::extract_video;
use telluride::error::{Error, Result};
use telluride::extractor::Context;
use telluride::http::{Fetcher, Request, Response, Stream};
use telluride::model::{Format, Info};
use telluride::probe::{check_info, is_refusal, probe_formats, MAX_PROBED, PROBE_TIMEOUT};

const PAGE: &str = "https://site.example.com/watch/1";

fn url(n: usize) -> String {
    format!("https://cdn.example.com/f{n}.mp4")
}

fn format(n: usize) -> Format {
    let mut f = Format::new(format!("f{n}"), url(n), "mp4");
    f.protocol = Some("https".into());
    f
}

fn info(key: &str, formats: Vec<Format>) -> Info {
    Info {
        id: "1".into(),
        title: "t".into(),
        extractor: key.into(),
        extractor_key: key.into(),
        webpage_url: PAGE.into(),
        formats,
        ..Info::default()
    }
}

fn ids(i: &Info) -> Vec<&str> {
    i.formats.iter().map(|f| f.format_id.as_str()).collect()
}

fn answers(status: u16) -> (String, u16) {
    (url(0), status)
}

fn mock_with(routes: &[(String, u16)]) -> MockFetcher {
    routes.iter().fold(MockFetcher::new(), |m, (u, s)| {
        m.route(u, *s, "video/mp4", vec![0])
    })
}

/// Which statuses mean a dead link.
#[test]
fn test_only_client_refusals_other_than_429_are_dead() {
    for dead in [400, 401, 403, 404, 410, 451] {
        assert!(is_refusal(dead), "{dead}");
    }
    for alive in [200, 206, 301, 429, 500, 502, 503] {
        assert!(!is_refusal(alive), "{alive}");
    }
}

/// A link is kept or dropped by what the server answers.
#[test]
fn test_each_answer_keeps_or_drops_the_link() {
    for (status, kept) in [
        (200, true),
        (206, true),
        (403, false),
        (404, false),
        (410, false),
        (401, false),
        (429, true),
        (500, true),
        (503, true),
    ] {
        let f = mock_with(&[answers(status), (url(1), 206)]);
        let mut i = info("Site", vec![format(0), format(1)]);
        check_info(&f, &mut i).unwrap();
        assert_eq!(
            i.formats.iter().any(|x| x.format_id == "f0"),
            kept,
            "status {status}"
        );
        assert!(i.formats.iter().any(|x| x.format_id == "f1"));
    }
}

/// A dropped connection says nothing about the link: it stays.
#[test]
fn test_an_offline_probe_keeps_every_link() {
    let mut i = info("Site", vec![format(0), format(1)]);
    check_info(&MockFetcher::offline(), &mut i).unwrap();
    assert_eq!(ids(&i), ["f0", "f1"]);
}

/// The request is one byte, with the standard headers, the page's and the format's own.
#[test]
fn test_the_probe_asks_for_one_byte_with_all_the_headers() {
    let f = mock_with(&[(url(0), 206)]);
    let mut page_headers = BTreeMap::new();
    page_headers.insert("Cookie".to_string(), "from=page".to_string());
    page_headers.insert(
        "Referer".to_string(),
        "https://page.example.com/".to_string(),
    );
    let mut fmt = format(0);
    fmt.http_headers
        .insert("Referer".into(), "https://format.example.com/".into());
    let mut i = info("Site", vec![fmt]);
    i.http_headers = page_headers;
    check_info(&f, &mut i).unwrap();
    let seen = &f.request_headers(&url(0))[0];
    assert_eq!(seen.get("Range").map(String::as_str), Some("bytes=0-0"));
    assert_eq!(seen.get("Cookie").map(String::as_str), Some("from=page"));
    // the format's own header beats the page's
    assert_eq!(
        seen.get("Referer").map(String::as_str),
        Some("https://format.example.com/")
    );
    assert!(seen.contains_key("User-Agent"), "{seen:?}");
}

/// HLS, DASH and fragmented links are not plain files: no request is made for them.
#[test]
fn test_only_direct_files_are_probed() {
    let mut hls = format(1);
    hls.protocol = Some("m3u8_native".into());
    hls.url = "https://cdn.example.com/master.m3u8".into();
    let mut dash = format(2);
    dash.protocol = Some("http_dash_segments".into());
    dash.url = "https://cdn.example.com/manifest.mpd".into();
    let mut no_protocol = format(3);
    no_protocol.protocol = None;
    let f = mock_with(&[(url(0), 206), (url(3), 206)]);
    let mut i = info("Site", vec![format(0), hls, dash, no_protocol]);
    check_info(&f, &mut i).unwrap();
    assert_eq!(f.requested().len(), 2);
    assert_eq!(ids(&i), ["f0", "f1", "f2", "f3"]);
}

/// Only the best MAX_PROBED direct formats cost a request; the rest are left as they are.
#[test]
fn test_at_most_the_best_twelve_are_probed() {
    let mut routes: Vec<(String, u16)> = (0..20).map(|n| (url(n), 206)).collect();
    routes[19].1 = 403; // the best is dead, so it is among those probed
    routes[3].1 = 403; // a worse one is not probed, so it stays
    let f = mock_with(&routes);
    let mut i = info("Site", (0..20).map(format).collect());
    check_info(&f, &mut i).unwrap();
    assert_eq!(f.requested().len(), MAX_PROBED);
    assert!(
        !f.requested().contains(&url(7)),
        "worse formats are skipped"
    );
    assert!(f.requested().contains(&url(8)));
    assert!(!ids(&i).contains(&"f19"));
    assert!(ids(&i).contains(&"f3"));
    assert_eq!(i.formats.len(), 19);
}

/// A video whose every link is dead is an error with yt-dlp's wording, not an empty list.
#[test]
fn test_all_links_dead_is_requested_format_not_available() {
    let f = mock_with(&[(url(0), 403), (url(1), 410)]);
    let mut i = info("Site", vec![format(0), format(1)]);
    assert_eq!(
        check_info(&f, &mut i).unwrap_err(),
        Error::Download("Requested format is not available".into())
    );
}

/// HLS survives when every plain link is dead.
#[test]
fn test_dead_plain_links_leave_the_hls() {
    let mut hls = format(9);
    hls.protocol = Some("m3u8_native".into());
    hls.url = "https://cdn.example.com/master.m3u8".into();
    let f = mock_with(&[(url(0), 410)]);
    let mut i = info("Site", vec![format(0), hls]);
    check_info(&f, &mut i).unwrap();
    assert_eq!(ids(&i), ["f9"]);
}

/// Nothing to probe, nothing requested.
#[test]
fn test_no_formats_make_no_request() {
    let f = MockFetcher::new();
    let mut i = info("Site", vec![]);
    check_info(&f, &mut i).unwrap();
    assert!(f.requested().is_empty());
}

/// YouTube checks its own links.
#[test]
fn test_youtube_is_not_probed() {
    let f = MockFetcher::new(); // would answer 404 to anything
    let mut i = info("Youtube", vec![format(0), format(1)]);
    check_info(&f, &mut i).unwrap();
    assert!(f.requested().is_empty());
    assert_eq!(i.formats.len(), 2);
}

/// A direct link the user pasted is the file itself.
#[test]
fn test_a_pasted_direct_link_is_not_probed() {
    let f = MockFetcher::new();
    let mut only = format(0);
    only.url = PAGE.into();
    let mut i = info("Generic", vec![only]);
    check_info(&f, &mut i).unwrap();
    assert!(f.requested().is_empty());
}

/// The shared helper extractors may still call drops dead links the same way.
#[test]
fn test_probe_formats_helper() {
    let f = mock_with(&[(url(0), 403), (url(1), 206)]);
    let mut formats = vec![format(0), format(1)];
    probe_formats(&f, &mut formats, &BTreeMap::new());
    assert_eq!(formats.len(), 1);
    assert_eq!(formats[0].format_id, "f1");
}

/// Through the entry points the CLI and the JNI library use.
#[test]
fn test_extract_video_and_the_api_drop_dead_links() {
    let page = fixture("generic/og_video.html");
    let alive = MockFetcher::new().page(PAGE, &page).route(
        "https://cdn.example.com/v/sunset.mp4",
        206,
        "video/mp4",
        vec![0],
    );
    let ctx = Context {
        fetcher: &alive,
        max_entries: 50,
    };
    assert_eq!(extract_video(&ctx, PAGE).unwrap().formats.len(), 1);
    assert!(telluride::api::query_video_json(&alive, PAGE).is_some());

    let dead = MockFetcher::new().page(PAGE, &page).route(
        "https://cdn.example.com/v/sunset.mp4",
        403,
        "text/plain",
        b"no".to_vec(),
    );
    let ctx = Context {
        fetcher: &dead,
        max_entries: 50,
    };
    assert_eq!(
        extract_video(&ctx, PAGE).unwrap_err().to_string(),
        "Requested format is not available"
    );
    assert!(telluride::api::query_video_json(&dead, PAGE).is_none());
}

/// A fetcher that holds each probe until all of them have arrived, to show they run at once,
/// and that records how the request was made.
struct Gate {
    expected: usize,
    arrived: Mutex<usize>,
    all_here: Condvar,
    gave_up: AtomicUsize,
    fetches: AtomicUsize,
    timeouts: Mutex<Vec<Option<Duration>>>,
}

impl Fetcher for Gate {
    fn fetch(&self, _req: &Request) -> Result<Response> {
        // a probe must never read a body: a server that ignores `Range` would send the file
        self.fetches.fetch_add(1, Ordering::SeqCst);
        Err(Error::Network("fetch used".into()))
    }

    fn open(&self, req: &Request) -> Result<Stream> {
        self.timeouts.lock().unwrap().push(req.timeout);
        let mut arrived = self.arrived.lock().unwrap();
        *arrived += 1;
        self.all_here.notify_all();
        let (_guard, wait) = self
            .all_here
            .wait_timeout_while(arrived, Duration::from_secs(3), |a| *a < self.expected)
            .unwrap();
        if wait.timed_out() {
            // run one after another, the others never came
            self.gave_up.fetch_add(1, Ordering::SeqCst);
        }
        Ok(Stream {
            status: 206,
            headers: BTreeMap::new(),
            reader: Box::new(std::io::empty()),
        })
    }
}

#[test]
fn test_probes_run_at_once_stream_only_and_with_a_short_timeout() {
    let gate = Gate {
        expected: 5,
        arrived: Mutex::new(0),
        all_here: Condvar::new(),
        gave_up: AtomicUsize::new(0),
        fetches: AtomicUsize::new(0),
        timeouts: Mutex::new(Vec::new()),
    };
    let mut i = info("Site", (0..5).map(format).collect());
    let started = std::time::Instant::now();
    check_info(&gate, &mut i).unwrap();
    assert_eq!(
        gate.gave_up.load(Ordering::SeqCst),
        0,
        "the probes were not concurrent"
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(gate.fetches.load(Ordering::SeqCst), 0, "no body was read");
    let timeouts = gate.timeouts.lock().unwrap();
    assert_eq!(timeouts.len(), 5);
    assert!(timeouts.iter().all(|t| *t == Some(PROBE_TIMEOUT)));
    assert_eq!(i.formats.len(), 5);
}
