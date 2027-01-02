//! HLS downloading against loopback servers: real fixture playlists (Apple
//! bipbop, fMP4 with byte ranges, AES-128, master), mid-stream failures,
//! missing fragments, unsupported encryption, and real ffmpeg-made streams.

mod common;
use aes::Aes128;
use cbc::cipher::{BlockModeEncrypt, KeyIvInit};
use common::loopback::{pattern, serve_bytes, serve_dir, Handler, Reply, Server};
use common::{find_ffmpeg, fixture, MockFetcher};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use telluride::download::fragments::decrypt_aes128_cbc;
use telluride::download::transfer::TransferConfig;
use telluride::download::{download_with, Config};
use telluride::error::Error;
use telluride::extractor::Context;
use telluride::http::UreqFetcher;
use telluride::model::{Format, Info};

const OUT: &str = "HLS_Test-[hls1].mp4";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("telluride-hls-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &Path, skip: bool) -> Config {
    Config {
        dir: dir.to_path_buf(),
        transfer: TransferConfig {
            retries: 1,
            backoff: Duration::ZERO,
            progress_interval: Duration::ZERO,
        },
        skip_unavailable_fragments: skip,
    }
}

/// A generic-extractor style format: just the playlist URL.
fn hls_info(url: &str) -> Info {
    Info {
        id: "hls1".into(),
        title: "HLS Test".into(),
        formats: vec![Format {
            protocol: Some("m3u8_native".into()),
            vcodec: "unknown".into(),
            acodec: "unknown".into(),
            ..Format::new("hls", url, "m3u8")
        }],
        ..Info::default()
    }
}

fn run(info: &Info, cfg: &Config) -> (Result<(), Error>, String) {
    let fetcher = UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &fetcher,
        max_entries: 50,
    };
    let mut out = Vec::new();
    let r = download_with(&ctx, info, false, &mut out, cfg);
    (r, String::from_utf8(out).unwrap())
}

/// The first `n` segments of a media playlist, closed with ENDLIST.
fn cut_playlist(text: &str, n: usize) -> String {
    let mut out = String::new();
    let mut segs = 0;
    for line in text.lines() {
        if line.starts_with("#EXT-X-ENDLIST") {
            continue;
        }
        let is_seg = !line.starts_with('#') && !line.trim().is_empty();
        if is_seg && segs == n {
            break;
        }
        out.push_str(line);
        out.push('\n');
        segs += usize::from(is_seg);
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

fn seg_body(path: &str) -> Vec<u8> {
    let seed = path
        .bytes()
        .fold(7u64, |a, b| a.wrapping_mul(31).wrapping_add(u64::from(b)));
    pattern(4_000 + (seed % 3_000) as usize, seed)
}

/// Serves `playlist` at `/pl.m3u8` and `seg_body` for every other path.
fn simple_server(playlist: String) -> Server {
    Server::start(Box::new(move |req| {
        if req.path == "/pl.m3u8" {
            Reply::ok(playlist.clone().into_bytes())
        } else {
            Reply::ok(seg_body(&req.path))
        }
    }))
}

fn gear1(n: usize) -> String {
    cut_playlist(&fixture("formats/apple_bipbop_4x3_gear1_media.m3u8"), n)
}

fn gear1_expected(n: usize) -> Vec<u8> {
    (0..n)
        .flat_map(|i| seg_body(&format!("/fileSequence{i}.ts")))
        .collect()
}

fn output(dir: &Path) -> Vec<u8> {
    std::fs::read(dir.join(OUT)).unwrap()
}

fn frostwire_progress() -> Regex {
    // TellurideParser.REGEX_PROGRESS, as in test_download_progress.rs.
    Regex::new(concat!(
        "(?is)",
        r"(?<percentage>\d{1,3}\.\d{1,3})",
        r"\% of .*?",
        r"(?<size>\d+\.\d{1,3})",
        r"(?<unitSize>[KMGTP]iB) at.*?",
        r"(?<rate>\d+\.\d{1,3})",
        r"(?<unitRate>[KMGTP]iB/s) ETA ",
        r"(?<eta>\d{1,3}\:\d{1,3})",
    ))
    .unwrap()
}

// ---------------------------------------------------------------------------

#[test]
fn test_bipbop_playlist_is_concatenated_with_fragment_progress() {
    let srv = simple_server(gear1(6));
    let dir = scratch("bipbop");
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    r.unwrap();
    assert_eq!(output(&dir), gear1_expected(6));
    assert!(!dir.join(format!("{OUT}.part")).exists());
    assert!(!dir.join(format!("{OUT}.part.frag")).exists());
    let lines: Vec<&str> = log.lines().collect();
    assert!(lines
        .iter()
        .any(|l| l.starts_with("[download] Destination: ") && l.ends_with(OUT)));
    assert!(lines.last().unwrap().starts_with("[download] 100% of"));
    let re = frostwire_progress();
    let frag_lines: Vec<&&str> = lines.iter().filter(|l| l.contains("(frag ")).collect();
    assert!(frag_lines.iter().any(|l| l.contains("(frag 6/6)")));
    assert!(
        frag_lines
            .iter()
            .any(|l| re.is_match(l) && l.contains("of ~")),
        "no estimated line matches FrostWire's regex: {frag_lines:?}"
    );
    assert!(!log.contains("ERROR:"));
}

#[test]
fn test_fmp4_playlist_with_byte_ranges_and_init_section() {
    let file = pattern(8_000_000, 11);
    let playlist = cut_playlist(&fixture("formats/apple_adv_v5_media.m3u8"), 5);
    let f2 = file.clone();
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/pl.m3u8" {
            Reply::ok(playlist.clone().into_bytes())
        } else {
            serve_bytes(&f2, req.range.as_deref())
        }
    }));
    let dir = scratch("fmp4");
    let (r, _) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    r.unwrap();
    // init 719@0 then five ranges that follow each other: a file prefix.
    let end = 719 + 1_508_000 + 1_510_244 + 1_504_861 + 1_504_227 + 1_505_025;
    assert_eq!(output(&dir), file[..end]);
    let ranged = srv.requests().iter().filter(|r| r.range.is_some()).count();
    assert_eq!(ranged, 6, "init + 5 segments are ranged requests");
}

#[test]
fn test_fmp4_server_that_ignores_range_still_yields_the_right_bytes() {
    let file = pattern(300_000, 5);
    let playlist = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MAP:URI=\"main.mp4\",BYTERANGE=\"100@0\"\n#EXTINF:6,\n#EXT-X-BYTERANGE:1000@100\nmain.mp4\n#EXTINF:6,\n#EXT-X-BYTERANGE:2000@1100\nmain.mp4\n#EXT-X-ENDLIST\n".to_string();
    let f2 = file.clone();
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/pl.m3u8" {
            Reply::ok(playlist.clone().into_bytes())
        } else {
            Reply::ok(f2.clone())
        }
    }));
    let dir = scratch("noranges");
    run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap();
    assert_eq!(output(&dir), file[..3100]);
}

fn encrypt(plain: &[u8], key: &[u8; 16], iv: &[u8; 16]) -> Vec<u8> {
    let pad = 16 - plain.len() % 16;
    let mut data = plain.to_vec();
    data.extend(std::iter::repeat_n(pad as u8, pad));
    let mut enc = cbc::Encryptor::<Aes128>::new(key.into(), iv.into());
    for chunk in data.as_chunks_mut::<16>().0 {
        enc.encrypt_block(chunk.into());
    }
    data
}

fn aes_server(
    playlist: String,
    key: [u8; 16],
    key_for_server: Vec<u8>,
    iv_of: fn(u64) -> [u8; 16],
) -> (Server, Vec<u8>) {
    let seg_names: Vec<String> = playlist
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty() && !l.contains(".key"))
        .map(str::to_string)
        .collect();
    let mut plain = Vec::new();
    let mut cipher = std::collections::HashMap::new();
    for (i, name) in seg_names.iter().enumerate() {
        let p = pattern(1_000 + i * 37, 100 + i as u64);
        // media sequence of the fixture starts at 1
        cipher.insert(format!("/{name}"), encrypt(&p, &key, &iv_of(1 + i as u64)));
        plain.extend(p);
    }
    let srv = Server::start(Box::new(move |req| match req.path.as_str() {
        "/pl.m3u8" => Reply::ok(playlist.clone().into_bytes()),
        "/oceans.key" => Reply::ok(key_for_server.clone()),
        p => cipher
            .get(p)
            .map_or_else(Reply::not_found, |c| Reply::ok(c.clone())),
    }));
    (srv, plain)
}

fn seq_iv(seq: u64) -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv[8..].copy_from_slice(&seq.to_be_bytes());
    iv
}

const KEY: [u8; 16] = *b"0123456789abcdef";

#[test]
fn test_aes128_with_the_sequence_number_as_iv() {
    let playlist = fixture("formats/oceans_aes_media.m3u8");
    let (srv, plain) = aes_server(playlist, KEY, KEY.to_vec(), seq_iv);
    let dir = scratch("aes-seq");
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    r.unwrap();
    assert_eq!(output(&dir), plain);
    let key_fetches = srv
        .paths()
        .iter()
        .filter(|p| p.as_str() == "/oceans.key")
        .count();
    assert_eq!(key_fetches, 1, "the key is fetched once, not per segment");
    assert!(!log.contains("ERROR:"));
}

#[test]
fn test_aes128_with_an_explicit_iv() {
    let playlist = fixture("formats/oceans_aes_media.m3u8").replace(
        r#"URI="oceans.key""#,
        r#"URI="oceans.key",IV=0x000102030405060708090A0B0C0D0E0F"#,
    );
    let (srv, plain) = aes_server(playlist, KEY, KEY.to_vec(), |_| {
        let mut iv = [0u8; 16];
        for (i, b) in iv.iter_mut().enumerate() {
            *b = i as u8;
        }
        iv
    });
    let dir = scratch("aes-iv");
    run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap();
    assert_eq!(output(&dir), plain);
}

#[test]
fn test_aes128_wrong_key_is_an_error_and_not_an_output_file() {
    let playlist = fixture("formats/oceans_aes_media.m3u8");
    let (srv, _) = aes_server(playlist, KEY, b"fedcba9876543210".to_vec(), seq_iv);
    let dir = scratch("aes-wrong");
    let (r, _) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    let msg = r.unwrap_err().to_string();
    assert!(msg.contains("could not decrypt a fragment"), "{msg}");
    assert!(!dir.join(OUT).exists());
}

#[test]
fn test_aes128_key_refusals_and_bad_length() {
    let playlist = fixture("formats/oceans_aes_media.m3u8");
    for (key_reply, want) in [
        (vec![1u8; 15], "the AES key is not 16 bytes"),
        (vec![], "the AES key is not 16 bytes"),
    ] {
        let (srv, _) = aes_server(playlist.clone(), KEY, key_reply, seq_iv);
        let dir = scratch("aes-badkey");
        let msg = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
            .0
            .unwrap_err()
            .to_string();
        assert!(msg.contains(want), "{msg}");
    }
    let pl = playlist;
    let srv = Server::start(Box::new(move |req| match req.path.as_str() {
        "/pl.m3u8" => Reply::ok(pl.clone().into_bytes()),
        "/oceans.key" => Reply::status(403),
        _ => Reply::ok(pattern(64, 1)),
    }));
    let dir = scratch("aes-403");
    let msg = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap_err()
        .to_string();
    assert!(
        msg.contains("could not fetch the AES key (HTTP Error 403: Forbidden)"),
        "{msg}"
    );
}

#[test]
fn test_decrypt_matches_openssl_and_rejects_garbage() {
    // `openssl enc -aes-128-cbc -K 000102..0f -iv f0e0d0..00` over 52 bytes.
    let key: [u8; 16] = std::array::from_fn(|i| i as u8);
    let iv: [u8; 16] = [
        0xf0, 0xe0, 0xd0, 0xc0, 0xb0, 0xa0, 0x90, 0x80, 0x70, 0x60, 0x50, 0x40, 0x30, 0x20, 0x10,
        0x00,
    ];
    let hex = "c082c69ee4e9afa19ca203cd9668567c1ebda6efb66ceabddcc39c5a851726d1f1527eaf5b1ad2c68e5ca10d88e84879c74c9a9d0d74b52c4ce7b121a87f059c";
    let cipher: Vec<u8> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let plain = decrypt_aes128_cbc(cipher.clone(), &key, &iv).unwrap();
    assert_eq!(
        plain,
        b"Telluride HLS AES-128 test vector, 51 bytes of text!"
    );
    assert!(decrypt_aes128_cbc(vec![], &key, &iv).is_err());
    assert!(decrypt_aes128_cbc(cipher[..15].to_vec(), &key, &iv).is_err());
    let mut bad_pad = cipher.clone();
    *bad_pad.last_mut().unwrap() ^= 0xff;
    assert!(decrypt_aes128_cbc(bad_pad, &key, &iv).is_err());
    let short = encrypt(&[1, 2, 3], &key, &iv);
    assert_eq!(decrypt_aes128_cbc(short, &key, &iv).unwrap(), [1, 2, 3]);
    // Exactly one block of plaintext gets a whole block of padding.
    let full = encrypt(&[9u8; 16], &key, &iv);
    assert_eq!(full.len(), 32);
    assert_eq!(decrypt_aes128_cbc(full, &key, &iv).unwrap(), [9u8; 16]);
}

#[test]
fn test_sample_aes_is_a_clear_error_and_nothing_is_fetched_after_the_playlist() {
    let playlist = gear1(3).replace(
        "#EXTINF",
        "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"k.key\",KEYFORMAT=\"identity\"\n#EXTINF",
    );
    let srv = simple_server(playlist);
    let dir = scratch("sample");
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    let msg = r.unwrap_err().to_string();
    assert!(msg.contains("SAMPLE-AES"), "{msg}");
    assert!(srv.paths().iter().all(|p| p == "/pl.m3u8"));
    assert!(!log.contains("[download] Destination"));
}

#[test]
fn test_live_and_empty_playlists_are_refused() {
    let live = gear1(3)
        .replace("#EXT-X-ENDLIST\n", "")
        .replace("#EXT-X-PLAYLIST-TYPE:VOD\n", "");
    let srv = simple_server(live);
    let dir = scratch("live");
    let msg = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap_err()
        .to_string();
    assert!(msg.contains("Live HLS"), "{msg}");
    let srv = simple_server("#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-ENDLIST\n".into());
    let msg = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap_err()
        .to_string();
    assert!(msg.contains("no segments"), "{msg}");
}

#[test]
fn test_playlist_404_is_reported_like_yt_dlp() {
    let srv = Server::start(Box::new(|_| Reply::not_found()));
    let dir = scratch("pl404");
    let msg = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap_err()
        .to_string();
    assert_eq!(
        msg,
        "Unable to download m3u8 information: HTTP Error 404: Not Found"
    );
}

// ---- failures ------------------------------------------------------------

#[test]
fn test_a_connection_dropped_mid_fragment_is_retried() {
    let playlist = gear1(5);
    let hits = Arc::new(AtomicUsize::new(0));
    let h = Arc::clone(&hits);
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/pl.m3u8" {
            return Reply::ok(playlist.clone().into_bytes());
        }
        let body = seg_body(&req.path);
        if req.path == "/fileSequence2.ts" && h.fetch_add(1, Ordering::SeqCst) == 0 {
            return Reply::dropped_after(&body, body.len() / 2);
        }
        Reply::ok(body)
    }));
    let dir = scratch("drop");
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    r.unwrap();
    assert_eq!(output(&dir), gear1_expected(5));
    assert!(log.contains("Retrying fragment (1/1)"), "{log}");
    assert!(!log.contains("ERROR:"));
}

#[test]
fn test_resume_continues_at_the_first_unfinished_fragment() {
    let playlist = gear1(6);
    let healthy = Arc::new(AtomicBool::new(false));
    let hl = Arc::clone(&healthy);
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/pl.m3u8" {
            return Reply::ok(playlist.clone().into_bytes());
        }
        let body = seg_body(&req.path);
        if req.path == "/fileSequence3.ts" && !hl.load(Ordering::SeqCst) {
            return Reply::dropped_after(&body, 10);
        }
        Reply::ok(body)
    }));
    let dir = scratch("resume");
    let info = hls_info(&srv.url("/pl.m3u8"));
    let (r, _) = run(&info, &config(&dir, true));
    assert!(
        matches!(r, Err(Error::Download(ref m)) if m.starts_with("unable to download video data")),
        "{r:?}"
    );
    assert!(dir.join(format!("{OUT}.part")).exists());
    assert!(dir.join(format!("{OUT}.part.frag")).exists());
    assert!(!dir.join(OUT).exists());
    let seen_before = srv.requests().len();
    healthy.store(true, Ordering::SeqCst);
    let (r, _) = run(&info, &config(&dir, true));
    r.unwrap();
    assert_eq!(output(&dir), gear1_expected(6));
    let later: Vec<String> = srv.paths().split_off(seen_before);
    assert!(
        later.iter().all(|p| ![
            "/fileSequence0.ts",
            "/fileSequence1.ts",
            "/fileSequence2.ts"
        ]
        .contains(&p.as_str())),
        "finished fragments were fetched again: {later:?}"
    );
    assert!(!dir.join(format!("{OUT}.part.frag")).exists());
}

#[test]
fn test_a_stale_fragment_state_for_another_playlist_is_ignored() {
    let srv = simple_server(gear1(4));
    let dir = scratch("stale");
    std::fs::write(
        dir.join(format!("{OUT}.part")),
        b"leftovers from another download",
    )
    .unwrap();
    std::fs::write(dir.join(format!("{OUT}.part.frag")), "1 4 2 31\n").unwrap();
    run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap();
    assert_eq!(output(&dir), gear1_expected(4));
}

fn missing_segment_server(missing: &'static str) -> Server {
    let playlist = gear1(5);
    Server::start(Box::new(move |req| match req.path.as_str() {
        "/pl.m3u8" => Reply::ok(playlist.clone().into_bytes()),
        p if p == missing => Reply::not_found(),
        p => Reply::ok(seg_body(p)),
    }))
}

fn third_segment_server(status: u16, recover: bool) -> Server {
    let playlist = gear1(5);
    let failed = AtomicBool::new(false);
    Server::start(Box::new(move |req| match req.path.as_str() {
        "/pl.m3u8" => Reply::ok(playlist.clone().into_bytes()),
        "/fileSequence2.ts" if !recover || !failed.swap(true, Ordering::SeqCst) => {
            Reply::status(status)
        }
        p => Reply::ok(seg_body(p)),
    }))
}

#[test]
fn test_a_temporary_fragment_error_is_retried() {
    for status in [429, 408] {
        let srv = third_segment_server(status, true);
        let dir = scratch(&format!("fragment-{status}"));
        let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
        r.unwrap();
        assert_eq!(output(&dir), gear1_expected(5));
        assert_eq!(log.matches("Retrying fragment").count(), 1, "{log}");
    }
}

#[test]
fn test_fragment_retry_delay() {
    use telluride::download::fragments::retry_delay;

    let delay = |header| retry_delay(Duration::from_secs(2), Some(header));
    assert_eq!(delay("3"), Duration::from_secs(3));
    assert_eq!(delay("1"), Duration::from_secs(2));
    assert_eq!(delay("3600"), Duration::from_secs(30));
    assert_eq!(delay("999999999999999999999999"), Duration::from_secs(30));
    assert_eq!(
        delay("Wed, 21 Oct 2015 07:28:00 GMT"),
        Duration::from_secs(2)
    );
}

#[test]
fn test_persistent_429_keeps_resume_state() {
    let srv = third_segment_server(429, false);
    let dir = scratch("persistent-429");
    let mut cfg = config(&dir, true);
    cfg.transfer.retries = TransferConfig::default().retries;
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &cfg);
    assert_eq!(
        r.unwrap_err().to_string(),
        "unable to download video data: HTTP Error 429: Too Many Requests (rate limited, try again later)"
    );
    assert_eq!(
        srv.paths()
            .iter()
            .filter(|p| *p == "/fileSequence2.ts")
            .count(),
        6
    );
    assert!(log.contains("Retrying fragment (5/5)..."), "{log}");
    assert!(dir.join(format!("{OUT}.part.frag")).exists());
    assert_eq!(
        std::fs::read(dir.join(format!("{OUT}.part"))).unwrap(),
        gear1_expected(2)
    );
}

#[test]
fn test_a_404_fragment_is_skipped_with_a_warning_like_yt_dlp() {
    let srv = missing_segment_server("/fileSequence2.ts");
    let dir = scratch("skip404");
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    r.unwrap();
    let expected: Vec<u8> = [0, 1, 3, 4]
        .iter()
        .flat_map(|i| seg_body(&format!("/fileSequence{i}.ts")))
        .collect();
    assert_eq!(output(&dir), expected);
    assert!(
        log.contains("WARNING: fragment 3 not found (HTTP 404), skipping it"),
        "{log}"
    );
    assert!(!log.contains("ERROR:"));
}

#[test]
fn test_a_404_fragment_fails_when_skipping_is_off() {
    let srv = missing_segment_server("/fileSequence2.ts");
    let dir = scratch("fail404");
    let (r, _) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, false));
    assert_eq!(
        r.unwrap_err().to_string(),
        "unable to download video data: HTTP Error 404: Not Found"
    );
    assert!(!dir.join(OUT).exists());
}

#[test]
fn test_a_missing_first_fragment_is_always_fatal() {
    let srv = missing_segment_server("/fileSequence0.ts");
    let dir = scratch("first404");
    let (r, _) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    assert!(r.unwrap_err().to_string().contains("HTTP Error 404"));
}

#[test]
fn test_5xx_fragments_are_retried_then_fail_after_the_budget() {
    let playlist = gear1(3);
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/pl.m3u8" {
            Reply::ok(playlist.clone().into_bytes())
        } else {
            Reply::status(503)
        }
    }));
    let dir = scratch("5xx");
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    assert!(r.unwrap_err().to_string().contains("HTTP Error 503"));
    assert!(log.contains("Retrying fragment (1/1)"));
    let frag_requests = srv
        .paths()
        .iter()
        .filter(|p| p.contains("fileSequence0"))
        .count();
    assert_eq!(frag_requests, 2, "one try plus one retry");
}

// ---- master playlists -----------------------------------------------------

#[test]
fn test_master_playlist_downloads_the_best_variant() {
    let master = fixture("formats/apple_bipbop_4x3_master.m3u8");
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/master.m3u8" {
            Reply::ok(master.clone().into_bytes())
        } else if req.path.ends_with("prog_index.m3u8") {
            let dir = req.path.trim_end_matches("prog_index.m3u8");
            Reply::ok(format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\n{dir}seg0.ts\n#EXTINF:2,\n{dir}seg1.ts\n#EXT-X-ENDLIST\n").into_bytes())
        } else {
            Reply::ok(seg_body(&req.path))
        }
    }));
    let dir = scratch("master");
    run(&hls_info(&srv.url("/master.m3u8")), &config(&dir, true))
        .0
        .unwrap();
    // gear4 has the highest bandwidth (1927833) and the best avc1 level.
    let want: Vec<u8> = ["/gear4/seg0.ts", "/gear4/seg1.ts"]
        .iter()
        .flat_map(|p| seg_body(p))
        .collect();
    assert_eq!(output(&dir), want);
}

#[test]
fn test_hls_formats_from_an_extractor_download_without_manifest_expansion() {
    // A format that already is one variant (ext mp4, media playlist URL).
    let srv = simple_server(gear1(3));
    let mut info = hls_info(&srv.url("/pl.m3u8"));
    info.formats[0].ext = "mp4".into();
    let dir = scratch("variant");
    run(&info, &config(&dir, true)).0.unwrap();
    assert_eq!(output(&dir), gear1_expected(3));
}

#[test]
fn test_the_headers_of_the_format_reach_playlist_key_and_segments() {
    let playlist = fixture("formats/oceans_aes_media.m3u8");
    let (srv, plain) = aes_server(playlist, KEY, KEY.to_vec(), seq_iv);
    let mut info = hls_info(&srv.url("/pl.m3u8"));
    info.formats[0]
        .http_headers
        .insert("Referer".into(), "https://site.example/".into());
    let dir = scratch("hdrs");
    run(&info, &config(&dir, true)).0.unwrap();
    assert_eq!(output(&dir), plain);
    assert!(srv
        .requests()
        .iter()
        .all(|r| r.headers.get("referer").map(String::as_str) == Some("https://site.example/")));
}

#[test]
fn test_mock_fetcher_hls_end_to_end_without_sockets() {
    let f = MockFetcher::new()
        .route(
            "https://h.example/pl.m3u8",
            200,
            "application/vnd.apple.mpegurl",
            gear1(2).into_bytes(),
        )
        .route(
            "https://h.example/fileSequence0.ts",
            200,
            "video/mp2t",
            b"AAAA".to_vec(),
        )
        .route(
            "https://h.example/fileSequence1.ts",
            200,
            "video/mp2t",
            b"BBBB".to_vec(),
        );
    let dir = scratch("mock");
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    let mut out = Vec::new();
    download_with(
        &ctx,
        &hls_info("https://h.example/pl.m3u8"),
        false,
        &mut out,
        &config(&dir, true),
    )
    .unwrap();
    assert_eq!(output(&dir), b"AAAABBBB");
}

// ---- real ffmpeg-made streams ----------------------------------------------

fn ffmpeg_hls(ffmpeg: &Path, dir: &Path, aes: bool) {
    let mut args: Vec<String> = [
        "-y",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc=duration=4:size=96x96:rate=10",
        "-f",
        "lavfi",
        "-i",
        "sine=duration=4",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "20",
        "-sc_threshold",
        "0",
        "-c:a",
        "aac",
        "-f",
        "hls",
        "-hls_time",
        "2",
        "-hls_list_size",
        "0",
        "-hls_playlist_type",
        "vod",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if aes {
        std::fs::write(dir.join("key.bin"), KEY).unwrap();
        let info = format!("key.bin\n{}\n", dir.join("key.bin").display());
        std::fs::write(dir.join("keyinfo.txt"), info).unwrap();
        args.extend([
            "-hls_key_info_file".into(),
            dir.join("keyinfo.txt").display().to_string(),
        ]);
    }
    args.push(dir.join("index.m3u8").display().to_string());
    assert!(Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .status()
        .unwrap()
        .success());
}

fn probe(ffmpeg: &Path, file: &Path) -> String {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn real_hls(name: &str, aes: bool) {
    let Some(ffmpeg) = find_ffmpeg() else {
        eprintln!("skipped: ffmpeg is not installed");
        return;
    };
    let site = scratch(&format!("{name}-site"));
    ffmpeg_hls(&ffmpeg, &site, aes);
    let handler: Handler = serve_dir(site);
    let srv = Server::start(handler);
    let dir = scratch(&format!("{name}-out"));
    let (r, log) = run(
        &hls_info(&srv.url("/index.m3u8")),
        // no ffmpeg given to the downloader: the remux is pure Rust
        &config(&dir, true),
    );
    r.unwrap();
    assert!(log.contains("[FixupM3u8]"), "{log}");
    let text = probe(&ffmpeg, &dir.join(OUT));
    assert!(
        text.contains("Video: h264") && text.contains("Audio: aac"),
        "{text}"
    );
    assert!(text.contains("Duration: 00:00:04"), "{text}");
    assert!(
        !ffmpeg_decode_errors(&ffmpeg, &dir.join(OUT)),
        "decoding the result failed"
    );
}

fn ffmpeg_decode_errors(ffmpeg: &Path, file: &Path) -> bool {
    let out = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    !out.status.success() || !out.stderr.is_empty()
}

#[test]
fn test_real_ts_hls_is_downloaded_and_fixed_into_a_playable_mp4() {
    real_hls("ts", false);
}

#[test]
fn test_real_aes128_hls_made_by_ffmpeg_decrypts_to_a_playable_mp4() {
    real_hls("aes", true);
}

#[test]
fn test_ts_hls_without_ffmpeg_is_still_remuxed_into_a_real_mp4() {
    let Some(ffmpeg) = find_ffmpeg() else {
        eprintln!("skipped: ffmpeg is not installed");
        return;
    };
    let site = scratch("nofx-site");
    ffmpeg_hls(&ffmpeg, &site, false);
    let srv = Server::start(serve_dir(site));
    let dir = scratch("nofx-out");
    let (r, log) = run(&hls_info(&srv.url("/index.m3u8")), &config(&dir, true));
    r.unwrap();
    assert!(!log.contains("WARNING"), "{log}");
    assert!(log.contains("[FixupM3u8]"), "{log}");
    let out = output(&dir);
    assert_eq!(&out[4..8], b"ftyp", "the file is an MP4, not MPEG-TS");
    let text = probe(&ffmpeg, &dir.join(OUT));
    assert!(
        text.contains("Video: h264") && text.contains("Audio: aac"),
        "{text}"
    );
}

// ---- playlist and fragment edge cases -----------------------------------------

fn as_variant(mut info: Info) -> Info {
    info.formats[0].ext = "mp4".into();
    info
}

#[test]
fn test_a_master_url_listed_as_an_mp4_format_still_picks_the_best_variant() {
    let master = fixture("formats/apple_bipbop_4x3_master.m3u8");
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/master.m3u8" {
            Reply::ok(master.clone().into_bytes())
        } else if req.path.ends_with("prog_index.m3u8") {
            Reply::ok(
                b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nlast.ts\n#EXT-X-ENDLIST\n".to_vec(),
            )
        } else {
            Reply::ok(seg_body(&req.path))
        }
    }));
    let dir = scratch("master-mp4");
    run(
        &as_variant(hls_info(&srv.url("/master.m3u8"))),
        &config(&dir, true),
    )
    .0
    .unwrap();
    assert!(
        srv.paths().iter().any(|p| p == "/gear4/prog_index.m3u8"),
        "{:?}",
        srv.paths()
    );
    assert_eq!(output(&dir), seg_body("/gear4/last.ts"));
}

#[test]
fn test_masters_that_loop_or_hide_streams_are_errors() {
    let looping = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000\nmaster.m3u8\n".to_string();
    let srv = Server::start(Box::new(move |_| Reply::ok(looping.clone().into_bytes())));
    let dir = scratch("loop");
    let info = as_variant(hls_info(&srv.url("/master.m3u8")));
    let msg = run(&info, &config(&dir, true)).0.unwrap_err().to_string();
    assert!(msg.contains("too many nested playlists"), "{msg}");

    let empty = Server::start(Box::new(|_| Reply::ok(b"#EXTM3U\n".to_vec())));
    let msg = run(
        &as_variant(hls_info(&empty.url("/m.m3u8"))),
        &config(&dir, true),
    )
    .0
    .unwrap_err()
    .to_string();
    assert!(
        msg.contains("lists no streams") || msg.contains("no segments"),
        "{msg}"
    );
}

#[test]
fn test_drm_and_keyless_encryption_are_refused() {
    let fairplay = gear1(2).replace(
        "#EXTINF",
        "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXTINF",
    );
    let srv = simple_server(fairplay);
    let dir = scratch("drm");
    let msg = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap_err()
        .to_string();
    assert!(msg.contains("DRM") || msg.contains("SAMPLE-AES"), "{msg}");

    // The parser rejects a keyless AES-128 tag, but plans can be built by hand.
    use telluride::download::hls::jobs_of;
    use telluride::formats::m3u8::{Key, KeyMethod, MediaPlaylist, Segment};
    let keyless = MediaPlaylist {
        segments: vec![Segment {
            url: "https://x/a.ts".into(),
            duration: 1.0,
            byte_range: None,
            sequence: 0,
            key: Some(0),
            discontinuity: false,
            init_override: None,
        }],
        keys: vec![Key {
            method: KeyMethod::Aes128,
            uri: None,
            iv: None,
            key_format: "identity".into(),
        }],
        ..MediaPlaylist::default()
    };
    assert!(jobs_of(&keyless)
        .unwrap_err()
        .to_string()
        .contains("has no URI"));
}

#[test]
fn test_map_sections_that_change_midway_are_written_where_they_apply() {
    let playlist = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"init-a.mp4\"\n#EXTINF:2,\nseg0.m4s\n#EXT-X-MAP:URI=\"init-b.mp4\"\n#EXTINF:2,\nseg1.m4s\n#EXT-X-ENDLIST\n".to_string();
    let srv = simple_server(playlist);
    let dir = scratch("maps");
    run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap();
    let want: Vec<u8> = ["/init-a.mp4", "/seg0.m4s", "/init-b.mp4", "/seg1.m4s"]
        .iter()
        .flat_map(|p| seg_body(p))
        .collect();
    assert_eq!(output(&dir), want);
}

#[test]
fn test_an_offline_network_is_a_download_error_at_the_playlist() {
    let f = MockFetcher::offline();
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    let dir = scratch("offline");
    let mut out = Vec::new();
    let e = download_with(
        &ctx,
        &hls_info("https://h.example/pl.m3u8"),
        false,
        &mut out,
        &config(&dir, true),
    )
    .unwrap_err();
    assert!(
        e.to_string()
            .starts_with("Unable to download m3u8 information:"),
        "{e}"
    );
}

#[test]
fn test_fragments_on_an_unreachable_host_fail_after_the_retry_budget() {
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = dead.local_addr().unwrap().port();
    drop(dead);
    let playlist = format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nhttp://127.0.0.1:{port}/a.ts\n#EXT-X-ENDLIST\n");
    let srv = simple_server(playlist);
    let dir = scratch("dead");
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    assert!(matches!(r, Err(Error::Download(_))));
    assert!(log.contains("Retrying fragment (1/1)"), "{log}");
}

#[test]
fn test_a_forbidden_fragment_is_fatal_and_a_short_range_is_retried() {
    let playlist = gear1(3);
    let srv = Server::start(Box::new(move |req| match req.path.as_str() {
        "/pl.m3u8" => Reply::ok(playlist.clone().into_bytes()),
        "/fileSequence1.ts" => Reply::status(403),
        p => Reply::ok(seg_body(p)),
    }));
    let dir = scratch("403");
    let msg = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true))
        .0
        .unwrap_err()
        .to_string();
    assert_eq!(
        msg,
        "unable to download video data: HTTP Error 403: Forbidden"
    );

    assert_eq!(
        srv.paths()
            .iter()
            .filter(|p| *p == "/fileSequence1.ts")
            .count(),
        1
    );

    let playlist = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\n#EXT-X-BYTERANGE:2000@0\nshort.bin\n#EXT-X-ENDLIST\n".to_string();
    let small = pattern(1_000, 2);
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/pl.m3u8" {
            Reply::ok(playlist.clone().into_bytes())
        } else {
            serve_bytes(&small, req.range.as_deref())
        }
    }));
    let dir = scratch("short");
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    assert!(r
        .unwrap_err()
        .to_string()
        .contains("incomplete fragment (1000 of 2000 bytes)"));
    assert!(log.contains("Retrying fragment"));
}

#[test]
fn test_a_transient_key_server_error_is_retried() {
    for status in [429, 408, 503] {
        check_key_retry(status);
    }
}

fn check_key_retry(status: u16) {
    let playlist = fixture("formats/oceans_aes_media.m3u8");
    let first = Arc::new(AtomicUsize::new(0));
    let f = Arc::clone(&first);
    let names: Vec<String> = playlist
        .lines()
        .filter(|l| !l.starts_with('#') && !l.contains(".key") && !l.trim().is_empty())
        .map(str::to_string)
        .collect();
    let mut cipher = std::collections::HashMap::new();
    let mut plain = Vec::new();
    for (i, n) in names.iter().enumerate() {
        let p = pattern(100 + i, i as u64);
        cipher.insert(format!("/{n}"), encrypt(&p, &KEY, &seq_iv(1 + i as u64)));
        plain.extend(p);
    }
    let srv = Server::start(Box::new(move |req| match req.path.as_str() {
        "/pl.m3u8" => Reply::ok(playlist.clone().into_bytes()),
        "/oceans.key" if f.fetch_add(1, Ordering::SeqCst) == 0 => Reply::status(status),
        "/oceans.key" => Reply::ok(KEY.to_vec()),
        p => cipher
            .get(p)
            .map_or_else(Reply::not_found, |c| Reply::ok(c.clone())),
    }));
    let dir = scratch(&format!("key-{status}"));
    let (r, log) = run(&hls_info(&srv.url("/pl.m3u8")), &config(&dir, true));
    r.unwrap();
    assert_eq!(log.matches("Retrying fragment").count(), 1, "{log}");
    assert_eq!(output(&dir), plain);
}

#[test]
fn test_an_existing_output_file_is_not_downloaded_again() {
    let srv = simple_server(gear1(2));
    let dir = scratch("again");
    let info = hls_info(&srv.url("/pl.m3u8"));
    run(&info, &config(&dir, true)).0.unwrap();
    let before = srv.requests().len();
    let (r, log) = run(&info, &config(&dir, true));
    r.unwrap();
    assert!(log.contains("has already been downloaded"), "{log}");
    assert_eq!(
        srv.requests().len(),
        before + 1,
        "only the playlist is re-read, once"
    );
}

// ---- MPEG-TS that the pure-Rust remux refuses --------------------------------

/// A one-segment playlist whose segment is the HEVC transport stream fixture.
fn hevc_server() -> Server {
    let ts = common::fixture_bytes("container/v_hevc.ts");
    Server::start(Box::new(move |req| {
        if req.path == "/index.m3u8" {
            Reply::ok(
                b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nseg0.ts\n#EXT-X-ENDLIST\n".to_vec(),
            )
        } else {
            Reply::ok(ts.clone())
        }
    }))
}

/// HEVC in MPEG-TS is outside the pure-Rust remux: the file is kept as downloaded and the
/// warning says why (there is no ffmpeg to take over).
#[test]
fn test_hevc_ts_hls_warns_and_keeps_the_raw_file() {
    let srv = hevc_server();
    let dir = scratch("hevc-nofx");
    let (r, log) = run(&hls_info(&srv.url("/index.m3u8")), &config(&dir, true));
    r.unwrap();
    assert!(
        log.contains("WARNING: the downloaded HLS file is MPEG-TS inside an .mp4 name"),
        "{log}"
    );
    assert_eq!(output(&dir)[0], 0x47);
    assert!(!dir.join(format!("{OUT}.fixup.mp4")).exists());
}

/// A transport stream that is garbage keeps its bytes and warns generically.
#[test]
fn test_unfixable_ts_keeps_the_file_with_a_warning() {
    let mut ts = vec![0u8; 188 * 4];
    for i in 0..4 {
        ts[i * 188] = 0x47;
        ts[i * 188 + 1] = 0x1F;
        ts[i * 188 + 2] = 0xFF;
        ts[i * 188 + 3] = 0x10;
    }
    let srv = Server::start(Box::new(move |req| {
        if req.path == "/index.m3u8" {
            Reply::ok(
                b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nseg0.ts\n#EXT-X-ENDLIST\n".to_vec(),
            )
        } else {
            Reply::ok(ts.clone())
        }
    }));
    let dir = scratch("junk-ts");
    let (r, log) = run(&hls_info(&srv.url("/index.m3u8")), &config(&dir, true));
    r.unwrap();
    assert!(
        log.contains("WARNING: could not fix the MPEG-TS container"),
        "{log}"
    );
    assert_eq!(output(&dir)[0], 0x47);
}
