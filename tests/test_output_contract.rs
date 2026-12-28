//! Pins the JSON keys and text lines FrostWire's `TellurideParser`,
//! `TellurideJSONResult`, `TellurideJSONPlaylist` and `TellurideBuild` read.
//! If one of these fails, FrostWire breaks: change FrostWire in the same series.

mod common;
use common::{fixture, MockFetcher};
use serde_json::Value;
use telluride::app::{clean_entries, run, welcome, year_of, BUILD};
use telluride::model::{Entry, Format, Info};

fn run_capture(argv: &[&str], fetcher: &MockFetcher) -> (i32, String) {
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    let code = run(&argv, fetcher, &mut out);
    (code, String::from_utf8(out).unwrap())
}

/// FrostWire cuts the JSON at the first `{` of stdout: the banner must not
/// contain one, and must carry `Build N` on a line of its own.
#[test]
fn test_banner_has_build_and_no_brace() {
    let mut out = Vec::new();
    welcome(&mut out, 2026, "/tmp").unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains('{'));
    let re = regex::Regex::new(r"Build\s+(\d+)").unwrap();
    assert_eq!(
        re.captures(&text).unwrap()[1].parse::<u32>().unwrap(),
        BUILD
    );
    assert!(text.contains("Copyright 2020-2026 FrostWire LLC"));
}

/// The Cargo version's major number is the build number.
#[test]
fn test_build_matches_cargo_major_version() {
    assert_eq!(
        env!("CARGO_PKG_VERSION_MAJOR").parse::<u32>().unwrap(),
        BUILD
    );
}

/// The civil year computation (used for the copyright line).
#[test]
fn test_year_of() {
    assert_eq!(year_of(0), 1970);
    assert_eq!(year_of(951_782_400), 2000); // 2000-02-29
    assert_eq!(year_of(1_767_225_599), 2025); // 2025-12-31T23:59:59Z
    assert_eq!(year_of(1_767_225_600), 2026); // 2026-01-01T00:00:00Z
}

/// Every key TellurideJSONResult / TellurideJSONMediaFormat reads is present.
#[test]
fn test_meta_json_has_all_keys_frostwire_reads() {
    let f = MockFetcher::new()
        .page(
            "https://site.example.com/w",
            &fixture("generic/og_video.html"),
        )
        .route(
            "https://cdn.example.com/v/sunset.mp4",
            206,
            "video/mp4",
            vec![0],
        );
    let (code, text) = run_capture(&["-m", "https://site.example.com/w"], &f);
    assert_eq!(code, 0, "{text}");
    let json: Value = serde_json::from_str(&text[text.find('{').unwrap()..]).unwrap();
    for k in [
        "id",
        "ext",
        "title",
        "extractor",
        "webpage_url",
        "upload_date",
        "thumbnail",
        "formats",
    ] {
        assert!(json.get(k).is_some(), "missing top-level key {k}");
    }
    let fmt = &json["formats"][0];
    for k in ["format_id", "url", "ext", "acodec", "vcodec"] {
        assert!(fmt.get(k).is_some(), "missing format key {k}");
    }
    // yt-dlp prints `null` for a codec it does not know (a direct media link,
    // Archive.org, ...); FrostWire's noCodec() treats null like "none", so a
    // format with two unknown codecs is not offered. Same as Python.
    assert!(fmt["acodec"].is_null() && fmt["vcodec"].is_null(), "{fmt}");
    // And, as in yt-dlp, every format carries std_headers (User-Agent, ...):
    // FrostWire copies them per format onto its media requests.
    for k in ["User-Agent", "Accept", "Accept-Language", "Sec-Fetch-Mode"] {
        assert!(
            fmt["http_headers"].get(k).is_some(),
            "format lacks header {k}"
        );
    }
}

/// Found by running FrostWire's `TellurideSearchPerformer.getValidResults`
/// on Streamable and Archive.org output of both binaries: unknown codecs must
/// serialize as `null`, known ones and "none" as strings, and `null` reads back.
#[test]
fn test_unknown_codecs_serialize_as_null_like_yt_dlp() {
    let mut f = Format::new("a", "https://x/a.mp4", "mp4");
    let v = serde_json::to_value(&f).unwrap();
    assert!(v["acodec"].is_null() && v["vcodec"].is_null());
    f.vcodec = "h264".into();
    f.acodec = "none".into();
    let v = serde_json::to_value(&f).unwrap();
    assert_eq!(
        (&v["vcodec"], &v["acodec"]),
        (&Value::from("h264"), &Value::from("none"))
    );
    let back: Format =
        serde_json::from_value(serde_json::to_value(Format::new("a", "u", "mp4")).unwrap())
            .unwrap();
    assert_eq!(
        (back.acodec.as_str(), back.vcodec.as_str()),
        ("unknown", "unknown")
    );
}

/// Every format gets std_headers, then the page's headers, then its own, with
/// later ones winning case-insensitively (yt-dlp `_calc_headers`).
#[test]
fn test_every_format_carries_merged_http_headers() {
    use telluride::app::with_format_headers;
    let mut info = Info::default();
    info.http_headers
        .insert("referer".into(), "https://page/".into());
    info.http_headers
        .insert("user-agent".into(), "PageUA".into());
    let mut a = Format::new("a", "https://x/a.mp4", "mp4");
    a.http_headers
        .insert("Referer".into(), "https://own/".into());
    info.formats = vec![a, Format::new("b", "https://x/b.mp4", "mp4")];
    let out = with_format_headers(info);
    let (a, b) = (&out.formats[0].http_headers, &out.formats[1].http_headers);
    assert_eq!(a["Referer"], "https://own/");
    assert_eq!(b["referer"], "https://page/");
    assert_eq!(b["user-agent"], "PageUA");
    assert!(
        !b.contains_key("User-Agent"),
        "case-insensitive override left a duplicate"
    );
    assert_eq!(a["Sec-Fetch-Mode"], "navigate");
    assert_eq!(a.len(), 5, "{a:?}");
}

/// Codec absence is the string "none", which FrostWire's noCodec() tests.
#[test]
fn test_missing_codec_is_the_string_none() {
    let mut fmt = Format::new("a", "https://x/a.m4a", "m4a");
    fmt.vcodec = "none".into();
    let v = serde_json::to_value(&fmt).unwrap();
    assert_eq!(v["vcodec"], "none");
    assert!(!fmt.has_video() && fmt.has_audio());
}

/// Unknown sizes are omitted, not null-with-zero; FrostWire's `long` stays 0.
#[test]
fn test_optional_fields_are_omitted_when_unknown() {
    let v = serde_json::to_value(Format::new("a", "https://x/a.mp4", "mp4")).unwrap();
    for k in [
        "filesize",
        "height",
        "width",
        "http_headers",
        "tbr",
        "http_chunk_size",
    ] {
        assert!(v.get(k).is_none(), "{k} should be omitted");
    }
    let mut known = Format::new("a", "https://x/a.mp4", "mp4");
    known.filesize = Some(1234);
    known.http_headers.insert("User-Agent".into(), "UA".into());
    known.http_chunk_size = Some(10_485_760);
    let v = serde_json::to_value(&known).unwrap();
    assert_eq!(v["http_chunk_size"], 10_485_760);
    assert_eq!(v["filesize"], 1234);
    assert_eq!(v["http_headers"]["User-Agent"], "UA");
}

/// Failures print one `ERROR:` line (TellurideParser.onError) and exit 1.
#[test]
fn test_error_line_and_exit_code() {
    let (code, text) = run_capture(&["-m", "https://example.com/missing"], &MockFetcher::new());
    assert_eq!(code, 1);
    let errors: Vec<&str> = text.lines().filter(|l| l.contains("ERROR:")).collect();
    assert_eq!(errors.len(), 1, "{text}");
    assert!(errors[0].starts_with("ERROR: HTTP Error 404"));
}

/// No URL: the same prompt as telluride.py and a non-zero exit.
#[test]
fn test_missing_url_message() {
    let (code, text) = run_capture(&[], &MockFetcher::new());
    assert_ne!(code, 0);
    assert!(text.contains("Please pass a video page URL or \"--help\" for instructions"));
    assert_eq!(text.matches(SUPPORT).count(), 1, "{text}");
}

/// The reminder shown with the help and when no URL is given, never next to JSON.
const SUPPORT: &str = "Support development: https://www.frostwire.com/give\n";

/// `--help` prints usage and succeeds.
#[test]
fn test_help_exits_zero() {
    let (code, text) = run_capture(&["--help"], &MockFetcher::new());
    assert_eq!(code, 0);
    assert!(text.contains("usage: telluride"));
    assert!(text.ends_with(SUPPORT), "{text}");
}

/// `-p` on a single video yields a one-entry playlist in the documented shape.
#[test]
fn test_playlist_of_a_single_video_page() {
    let f = MockFetcher::new().page(
        "https://site.example.com/w",
        &fixture("generic/og_video.html"),
    );
    let (code, text) = run_capture(&["-p", "https://site.example.com/w"], &f);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("Support development"), "{text}");
    let json: Value = serde_json::from_str(&text[text.find('{').unwrap()..]).unwrap();
    assert_eq!(json["type"], "playlist");
    for k in ["title", "extractor", "entries"] {
        assert!(json.get(k).is_some(), "missing {k}");
    }
    let e = &json["entries"][0];
    for k in ["id", "title", "url", "webpage_url"] {
        assert!(e.get(k).is_some(), "missing entry key {k}");
    }
}

/// Playlist cleaning: tab pseudo-entries and empty rows dropped, description cut
/// to 200 chars, list capped.
#[test]
fn test_clean_entries_rules() {
    let long = "x".repeat(500);
    let raw = vec![
        Entry {
            id: "videos".into(),
            url: "u".into(),
            ..Entry::default()
        },
        Entry {
            id: "".into(),
            url: "".into(),
            ..Entry::default()
        },
        Entry {
            id: "a".into(),
            url: "https://v/a".into(),
            description: Some(long),
            ..Entry::default()
        },
        Entry {
            id: "b".into(),
            url: "https://v/b".into(),
            description: Some(String::new()),
            ..Entry::default()
        },
        Entry {
            id: "c".into(),
            url: "https://v/c".into(),
            ..Entry::default()
        },
    ];
    let cleaned = clean_entries(raw, 2);
    assert_eq!(cleaned.len(), 2);
    assert_eq!(cleaned[0].id, "a");
    assert_eq!(
        cleaned[0].description.as_ref().unwrap().chars().count(),
        200
    );
    assert_eq!(cleaned[0].webpage_url, "https://v/a");
    assert_eq!(cleaned[1].description, None);
}

/// An `Info` survives a JSON round trip unchanged.
#[test]
fn test_info_json_roundtrip() {
    let info = Info {
        id: "1".into(),
        title: "t".into(),
        ext: "mp4".into(),
        formats: vec![Format::new("f", "https://x/y.mp4", "mp4")],
        ..Info::default()
    };
    let back: Info = serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
    assert_eq!(info, back);
}
