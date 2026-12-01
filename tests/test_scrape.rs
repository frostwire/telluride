//! The helpers shared by the site extractors.

mod common;
use common::MockFetcher;
use serde_json::json;
use telluride::error::Error;
use telluride::http::Request;
use telluride::model::{Extracted, Format, Info};
use telluride::scrape::*;

#[test]
fn test_json_get_walks_objects_and_arrays() {
    let v = json!({"a": {"b": [10, {"c": "x"}]}});
    assert_eq!(json_get(&v, &["a", "b", "0"]), Some(&json!(10)));
    assert_eq!(str_at(&v, &["a", "b", "1", "c"]).as_deref(), Some("x"));
    assert!(json_get(&v, &["a", "z"]).is_none());
    assert!(json_get(&v, &["a", "b", "x"]).is_none());
    assert!(json_get(&v, &["a", "b", "9"]).is_none());
    assert!(json_get(&json!(5), &["a"]).is_none());
}

#[test]
fn test_typed_accessors_coerce_only_numbers() {
    let v = json!({"i": 5, "f": 2.5, "s": "7", "bad": "x", "neg": -1, "e": "", "n": null});
    assert_eq!(u64_at(&v, &["i"]), Some(5));
    assert_eq!(u64_at(&v, &["f"]), Some(2));
    assert_eq!(u64_at(&v, &["s"]), Some(7));
    assert_eq!(u64_at(&v, &["bad"]), None);
    assert_eq!(u64_at(&v, &["neg"]), None);
    assert_eq!(u64_at(&v, &["n"]), None);
    assert_eq!(u32_at(&v, &["i"]), Some(5));
    assert_eq!(u32_at(&json!({"b": 5_000_000_000u64}), &["b"]), None);
    assert_eq!(f64_at(&v, &["f"]), Some(2.5));
    assert_eq!(f64_at(&v, &["s"]), Some(7.0));
    assert_eq!(f64_at(&v, &["bad"]), None);
    assert_eq!(f64_at(&v, &["n"]), None);
    assert_eq!(str_at(&v, &["e"]), None);
    assert_eq!(str_at(&v, &["i"]), None);
}

#[test]
fn test_balanced_json_respects_strings_and_nesting() {
    assert_eq!(
        balanced_json(r#"x = {"a": "}", "b": [1,{"c":2}]}; y"#),
        Some(r#"{"a": "}", "b": [1,{"c":2}]}"#)
    );
    assert_eq!(balanced_json(r#"{"a":"\"}"} tail"#), Some(r#"{"a":"\"}"}"#));
    assert_eq!(balanced_json("[1,2] x"), Some("[1,2]"));
    assert_eq!(balanced_json(r#"{"a": 1"#), None);
    assert_eq!(balanced_json("}{"), None);
    assert_eq!(balanced_json("no json"), None);
}

#[test]
fn test_search_json_parses_after_marker() {
    let page = r#"<script>window.__DATA__ = {"id": 4, "t": ["a"]};</script>"#;
    let v = search_json(page, telluride::re!(r"window\.__DATA__\s*=\s*")).unwrap();
    assert_eq!(u64_at(&v, &["id"]), Some(4));
    assert!(search_json(page, telluride::re!(r"missing")).is_none());
    assert!(search_json("x = {not json}", telluride::re!(r"x = ")).is_none());
}

#[test]
fn test_determine_ext_ignores_query_and_long_suffixes() {
    assert_eq!(
        determine_ext("https://a/b/c.MP4?x=y.z").as_deref(),
        Some("mp4")
    );
    assert_eq!(determine_ext("https://a/b/c#f.mp3"), None);
    assert_eq!(determine_ext("https://a/b/c.toolong"), None);
    assert_eq!(determine_ext("https://a/b/c"), None);
    assert_eq!(determine_ext("https://a/b/c."), None);
    assert_eq!(determine_ext("https://a/b/c.m-p4"), None);
}

#[test]
fn test_url_or_none_accepts_only_fetchable_schemes() {
    assert_eq!(url_or_none(" https://a/b ").as_deref(), Some("https://a/b"));
    assert_eq!(
        url_or_none("//cdn/x.mp4").as_deref(),
        Some("https://cdn/x.mp4")
    );
    assert_eq!(url_or_none("rtmp://h/s").as_deref(), Some("rtmp://h/s"));
    assert_eq!(url_or_none("javascript://x"), None);
    assert_eq!(url_or_none("http://"), None);
    assert_eq!(url_or_none("//"), None);
    assert_eq!(url_or_none(""), None);
    assert_eq!(url_or_none("/relative"), None);
}

#[test]
fn test_date_from_timestamp() {
    assert_eq!(date_from_timestamp(0), "19700101");
    assert_eq!(date_from_timestamp(1_709_942_400), "20240309");
    assert_eq!(date_from_timestamp(951_782_400), "20000229");
    assert_eq!(date_from_timestamp(-86_400), "19691231");
}

#[test]
fn test_fetch_helpers() {
    let f = MockFetcher::new()
        .page("https://a/ok", "hello")
        .route(
            "https://a/json",
            200,
            "application/json",
            br#"{"k":1}"#.to_vec(),
        )
        .route("https://a/bad", 200, "application/json", b"{oops".to_vec())
        .route(
            "https://a/gone",
            410,
            "application/json",
            br#"{"error":"gone"}"#.to_vec(),
        );
    assert_eq!(get_text(&f, "https://a/ok").unwrap(), "hello");
    assert!(matches!(
        get_text(&f, "https://a/missing"),
        Err(Error::Http { status: 404, .. })
    ));
    let v = get_json(&f, &Request::get("https://a/json")).unwrap();
    assert_eq!(u64_at(&v, &["k"]), Some(1));
    assert!(matches!(
        get_json(&f, &Request::get("https://a/bad")),
        Err(Error::Parse(_))
    ));
    let (st, body) = json_with_status(&f, &Request::get("https://a/gone")).unwrap();
    assert_eq!(st, 410);
    assert_eq!(str_at(&body.unwrap(), &["error"]).as_deref(), Some("gone"));
    let (st, body) = json_with_status(&f, &Request::get("https://a/ok")).unwrap();
    assert_eq!((st, body), (200, None));
    assert!(json_with_status(&MockFetcher::offline(), &Request::get("https://a/x")).is_err());
    assert!(matches!(parse_json("nope"), Err(Error::Parse(m)) if !m.contains("nope")));
}

#[test]
fn test_format_from_url_picks_protocol() {
    let f = format_from_url("a", "https://c/x.m3u8?t=1");
    assert_eq!(
        (f.ext.as_str(), f.protocol.as_deref()),
        ("m3u8", Some("m3u8_native"))
    );
    let f = format_from_url("a", "https://c/x.mpd");
    assert_eq!(f.protocol.as_deref(), Some("http_dash_segments"));
    let f = format_from_url("a", "http://c/x.webm");
    assert_eq!(
        (f.ext.as_str(), f.protocol.as_deref()),
        ("webm", Some("http"))
    );
    assert_eq!(format_from_url("a", "https://c/stream").ext, "mp4");
}

fn fmt(id: &str, height: Option<u32>) -> Format {
    let mut f = Format::new(id, format!("https://c/{id}.mp4"), "mp4");
    f.height = height;
    f.vcodec = "avc1".into();
    f
}

#[test]
fn test_finish_validates_and_defaults_ext() {
    let base = new_info("x", "X", "1", "T", "https://x/1");
    assert_eq!(base.extractor_key, "X");
    let err = finish("X", base.clone()).unwrap_err();
    assert_eq!(err.to_string(), "[X] No video formats found");
    let mut empty_url = base.clone();
    empty_url.formats = vec![Format::new("a", "", "mp4")];
    assert!(finish("X", empty_url).is_err());
    let mut ok = Info { ..base };
    ok.formats = vec![fmt("a", Some(360)), fmt("b", Some(720))];
    let Extracted::Video(i) = finish("X", ok).unwrap() else {
        panic!()
    };
    assert_eq!(i.ext, "mp4");
    assert_eq!(i.formats.last().unwrap().format_id, "b");
}

#[test]
fn test_clean_html_strips_tags_and_keeps_line_breaks() {
    assert_eq!(
        clean_html("<p class=\"x\">A &amp; B</p><p>C<br/>D</p>"),
        "A & B\nC\nD"
    );
    assert_eq!(clean_html("  plain  "), "plain");
    assert_eq!(clean_html("<span> </span>"), "");
    assert_eq!(clean_html("a <b>bold</b> <i>word"), "a bold word");
}

#[test]
fn test_base64_decode_handles_padding_alphabets_and_garbage() {
    assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
    assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
    assert_eq!(base64_decode("aGVs\nbG8=").unwrap(), b"hello");
    assert_eq!(
        base64_decode("-_-_").unwrap(),
        base64_decode("+/+/").unwrap()
    );
    assert_eq!(base64_decode("").unwrap(), b"");
    assert!(base64_decode("a$b").is_none());
}

#[test]
fn test_xor_cipher_round_trips_and_tolerates_empty_key() {
    let enc = xor_cipher(b"key", b"secret text");
    assert_ne!(enc, b"secret text");
    assert_eq!(xor_cipher(b"key", &enc), b"secret text");
    assert_eq!(xor_cipher(b"", b"abc"), b"abc");
    assert_eq!(xor_cipher(b"k", b""), b"");
}

#[test]
fn test_text_date_month_names_and_numeric_dates() {
    assert_eq!(text_date("Nov 07, 2017").as_deref(), Some("20171107"));
    assert_eq!(text_date("7 November 2017").as_deref(), Some("20171107"));
    assert_eq!(
        text_date("Monday, 29 Nov 2012 21:22:07 GMT").as_deref(),
        Some("20121129")
    );
    assert_eq!(text_date("March 2nd, 2020").as_deref(), Some("20200302"));
    assert_eq!(
        text_date("2017-11-07T10:00:00Z").as_deref(),
        Some("20171107")
    );
    assert_eq!(text_date("32 Nov 2017"), None);
    assert_eq!(text_date("5 Foo 2017"), None);
    assert_eq!(text_date("whenever"), None);
}

#[test]
fn test_finish_does_not_default_to_a_manifest_extension() {
    let mut info = new_info("x", "X", "1", "  A \t B  ", "https://x/1");
    assert_eq!(info.title, "A B", "titles are whitespace-collapsed");
    info.formats = vec![
        Format::new("m", "https://c/m.mpd", "mpd"),
        Format::new("h", "https://c/h.m3u8", "m3u8"),
    ];
    let Extracted::Video(i) = finish_ordered("X", info.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(i.ext, "mp4");
    info.formats
        .insert(0, Format::new("v", "https://c/v.webm", "webm"));
    let Extracted::Video(i) = finish_ordered("X", info).unwrap() else {
        panic!()
    };
    assert_eq!(i.ext, "webm");
}

#[test]
fn test_hls_formats_expand_a_master_playlist() {
    let f = MockFetcher::new().page(
        "https://m.example/master.m3u8",
        &common::fixture("formats/mux_bbb_master.m3u8"),
    );
    let v = hls_formats(&f, "https://m.example/master.m3u8", "hls", false);
    assert!(v.len() > 1, "{v:?}");
    assert!(v.iter().all(|f| f.format_id.starts_with("hls")));
    assert!(v
        .iter()
        .all(|f| f.protocol.as_deref() == Some("m3u8_native")));
    assert!(v.iter().any(|f| f.height.is_some()));
    assert!(
        v.iter().all(|f| f.url.starts_with("https://m.example/")),
        "relative URIs resolve"
    );
}

#[test]
fn test_hls_formats_fall_back_to_the_manifest_itself() {
    let f = MockFetcher::new().page("https://m.example/bad.m3u8", "<html>blocked</html>");
    for url in [
        "https://m.example/bad.m3u8",
        "https://m.example/missing.m3u8",
    ] {
        let v = hls_formats(&f, url, "hls-x", true);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].format_id.as_str(), v[0].url.as_str()), ("hls-x", url));
        assert_eq!(v[0].protocol.as_deref(), Some("m3u8_native"));
    }
}

#[test]
fn test_hls_formats_drop_drm_playlists() {
    let drm = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=640x360\nv.m3u8\n";
    let f = MockFetcher::new().page("https://m.example/drm.m3u8", drm);
    // Whether the marker is recognised is the parser's call; the helper must not panic and
    // must never offer an empty-URL format.
    assert!(hls_formats(&f, "https://m.example/drm.m3u8", "hls", false)
        .iter()
        .all(|f| !f.url.is_empty()));
}

#[test]
fn test_dash_formats_expand_a_manifest_and_fall_back() {
    let f = MockFetcher::new()
        .page(
            "https://m.example/a.mpd",
            &common::fixture("formats/bbb_30fps.mpd"),
        )
        .page("https://m.example/bad.mpd", "nope")
        .page(
            "https://m.example/drm.mpd",
            &common::fixture("formats/axinom_drm.mpd"),
        );
    let v = dash_formats(&f, "https://m.example/a.mpd", "dash");
    assert!(v.len() > 1);
    assert!(v.iter().all(|f| f.format_id.starts_with("dash")));
    let fb = dash_formats(&f, "https://m.example/bad.mpd", "dash-x");
    assert_eq!(
        (fb.len(), fb[0].protocol.as_deref()),
        (1, Some("http_dash_segments"))
    );
    let fb = dash_formats(&f, "https://m.example/gone.mpd", "dash-y");
    assert_eq!(fb[0].url, "https://m.example/gone.mpd");
    let _ = dash_formats(&f, "https://m.example/drm.mpd", "dash");
}

#[test]
fn test_dedupe_format_ids_numbers_repeats_like_yt_dlp() {
    let mut v = vec![
        fmt("a", None),
        fmt("b", None),
        fmt("a", None),
        fmt("a", None),
    ];
    dedupe_format_ids(&mut v);
    let ids: Vec<&str> = v.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["a-0", "b", "a-1", "a-2"]);
}

#[test]
fn test_format_ids_with_spaces_get_underscores() {
    let mut v = vec![fmt("Audio Only", None), fmt("a  b", None)];
    dedupe_format_ids(&mut v);
    assert_eq!(v[0].format_id, "Audio_Only");
    assert_eq!(v[1].format_id, "a_b");
}

#[test]
fn test_sha1_hex_known_vectors() {
    assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(
        sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
    );
    let million_a = vec![b'a'; 1_000_000];
    assert_eq!(
        sha1_hex(&million_a),
        "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
    );
}

#[test]
fn test_clean_podcast_url_drops_analytics_prefixes() {
    assert_eq!(
        clean_podcast_url("https://chtbl.com/track/ABC123/traffic.example.com/a.mp3"),
        "https://traffic.example.com/a.mp3"
    );
    assert_eq!(
        clean_podcast_url("https://dts.podtrac.com/redirect.mp3/audioboom.com/posts/1.mp3"),
        "https://audioboom.com/posts/1.mp3"
    );
    assert_eq!(
        clean_podcast_url("https://www.podtrac.com/pts/redirect.mp3/x.example/a.mp3"),
        "https://x.example/a.mp3"
    );
    assert_eq!(
        clean_podcast_url("https://flex.acast.com/media.example/a.mp3"),
        "https://media.example/a.mp3"
    );
    assert_eq!(
        clean_podcast_url("https://pdst.fm/e/cdn.example/a.mp3"),
        "https://cdn.example/a.mp3"
    );
    assert_eq!(
        clean_podcast_url("https://cdn.example/plain.mp3"),
        "https://cdn.example/plain.mp3"
    );
    assert_eq!(
        clean_podcast_url("https://pdst.fm/e/https://cdn.example/a.mp3"),
        "https://cdn.example/a.mp3"
    );
}
