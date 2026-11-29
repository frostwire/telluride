//! Replays every crash input the fuzzers ever found, without libFuzzer, so
//! `cargo test` keeps them fixed. To add one: copy the artifact into
//! `tests/fixtures/fuzz/<target>/regression-<hash>` and (if the target is new)
//! add its replay function below.

mod common;
use std::path::PathBuf;
use telluride::url::{percent_decode, percent_encode, Url};

fn inputs(target: &str) -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fuzz")
        .join(target);
    let mut out: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

/// Same assertions as `fuzz/fuzz_targets/url_parse.rs`.
fn replay_url_parse(data: &[u8]) {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let (a, b) = s.split_once('\n').unwrap_or((s, ""));
    if let Ok(u) = Url::parse(a) {
        let again = Url::parse(&u.to_string()).expect("a printed URL must parse");
        assert_eq!(again, u);
        let _ = u.join(b);
        let _ = u.query_pairs();
    }
    assert_eq!(percent_decode(&percent_encode(s)), s);
}

/// Hosts like `:` or with NUL bytes used to parse but print unparseable URLs.
#[test]
fn test_url_parse_regressions() {
    let all = inputs("url_parse");
    assert!(!all.is_empty());
    for (name, data) in all {
        replay_url_parse(&data);
        eprintln!("replayed {name}");
    }
}

/// The minimized cases, spelled out.
#[test]
fn test_hosts_with_delimiters_or_controls_are_rejected() {
    for bad in [
        "a://::/",
        "a://:/",
        "a://\0f/",
        "http://a b/",
        "http://a\tb/",
        "http://[zz]/",
        "http://[]/",
        "http://a<b/",
        "http://a|b/",
    ] {
        assert!(Url::parse(bad).is_err(), "{bad:?}");
    }
    for good in [
        "http://a-b.c_d/",
        "http://[2001:db8::1]/",
        "http://xn--nxasmq6b.example/",
        "http://日本語.jp/",
    ] {
        assert!(Url::parse(good).is_ok(), "{good:?}");
    }
}
