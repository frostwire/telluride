//! The QuickJS challenge solver: limits, hostile input, the real recorded
//! YouTube player, and the on-disk answer cache.
#![cfg(feature = "js")]

mod common;
use common::fixture_bytes;
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Read;
use std::time::{Duration, Instant};
use telluride::js::{
    default_cache_dir, parse_output, ChallengeCache, ChallengeKind, ChallengeRequest, Solver,
};

fn n_request(challenges: &[&str]) -> ChallengeRequest {
    ChallengeRequest {
        kind: ChallengeKind::N,
        challenges: challenges.iter().map(ToString::to_string).collect(),
    }
}

fn sig_request(len: u32) -> ChallengeRequest {
    ChallengeRequest {
        kind: ChallengeKind::Sig,
        challenges: vec![(0..len).filter_map(char::from_u32).collect()],
    }
}

/// The outer shape of a YouTube player, which the solver insists on, with
/// `body` run as an assignment (the solver drops the player's first statement,
/// `var window=this;`, and every other top-level non-assignment expression).
fn wrap(body: &str) -> String {
    format!("var _yt_player={{}};(function(g){{var window=this;g.a=(function(){{{body}}})();}})(_yt_player);")
}

fn real_player() -> String {
    let gz = fixture_bytes("js/player_es6_b485e332.js.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_string(&mut text)
        .expect("fixture is valid gzip text");
    text
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("telluride-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

// ---- the real player -------------------------------------------------------

#[test]
fn test_js_solves_n_and_sig_challenges_of_the_recorded_player() {
    let player = real_player();
    let out = Solver::new()
        .solve(
            &player,
            &[
                n_request(&["6Qzc4YbjAkbUXXrn4", "pklMd_Z-bGzaDxUEX"]),
                sig_request(110),
            ],
        )
        .expect("the real player solves");
    assert_eq!(out.len(), 2);
    let n = out[0].as_ref().expect("n answers");
    assert_eq!(n["6Qzc4YbjAkbUXXrn4"], "k6BdrhTno6u_DQ");
    assert_eq!(n["pklMd_Z-bGzaDxUEX"], "y2ObLMzW15I33Q");
    let sig = out[1].as_ref().expect("sig answers");
    let spec: Vec<u32> = sig
        .values()
        .next()
        .unwrap()
        .chars()
        .map(u32::from)
        .collect();
    // Recorded with node + the same yt-dlp-ejs bundle: a permutation with
    // a few moved characters.
    assert_eq!(spec.len(), 109);
    assert_eq!(&spec[..9], &[1, 2, 3, 4, 5, 6, 7, 8, 29]);
    assert_eq!(spec[28], 58);
    assert_eq!(spec[39], 0);
}

#[test]
fn test_js_a_challenge_the_player_cannot_solve_is_a_per_request_error_or_passthrough() {
    let player = real_player();
    let out = Solver::new()
        .solve(&player, &[n_request(&[""]), sig_request(5)])
        .expect("the batch itself must not fail");
    assert_eq!(out.len(), 2);
}

// ---- hostile and broken players --------------------------------------------

#[test]
fn test_js_a_player_that_is_not_javascript_is_an_error() {
    let out = Solver::new().solve("this is ((( not javascript", &[n_request(&["abc"])]);
    assert!(out.is_err() || out.unwrap()[0].is_err());
}

#[test]
fn test_js_an_empty_player_is_an_error() {
    let out = Solver::new().solve("", &[n_request(&["abc"])]);
    assert!(out.is_err() || out.unwrap()[0].is_err());
}

#[test]
fn test_js_an_endless_loop_hits_the_deadline_instead_of_hanging() {
    let started = Instant::now();
    let out = Solver::new()
        .with_deadline(Duration::from_millis(400))
        .solve(&wrap("while (true) {}"), &[n_request(&["abc"])]);
    assert!(started.elapsed() < Duration::from_secs(10));
    let msg = out.expect_err("must fail").to_string();
    assert!(
        msg.contains("deadline") || msg.contains("interrupted"),
        "{msg}"
    );
}

#[test]
fn test_js_runaway_memory_is_stopped_by_the_heap_limit() {
    let out = Solver::new().with_memory_limit(24 * 1024 * 1024).solve(
        &wrap("var a = []; while (true) { a.push(new Array(100000).fill(1)); }"),
        &[n_request(&["abc"])],
    );
    assert!(out.is_err());
}

#[test]
fn test_js_runaway_recursion_is_an_error_not_a_crash() {
    let out = Solver::new().solve(&wrap("function f(){ f(); } f();"), &[n_request(&["abc"])]);
    assert!(out.is_err() || out.unwrap()[0].is_err());
}

#[test]
fn test_js_deeply_nested_syntax_does_not_overflow_the_native_stack() {
    let player = format!("var x = {}1{};", "(".repeat(20000), ")".repeat(20000));
    let out = Solver::new()
        .with_deadline(Duration::from_secs(10))
        .solve(&player, &[n_request(&["abc"])]);
    assert!(out.is_err() || out.unwrap()[0].is_err());
}

#[test]
fn test_js_no_requests_gives_no_responses() {
    let player = real_player();
    let out = Solver::new().solve(&player, &[]).expect("empty batch");
    assert!(out.is_empty());
}

// ---- reading the bundle's answer -------------------------------------------

#[test]
fn test_parse_output_reads_results_and_per_request_errors() {
    let text = json!({"type":"result","responses":[
        {"type":"result","data":{"a":"b","c":"d"}},
        {"type":"error","error":"no n function"}
    ]})
    .to_string();
    let out = parse_output(&text, 2).unwrap();
    assert_eq!(
        out[0].as_ref().unwrap(),
        &BTreeMap::from([("a".into(), "b".into()), ("c".into(), "d".into())])
    );
    assert_eq!(out[1].as_ref().unwrap_err(), "no n function");
}

#[test]
fn test_parse_output_rejects_malformed_answers() {
    for bad in [
        "",
        "not json",
        "[]",
        "{}",
        r#"{"type":"error","error":"boom"}"#,
        r#"{"type":"error"}"#,
        r#"{"type":"result","responses":[]}"#,
        r#"{"type":"result","responses":"x"}"#,
        r#"{"type":"result","responses":[{"type":"result"}]}"#,
    ] {
        let out = parse_output(bad, 1);
        assert!(out.is_err() || out.unwrap()[0].is_err(), "{bad}");
    }
}

#[test]
fn test_parse_output_ignores_non_string_answers() {
    let text = r#"{"type":"result","responses":[{"type":"result","data":{"a":1,"b":"ok"}}]}"#;
    let out = parse_output(text, 1).unwrap();
    assert_eq!(out[0].as_ref().unwrap().len(), 1);
}

// ---- the on-disk cache -----------------------------------------------------

#[test]
fn test_cache_round_trips_values_and_misses_cleanly() {
    let dir = temp_dir("roundtrip");
    let cache = ChallengeCache::at(&dir);
    assert_eq!(cache.load("n", "player1-abc"), None);
    cache.store("n", "player1-abc", &json!("answer"));
    cache.store("sigfuncs", "player1-109", &json!([1, 2, 3]));
    assert_eq!(cache.load("n", "player1-abc"), Some(json!("answer")));
    assert_eq!(
        cache.load("sigfuncs", "player1-109"),
        Some(json!([1, 2, 3]))
    );
    assert_eq!(cache.load("n", "player1-other"), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_cache_treats_a_corrupt_entry_as_a_miss_and_recovers() {
    let dir = temp_dir("corrupt");
    let cache = ChallengeCache::at(&dir);
    cache.store("n", "k", &json!("v"));
    let file = dir.join("youtube/n/k.json");
    std::fs::write(&file, b"{ truncated").unwrap();
    assert_eq!(cache.load("n", "k"), None);
    std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(cache.load("n", "k"), None);
    cache.store("n", "k", &json!("fresh"));
    assert_eq!(cache.load("n", "k"), Some(json!("fresh")));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_cache_cannot_be_steered_outside_its_directory() {
    let dir = temp_dir("traversal");
    let cache = ChallengeCache::at(&dir);
    cache.store("../escape", "../../etc/passwd", &json!(1));
    cache.store("..", "..", &json!(2));
    cache.store("", "", &json!(3));
    assert_eq!(cache.load("../escape", "../../etc/passwd"), Some(json!(1)));
    let outside = dir.parent().unwrap().join("escape");
    assert!(!outside.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_cache_disabled_stores_nothing_and_never_fails() {
    let cache = ChallengeCache::disabled();
    cache.store("n", "k", &json!("v"));
    assert_eq!(cache.load("n", "k"), None);
}

#[test]
fn test_cache_survives_an_unwritable_location() {
    let dir = temp_dir("unwritable");
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = dir.join("file");
    std::fs::write(&blocker, b"x").unwrap();
    // The cache root is a regular file, so every directory creation fails.
    let cache = ChallengeCache::at(&blocker);
    cache.store("n", "k", &json!("v"));
    assert_eq!(cache.load("n", "k"), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_cache_concurrent_writers_never_leave_a_torn_entry() {
    let dir = temp_dir("concurrent");
    let cache = ChallengeCache::at(&dir);
    let big = json!("x".repeat(200_000));
    let small = json!("y");
    std::thread::scope(|s| {
        for i in 0..8 {
            let (cache, big, small) = (cache.clone(), big.clone(), small.clone());
            s.spawn(move || {
                for _ in 0..40 {
                    cache.store("n", "k", if i % 2 == 0 { &big } else { &small });
                    if let Some(v) = cache.load("n", "k") {
                        assert!(v == big || v == small, "torn read");
                    }
                }
            });
        }
    });
    let leftovers: Vec<_> = std::fs::read_dir(dir.join("youtube/n"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_default_cache_dir_is_inside_the_os_cache_location() {
    let dir = default_cache_dir().expect("HOME is set in the test environment");
    let text = dir.to_string_lossy().to_string();
    assert!(
        text.contains("Telluride") || text.contains("telluride"),
        "{text}"
    );
    assert!(ChallengeCache::system()
        .load("n", "definitely-not-there-xyz")
        .is_none());
}

#[test]
fn test_challenge_kind_names_match_the_bundle_protocol() {
    assert_eq!(ChallengeKind::N.as_str(), "n");
    assert_eq!(ChallengeKind::Sig.as_str(), "sig");
}
