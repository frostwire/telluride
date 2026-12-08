//! Small readers and edge cases: JSON helpers, dates, page scraping and
//! player response parsing. Includes inputs shaped like fuzzer finds.

mod common;
mod youtube_support;

use common::fixture;
use serde_json::{json, Value};
use telluride::extractor::youtube::challenges::Cache;
use telluride::extractor::youtube::extract_video;
use telluride::extractor::youtube::jv::{
    as_f64, as_u64, iso_to_utc_date, parse_count, str_at, text, text_at, u64_at,
};
use telluride::extractor::youtube::page::{
    absolute_youtube_url, initial_data, json_at, parse_watch_page,
};
use telluride::extractor::youtube::player::{
    is_age_gated, is_live_now, parse_player_response, playability_error, reasons, status,
};
use youtube_support::RouteFetcher;

#[test]
fn test_json_number_readers_accept_numbers_and_numeric_strings() {
    assert_eq!(as_u64(&json!(5)), Some(5));
    assert_eq!(as_u64(&json!("449771505")), Some(449_771_505));
    assert_eq!(as_u64(&json!(" 7 ")), Some(7));
    assert_eq!(as_u64(&json!(2.9)), Some(2));
    assert_eq!(as_u64(&json!(-1)), None);
    assert_eq!(as_u64(&json!(-1.5)), None);
    assert_eq!(as_u64(&json!("x")), None);
    assert_eq!(as_u64(&json!(null)), None);
    assert_eq!(as_f64(&json!("1.5")), Some(1.5));
    assert_eq!(as_f64(&json!(2)), Some(2.0));
    assert_eq!(as_f64(&json!("NaN")), None);
    assert_eq!(as_f64(&json!([])), None);
    let v = json!({"a": {"b": ["x", "12"]}});
    assert_eq!(str_at(&v, "/a/b/0"), Some("x"));
    assert_eq!(u64_at(&v, "/a/b/1"), Some(12));
    assert_eq!(str_at(&v, "/a/zzz"), None);
}

#[test]
fn test_text_objects() {
    assert_eq!(text(&json!("plain")).as_deref(), Some("plain"));
    assert_eq!(text(&json!({"simpleText": "s"})).as_deref(), Some("s"));
    assert_eq!(
        text(&json!({"runs": [{"text": "a"}, {"text": "b"}, {"x": 1}]})).as_deref(),
        Some("ab")
    );
    assert_eq!(text(&json!({"runs": []})), None);
    assert_eq!(text(&json!({"runs": "x"})), None);
    assert_eq!(text(&json!(5)), None);
    assert_eq!(
        text_at(&json!({"t": {"simpleText": "z"}}), "/t").as_deref(),
        Some("z")
    );
}

#[test]
fn test_view_counts_as_youtube_prints_them() {
    for (input, want) in [
        ("449,771,505 views", Some(449_771_505)),
        ("1 view", Some(1)),
        ("No views", Some(0)),
        ("1.2M views", Some(1_200_000)),
        ("783M", Some(783_000_000)),
        ("12K views", Some(12_000)),
        ("2.5B", Some(2_500_000_000)),
        ("  42  ", Some(42)),
        ("", None),
        ("views", None),
        ("abc", None),
        ("-5", None),
    ] {
        assert_eq!(parse_count(input), want, "{input:?}");
    }
}

#[test]
fn test_iso_dates_convert_to_the_utc_calendar_date() {
    for (input, want) in [
        ("2005-04-23T20:31:52-07:00", Some("20050424")),
        ("2005-04-23T20:31:52-0700", Some("20050424")),
        ("2020-01-01T00:30:00+05:30", Some("20191231")),
        ("2020-01-01T00:30:00+05", Some("20191231")),
        ("2020-03-01T23:59:59Z", Some("20200301")),
        ("2020-03-01T12:00:00.123Z", Some("20200301")),
        ("2020-03-01T12:00:00.123456+01:00", Some("20200301")),
        ("2020-02-29", Some("20200229")),
        ("2020-02-29 10:00:00", Some("20200229")),
        ("2021-12-31T22:00:00-05:00", Some("20220101")),
        ("1969-12-31T23:00:00-02:00", Some("19700101")),
        ("2020-13-01", None),
        ("2020-00-10", None),
        ("2020-01-32", None),
        ("20200101", None),
        ("", None),
        ("garbage!!!", None),
        ("2020-01-01T25", Some("20200101")),
    ] {
        assert_eq!(iso_to_utc_date(input).as_deref(), want, "{input:?}");
    }
}

#[test]
fn test_absolute_youtube_urls_only_accept_youtube() {
    assert_eq!(
        absolute_youtube_url("/s/player/x/base.js").as_deref(),
        Some("https://www.youtube.com/s/player/x/base.js")
    );
    assert_eq!(
        absolute_youtube_url("//www.youtube.com/s/p.js").as_deref(),
        Some("https://www.youtube.com/s/p.js")
    );
    assert_eq!(
        absolute_youtube_url("https://www.youtube.com/s/p.js").as_deref(),
        Some("https://www.youtube.com/s/p.js")
    );
    for bad in [
        "https://evil.example/s/p.js",
        "http://www.youtube.com/s/p.js",
        "relative/path",
        "",
        "//evil.example/x",
    ] {
        assert_eq!(absolute_youtube_url(bad), None, "{bad}");
    }
}

#[test]
fn test_watch_page_scraping_of_the_recorded_page() {
    let p = parse_watch_page(&fixture("youtube/watch_jNQXAC9IVRw.html"));
    assert_eq!(p.sts, Some(20779));
    assert_eq!(
        p.player_url.as_deref(),
        Some("https://www.youtube.com/s/player/b485e332/player_es6.vflset/en_US/base.js")
    );
    assert!(p.visitor_data.as_deref().unwrap().starts_with("CgtL"));
    let pr = p.player_response.unwrap();
    assert_eq!(str_at(&pr, "/videoDetails/videoId"), Some("jNQXAC9IVRw"));
    assert!(pr
        .pointer("/microformat/playerMicroformatRenderer/uploadDate")
        .is_some());
}

#[test]
fn test_watch_page_scraping_tolerates_garbage_and_alternatives() {
    let empty = parse_watch_page("");
    assert!(empty.player_response.is_none() && empty.player_url.is_none() && empty.sts.is_none());
    let junk = parse_watch_page("ytcfg.set({broken json ytcfg.set(5) ytInitialPlayerResponse = [1] ytcfg.set({\"STS\":\"12345\"})");
    assert_eq!(junk.sts, Some(12345));
    assert!(junk.player_response.is_none());
    let alt = parse_watch_page(
        "<script>ytcfg.set({\"WEB_PLAYER_CONTEXT_CONFIGS\":{\"a\":{\"jsUrl\":\"/s/player/abcdef12/base.js\"}},\"INNERTUBE_CONTEXT\":{\"client\":{\"visitorData\":\"VD\"}}})</script>",
    );
    assert_eq!(
        alt.player_url.as_deref(),
        Some("https://www.youtube.com/s/player/abcdef12/base.js")
    );
    assert_eq!(alt.visitor_data.as_deref(), Some("VD"));
    let evil = parse_watch_page("ytcfg.set({\"PLAYER_JS_URL\":\"https://evil.example/p.js\"})");
    assert_eq!(evil.player_url, None, "the player must come from YouTube");
}

#[test]
fn test_json_blobs_are_cut_at_their_end() {
    assert_eq!(json_at("{\"a\":1};alert(1)"), Some(json!({"a": 1})));
    assert_eq!(
        json_at("  {\"a\":{\"b\":[1,2]}} trailing"),
        Some(json!({"a": {"b": [1, 2]}}))
    );
    assert_eq!(json_at("[1]"), None);
    assert_eq!(json_at("{\"a\":"), None);
    assert_eq!(json_at(""), None);
    let data = initial_data("<script>var ytInitialData = {\"x\":1};</script>").unwrap();
    assert_eq!(data["x"], 1);
    assert!(initial_data("window[\"ytInitialData\"] = {\"y\":2};").is_some());
    assert!(initial_data("no data here").is_none());
}

#[test]
fn test_player_response_parsing_rejects_junk_without_panicking() {
    for bad in [
        &b""[..],
        b"\xff\xfe\x00",
        b"{",
        b"[]",
        b"\"x\"",
        b"null",
        b"123",
        b"{}",
        b"{\"foo\":1}",
    ] {
        assert!(parse_player_response(bad).is_err(), "{bad:?}");
    }
    assert!(parse_player_response(b"{\"playabilityStatus\":{\"status\":\"OK\"}}").is_ok());
    assert!(parse_player_response(b"{\"videoDetails\":{}}").is_ok());
    let e = parse_player_response(br#"{"error":{"code":400,"message":"Bad"}}"#).unwrap_err();
    assert!(e.to_string().contains("Bad"));
    let deep = format!("{}1{}", "[".repeat(10_000), "]".repeat(10_000));
    assert!(parse_player_response(deep.as_bytes()).is_err());
}

#[test]
fn test_gated_community_is_the_plain_sign_in_request_only() {
    use telluride::extractor::youtube::player::is_gated_community;
    let pr = |status: &str, reason: &str| json!({"playabilityStatus": {"status": status, "reason": reason}});
    assert!(is_gated_community(&pr("LOGIN_REQUIRED", "Please sign in")));
    assert!(!is_gated_community(&pr("UNPLAYABLE", "Please sign in")));
    assert!(!is_gated_community(&pr(
        "LOGIN_REQUIRED",
        "Sign in to confirm your age"
    )));
    assert!(!is_gated_community(&pr(
        "LOGIN_REQUIRED",
        "Sign in to confirm you\u{2019}re not a bot"
    )));
    assert!(!is_gated_community(&json!({})));
}

#[test]
fn test_age_gate_and_live_detection() {
    let gated = |v: Value| is_age_gated(&v);
    assert!(gated(
        json!({"playabilityStatus": {"status": "AGE_VERIFICATION_REQUIRED"}})
    ));
    assert!(gated(
        json!({"playabilityStatus": {"status": "AGE_CHECK_REQUIRED"}})
    ));
    assert!(gated(
        json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Sign in to confirm your age"}})
    ));
    assert!(gated(
        json!({"playabilityStatus": {"reason": "This video may be inappropriate for some users."}})
    ));
    assert!(gated(
        json!({"playabilityStatus": {"desktopLegacyAgeGateReason": 1}})
    ));
    assert!(!gated(json!({"playabilityStatus": {"status": "OK"}})));
    assert!(!gated(json!({})));
    assert!(is_live_now(&json!({"videoDetails": {"isLive": true}})));
    assert!(!is_live_now(
        &json!({"videoDetails": {"isLive": true, "isPostLiveDvr": true}})
    ));
    assert!(!is_live_now(&json!({"videoDetails": {"isLive": false}})));
    assert_eq!(
        status(&json!({"playabilityStatus": {"status": "OK"}})),
        Some("OK")
    );
}

#[test]
fn test_reasons_come_from_the_error_screen_first() {
    let pr = json!({"playabilityStatus": {"status": "UNPLAYABLE", "reason": "outer",
        "errorScreen": {"playerErrorMessageRenderer": {"reason": {"simpleText": "inner"}, "subreason": {"simpleText": "<a href=\"x\">sub</a>"}}}}});
    assert_eq!(reasons(&pr), ("inner".to_string(), Some("sub".to_string())));
    let ivm = json!({"playabilityStatus": {"errorScreen": {"playerInterstitialRenderer": {"content": {"interstitialViewModel": {
        "title": {"content": "Interstitial"}, "description": {"content": "Because"}}}}}}});
    assert_eq!(
        reasons(&ivm),
        ("Interstitial".to_string(), Some("Because".to_string()))
    );
    assert_eq!(reasons(&json!({})), (String::new(), None));
}

#[test]
fn test_playability_error_with_no_responses() {
    assert_eq!(
        playability_error("ID", &[]).to_string(),
        "[youtube] ID: Failed to extract any player response"
    );
}

// ---- metadata fallbacks -------------------------------------------------------

fn minimal_player(extra: Value) -> String {
    let mut v = json!({
        "playabilityStatus": {"status": "OK"},
        "streamingData": {"formats": [{"itag": 18, "url": "https://r.googlevideo.com/videoplayback?itag=18",
            "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"", "height": 360, "width": 640}]}
    });
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    v.to_string()
}

fn two_clients(body: String) -> RouteFetcher {
    RouteFetcher::new()
        .get("/watch?v=", 200, "<html></html>")
        .post("/youtubei/v1/player", "TVHTML5", 200, body.clone())
        .post("/youtubei/v1/player", "VISIONOS", 200, body)
}

#[test]
fn test_metadata_falls_back_to_microformat_and_defaults() {
    let body = minimal_player(json!({
        "videoDetails": {"videoId": "x", "shortDescription": "", "lengthSeconds": "0"},
        "microformat": {"playerMicroformatRenderer": {
            "title": {"simpleText": "Micro title"}, "description": {"simpleText": "Micro description"},
            "lengthSeconds": "61", "publishDate": "2010-06-01", "ownerChannelName": "Owner", "viewCount": "7",
            "thumbnail": {"thumbnails": [{"url": "https://i.ytimg.com/vi/ID/maxres.jpg", "width": 1280, "height": 720},
                                          {"url": "https://i.ytimg.com/vi/ID/small.jpg", "width": 120, "height": 90}]}}}
    }));
    let info = extract_video(&two_clients(body), "jNQXAC9IVRw", &Cache::disabled()).unwrap();
    assert_eq!(info.title, "Micro title");
    assert_eq!(info.description.as_deref(), Some("Micro description"));
    assert_eq!(info.duration, Some(61));
    assert_eq!(info.upload_date.as_deref(), Some("20100601"));
    assert_eq!(info.uploader.as_deref(), Some("Owner"));
    assert_eq!(info.view_count, Some(7));
    assert_eq!(
        info.thumbnail.as_deref(),
        Some("https://i.ytimg.com/vi/ID/maxres.jpg")
    );
    assert_eq!(
        info.ext, "mp4",
        "muxed-only list falls back to the best format"
    );
}

#[test]
fn test_missing_metadata_gets_safe_defaults() {
    let info = extract_video(
        &two_clients(minimal_player(json!({}))),
        "jNQXAC9IVRw",
        &Cache::disabled(),
    )
    .unwrap();
    assert_eq!(info.title, "jNQXAC9IVRw");
    assert_eq!(
        info.thumbnail.as_deref(),
        Some("https://i.ytimg.com/vi/jNQXAC9IVRw/hqdefault.jpg")
    );
    assert_eq!(
        (
            info.duration,
            info.upload_date,
            info.description,
            info.uploader,
            info.view_count
        ),
        (None, None, None, None, None)
    );
}

#[test]
fn test_signature_timestamp_is_kept_as_the_page_declares_it() {
    // yt-dlp 129be0853 stopped cutting the STS to five digits: the longer ones (the `tcl` player
    // builds, eight digits) belong to the player the page names, and the cut was the cause of
    // "the page needs to be reloaded" answers for them.
    let p = parse_watch_page("ytcfg.set({\"STS\":20789001})");
    assert_eq!(p.sts, Some(20789001));
    assert_eq!(
        parse_watch_page("ytcfg.set({\"STS\":20789})").sts,
        Some(20789)
    );
    assert_eq!(parse_watch_page("ytcfg.set({\"STS\":123})").sts, Some(123));
    assert!(parse_watch_page("this video is made for kids").made_for_kids);
    assert!(!parse_watch_page("plain").made_for_kids);
}
