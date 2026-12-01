//! Ranged-chunk mode (`Format.http_chunk_size`, yt-dlp's `http_chunk_size`)
//! against a loopback server that behaves like a real static file host:
//! 206 + Content-Range, 416 past the end, connections that die mid-chunk.

mod common;
use common::loopback::{pattern, serve_bytes, Reply, Server};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use telluride::download::transfer::{part_path, TransferConfig, CHUNK_SIZE};
use telluride::download::{download_with, Config};
use telluride::extractor::Context;
use telluride::http::UreqFetcher;
use telluride::model::{Format, Info};

const MIB: usize = 1024 * 1024;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("telluride-chunk-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn info(url: &str) -> Info {
    Info {
        id: "c1".into(),
        title: "Chunked".into(),
        formats: vec![Format {
            vcodec: "avc1".into(),
            acodec: "mp4a".into(),
            http_chunk_size: Some(CHUNK_SIZE),
            ..Format::new("137", url, "mp4")
        }],
        ..Info::default()
    }
}

fn run(info: &Info, dir: &Path) -> (Result<(), telluride::Error>, String) {
    let cfg = Config {
        dir: dir.to_path_buf(),
        ffmpeg: None,
        transfer: TransferConfig {
            retries: 2,
            backoff: Duration::ZERO,
            progress_interval: Duration::from_millis(50),
        },
        skip_unavailable_fragments: true,
    };
    let fetcher = UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &fetcher,
        max_entries: 50,
    };
    let mut out = Vec::new();
    let r = download_with(&ctx, info, false, &mut out, &cfg);
    (r, String::from_utf8(out).unwrap())
}

fn host(file: Vec<u8>) -> Server {
    Server::start(Box::new(move |req| {
        serve_bytes(&file, req.range.as_deref())
    }))
}

fn ranges(srv: &Server) -> Vec<String> {
    srv.requests().into_iter().filter_map(|r| r.range).collect()
}

const OUT: &str = "Chunked-[c1].mp4";

#[test]
fn test_ten_mib_chunks_cover_a_25_mib_file() {
    let file = pattern(25 * MIB, 3);
    let srv = host(file.clone());
    let dir = scratch("25");
    let (r, log) = run(&info(&srv.url("/v.mp4")), &dir);
    r.unwrap();
    assert_eq!(std::fs::read(dir.join(OUT)).unwrap(), file);
    assert_eq!(
        ranges(&srv),
        [
            "bytes=0-10485759",
            "bytes=10485760-20971519",
            "bytes=20971520-31457279"
        ]
    );
    assert!(srv
        .requests()
        .iter()
        .all(|r| r.headers.get("accept-encoding").map(String::as_str) == Some("identity")));
    assert!(log
        .lines()
        .last()
        .unwrap()
        .starts_with("[download] 100% of"));
}

#[test]
fn test_a_file_that_is_an_exact_multiple_of_the_chunk_needs_no_extra_request() {
    let srv = host(pattern(20 * MIB, 4));
    let dir = scratch("exact");
    run(&info(&srv.url("/v.mp4")), &dir).0.unwrap();
    assert_eq!(ranges(&srv).len(), 2, "{:?}", ranges(&srv));
}

#[test]
fn test_a_file_smaller_than_one_chunk_is_one_request() {
    let file = pattern(300_000, 5);
    let srv = host(file.clone());
    let dir = scratch("small");
    run(&info(&srv.url("/v.mp4")), &dir).0.unwrap();
    assert_eq!(std::fs::read(dir.join(OUT)).unwrap(), file);
    assert_eq!(ranges(&srv), ["bytes=0-10485759"]);
}

#[test]
fn test_a_chunk_that_dies_midway_resumes_inside_the_chunk() {
    let file = pattern(15 * MIB, 6);
    let f = file.clone();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = Arc::clone(&hits);
    let srv = Server::start(Box::new(move |req| {
        let full = serve_bytes(&f, req.range.as_deref());
        // The second request (start of chunk two) dies after 3 MiB.
        if h.fetch_add(1, Ordering::SeqCst) == 1 {
            let mut cut = Reply::dropped_after(&full.body, 3 * MIB);
            cut.status = full.status;
            cut.headers = full.headers;
            return cut;
        }
        full
    }));
    let dir = scratch("drop");
    let (r, log) = run(&info(&srv.url("/v.mp4")), &dir);
    r.unwrap();
    assert_eq!(std::fs::read(dir.join(OUT)).unwrap(), file);
    let rs = ranges(&srv);
    assert_eq!(rs[0], "bytes=0-10485759");
    assert_eq!(rs[1], "bytes=10485760-20971519");
    assert_eq!(
        rs[2],
        format!("bytes={}-{}", 13 * MIB, 13 * MIB + 10 * MIB - 1),
        "resume continues after the 3 MiB that arrived"
    );
    assert!(log.contains("Retrying (1/2)"), "{log}");
}

#[test]
fn test_chunk_mode_resumes_from_an_existing_part_file() {
    let file = pattern(12 * MIB, 7);
    let srv = host(file.clone());
    let dir = scratch("resume");
    std::fs::write(part_path(&dir.join(OUT)), &file[..4 * MIB]).unwrap();
    run(&info(&srv.url("/v.mp4")), &dir).0.unwrap();
    assert_eq!(std::fs::read(dir.join(OUT)).unwrap(), file);
    assert_eq!(
        ranges(&srv)[0],
        format!("bytes={}-{}", 4 * MIB, 4 * MIB + 10 * MIB - 1)
    );
}

#[test]
fn test_a_range_past_the_end_is_416_and_reported_not_looped() {
    // The host says the file is shorter than our .part: stale, discard it.
    let file = pattern(2 * MIB, 8);
    let srv = host(file.clone());
    let dir = scratch("stale");
    std::fs::write(part_path(&dir.join(OUT)), pattern(5 * MIB, 9)).unwrap();
    run(&info(&srv.url("/v.mp4")), &dir).0.unwrap();
    assert_eq!(std::fs::read(dir.join(OUT)).unwrap(), file);
}
