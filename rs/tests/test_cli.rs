//! `telluride::cli`: the four flags and the URL.

use telluride::cli::{parse, Args, HELP};

/// No arguments: everything off, no URL.
#[test]
fn test_no_arguments() {
    assert_eq!(parse::<_, &str>([]), Args::default());
}

/// Each long flag and its short form.
#[test]
fn test_long_and_short_flags() {
    assert!(parse(["--audio-only", "u"]).audio_only);
    assert!(parse(["-a", "u"]).audio_only);
    assert!(parse(["--meta-only", "u"]).meta_only);
    assert!(parse(["-m", "u"]).meta_only);
    assert!(parse(["--playlist", "u"]).playlist);
    assert!(parse(["-p", "u"]).playlist);
    assert!(parse(["-h"]).help);
    assert!(parse(["--help"]).help);
}

/// FrostWire passes the URL last, but position must not matter.
#[test]
fn test_url_position_does_not_matter() {
    assert_eq!(
        parse(["-m", "https://a/"]).page_url.as_deref(),
        Some("https://a/")
    );
    assert_eq!(
        parse(["https://a/", "-m"]).page_url.as_deref(),
        Some("https://a/")
    );
}

/// Short flags can be combined like argparse allows.
#[test]
fn test_combined_short_flags() {
    let a = parse(["-am", "u"]);
    assert!(a.audio_only && a.meta_only && !a.playlist);
}

/// Unknown options are ignored (parse_known_args), the first positional wins.
#[test]
fn test_unknown_options_ignored_and_first_positional_wins() {
    let a = parse(["--format=best", "-x", "first", "second"]);
    assert_eq!(a.page_url.as_deref(), Some("first"));
    assert!(!a.audio_only && !a.meta_only);
}

/// After `--` everything is a positional, even something that looks like a flag.
#[test]
fn test_double_dash_makes_positionals() {
    assert_eq!(parse(["--", "-m"]).page_url.as_deref(), Some("-m"));
}

/// The help text documents every flag.
#[test]
fn test_help_lists_all_flags() {
    for f in [
        "--audio-only",
        "--meta-only",
        "--playlist",
        "-a",
        "-m",
        "-p",
        "page_url",
    ] {
        assert!(HELP.contains(f), "help misses {f}");
    }
}

/// TLS verification stays on unless the flag is given.
#[test]
fn test_no_check_certificate_is_opt_in() {
    assert!(!parse(["u"]).no_check_certificate);
    let a = parse(["--no-check-certificate", "https://x/"]);
    assert!(a.no_check_certificate);
    assert_eq!(a.page_url.as_deref(), Some("https://x/"));
    assert!(HELP.contains("--no-check-certificate"));
}
