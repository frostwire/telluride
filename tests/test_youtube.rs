//! `-m` for YouTube: full extraction against recorded InnerTube answers and
//! the real recorded player, the warm cache path, graceful degradation, and
//! every typed error. No network.

mod common;
mod youtube_support;

use common::fixture;
use serde_json::json;
use telluride::error::Error;
use telluride::extractor::youtube::challenges::Cache;
use telluride::extractor::youtube::extract_video;
use telluride::http::Method;
use youtube_support::{
    full_fetcher, real_player_js, temp_cache, RouteFetcher, PLAYER_URL_FRAGMENT, VIDEO_ID,
};

fn page() -> String {
    fixture("youtube/watch_jNQXAC9IVRw.html")
}

fn player_posts(f: &RouteFetcher) -> usize {
    f.requests()
        .iter()
        .filter(|(m, u, _)| *m == Method::Post && u.contains("/youtubei/v1/player"))
        .count()
}

fn player_downloads(f: &RouteFetcher) -> usize {
    f.urls().iter().filter(|u| u.contains("/s/player/")).count()
}

fn message(e: &Error) -> String {
    e.to_string()
}

// ---- happy path --------------------------------------------------------------

#[cfg(feature = "js")]
#[test]
fn test_watch_extraction_returns_metadata_and_solved_formats() {
    let (cache, dir) = temp_cache("happy");
    let f = full_fetcher();
    let info = extract_video(&f, VIDEO_ID, &cache).expect("extracts");
    assert_eq!(info.id, VIDEO_ID);
    assert_eq!(info.title, "Me at the zoo");
    assert_eq!(info.extractor, "youtube");
    assert_eq!(info.extractor_key, "Youtube");
    assert_eq!(
        info.webpage_url,
        "https://www.youtube.com/watch?v=jNQXAC9IVRw"
    );
    assert_eq!(
        info.upload_date.as_deref(),
        Some("20050424"),
        "UTC date of 2005-04-23T20:31:52-07:00"
    );
    assert_eq!(info.duration, Some(19));
    assert_eq!(info.uploader.as_deref(), Some("jawed"));
    assert!(info.view_count.unwrap() > 400_000_000);
    assert!(info
        .description
        .as_deref()
        .unwrap()
        .contains("00:05 The cool thing"));
    assert!(info
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://i.ytimg.com/vi/jNQXAC9IVRw/"));
    assert_eq!(info.ext, "webm", "best audio-only container");
    assert!(info.http_headers.contains_key("User-Agent"));
    let ids: Vec<&str> = info.formats.iter().map(|f| f.format_id.as_str()).collect();
    for want in [
        "18", "133", "134", "139", "140", "160", "242", "251", "278", "395",
    ] {
        assert!(ids.contains(&want), "{want} missing from {ids:?}");
    }
    let f18 = info.formats.iter().find(|f| f.format_id == "18").unwrap();
    assert!(
        f18.url.contains("n=k6BdrhTno6u_DQ") || f18.url.contains("n=y2ObLMzW15I33Q"),
        "{}",
        f18.url
    );
    assert!(info
        .formats
        .iter()
        .all(|f| !f.url.contains("n=6Qzc4YbjAkbUXXrn4") && !f.url.contains("n=pklMd_Z-bGzaDxUEX")));
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "js")]
#[test]
fn test_second_run_uses_the_cache_and_downloads_no_player() {
    let (cache, dir) = temp_cache("warm");
    let first = full_fetcher();
    let a = extract_video(&first, VIDEO_ID, &cache).unwrap();
    assert_eq!(player_downloads(&first), 1);
    let second = full_fetcher();
    let t = std::time::Instant::now();
    let b = extract_video(&second, VIDEO_ID, &cache).unwrap();
    assert_eq!(player_downloads(&second), 0, "{:?}", second.urls());
    assert_eq!(a.formats, b.formats);
    assert!(t.elapsed() < std::time::Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "js")]
#[test]
fn test_cached_answers_alone_need_no_javascript_at_all() {
    let (cache, dir) = temp_cache("answers");
    extract_video(&full_fetcher(), VIDEO_ID, &cache).unwrap();
    // Lose the (large) preprocessed player but keep the solved answers.
    let _ = std::fs::remove_dir_all(dir.join("youtube/player"));
    let again = full_fetcher();
    let info = extract_video(&again, VIDEO_ID, &cache).unwrap();
    assert!(info.formats.iter().any(|f| f.format_id == "18"));
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "js")]
#[test]
fn test_a_new_video_on_the_same_player_reuses_the_preprocessed_player() {
    let (cache, dir) = temp_cache("preprocessed");
    extract_video(&full_fetcher(), VIDEO_ID, &cache).unwrap();
    // Forget the answers, keep the preprocessed player: a different video's `n`.
    let _ = std::fs::remove_dir_all(dir.join("youtube/n"));
    let f = full_fetcher();
    let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
    assert_eq!(
        player_downloads(&f),
        0,
        "the preprocessed player is on disk"
    );
    assert!(info.formats.iter().any(|f| f.format_id == "18"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_player_request_carries_client_identity_and_signature_timestamp() {
    let (cache, dir) = temp_cache("request");
    let f = full_fetcher();
    extract_video(&f, VIDEO_ID, &cache).unwrap();
    let posts: Vec<_> = f
        .requests()
        .into_iter()
        .filter(|(m, ..)| *m == Method::Post)
        .collect();
    assert_eq!(posts.len(), 2);
    for (_, url, body) in &posts {
        assert!(url.starts_with("https://www.youtube.com/youtubei/v1/player?"));
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["videoId"], VIDEO_ID);
        assert_eq!(v["contentCheckOk"], true);
        assert_eq!(
            v["playbackContext"]["contentPlaybackContext"]["signatureTimestamp"],
            20779
        );
        assert_eq!(v["context"]["client"]["hl"], "en");
    }
    let names: Vec<String> = posts
        .iter()
        .map(|(_, _, b)| {
            serde_json::from_str::<serde_json::Value>(b).unwrap()["context"]["client"]["clientName"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert!(names.contains(&"TVHTML5".to_string()) && names.contains(&"VISIONOS".to_string()));
    let _ = std::fs::remove_dir_all(dir);
}

// ---- degradation -------------------------------------------------------------

#[test]
fn test_visionos_formats_survive_when_the_tv_client_is_bot_checked() {
    let (cache, dir) = temp_cache("botcheck-tv");
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, page())
        .post(
            "/youtubei/v1/player",
            "TVHTML5",
            200,
            fixture("youtube/player_error_bot_check.json"),
        )
        .post(
            "/youtubei/v1/player",
            "VISIONOS",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        )
        .get(PLAYER_URL_FRAGMENT, 200, real_player_js());
    let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
    assert!(!info.formats.is_empty());
    assert!(info.formats.iter().all(|f| f.format_id != "18"));
    assert_eq!(info.title, "Me at the zoo");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_unsolvable_player_drops_tv_formats_but_keeps_the_rest() {
    let (cache, dir) = temp_cache("badplayer");
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, page())
        .post(
            "/youtubei/v1/player",
            "TVHTML5",
            200,
            fixture("youtube/player_tv_samsung_jNQXAC9IVRw.json"),
        )
        .post(
            "/youtubei/v1/player",
            "VISIONOS",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        )
        .get(
            "/s/player/",
            200,
            "x".repeat(2000) + "_yt_player this is not a player",
        );
    let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
    assert!(info.formats.iter().all(|f| f.format_id != "18"));
    assert!(info.formats.iter().any(|f| f.format_id == "251"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_player_download_failure_is_not_fatal() {
    let (cache, dir) = temp_cache("noplayer");
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, page())
        .post(
            "/youtubei/v1/player",
            "TVHTML5",
            200,
            fixture("youtube/player_tv_samsung_jNQXAC9IVRw.json"),
        )
        .post(
            "/youtubei/v1/player",
            "VISIONOS",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        );
    let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
    assert!(!info.formats.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "js")]
#[test]
fn test_player_variants_are_tried_when_the_first_fails() {
    let (cache, dir) = temp_cache("variants");
    // The page names the es6 build; serve garbage there but a good tv build.
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, page())
        .post(
            "/youtubei/v1/player",
            "TVHTML5",
            200,
            fixture("youtube/player_tv_samsung_jNQXAC9IVRw.json"),
        )
        .post(
            "/youtubei/v1/player",
            "VISIONOS",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        )
        .get(
            "player_es6.vflset",
            200,
            "x".repeat(2000) + "_yt_player nope",
        )
        .get("tv-player-es6", 200, real_player_js());
    let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
    assert!(
        info.formats.iter().any(|f| f.format_id == "18"),
        "the tv build solved it"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_page_without_player_response_still_extracts_from_the_clients() {
    let (cache, dir) = temp_cache("nopage");
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, "<html>consent wall</html>")
        .post(
            "/youtubei/v1/player",
            "VISIONOS",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        )
        .post(
            "/youtubei/v1/player",
            "TVHTML5",
            200,
            fixture("youtube/player_error_bot_check.json"),
        );
    let info = extract_video(&f, VIDEO_ID, &Cache::disabled()).unwrap();
    assert_eq!(info.title, "Me at the zoo");
    assert_eq!(
        info.upload_date, None,
        "microformat only comes with the web player response"
    );
    assert!(!info.formats.is_empty());
    let _ = (cache, std::fs::remove_dir_all(dir));
}

// ---- typed errors ------------------------------------------------------------

fn both_clients(body: String) -> RouteFetcher {
    RouteFetcher::new()
        .get("/watch?v=", 200, "<html></html>")
        .post("/youtubei/v1/player", "TVHTML5", 200, body.clone())
        .post("/youtubei/v1/player", "VISIONOS", 200, body)
}

fn extract_err(f: &RouteFetcher) -> Error {
    extract_video(f, VIDEO_ID, &Cache::disabled()).expect_err("must fail")
}

#[test]
fn test_bot_check_error_reads_like_yt_dlp() {
    let e = extract_err(&both_clients(fixture(
        "youtube/player_error_bot_check.json",
    )));
    let m = message(&e);
    assert_eq!(
        m,
        "[youtube] jNQXAC9IVRw: Sign in to confirm you\u{2019}re not a bot. Use --cookies-from-browser or --cookies for the authentication"
    );
    assert!(matches!(
        e,
        Error::Extractor {
            extractor: "youtube",
            ..
        }
    ));
}

#[test]
fn test_unavailable_video_error() {
    let m = message(&extract_err(&both_clients(fixture(
        "youtube/player_error_unavailable.json",
    ))));
    assert_eq!(m, "[youtube] jNQXAC9IVRw: This video is unavailable");
}

#[test]
fn test_age_restricted_error() {
    let m = message(&extract_err(&both_clients(fixture(
        "youtube/player_error_age_gate.json",
    ))));
    assert!(
        m.starts_with("[youtube] jNQXAC9IVRw: Sign in to confirm your age"),
        "{m}"
    );
    assert!(m.contains("--cookies"), "{m}");
}

fn status_body(status: &str, reason: &str, screen: serde_json::Value) -> String {
    json!({"playabilityStatus": {"status": status, "reason": reason, "errorScreen": screen}})
        .to_string()
}

#[test]
fn test_private_video_error() {
    let m = message(&extract_err(&both_clients(status_body(
        "LOGIN_REQUIRED",
        "Private video. Sign in if you've been granted access to this video.",
        json!({"playerErrorMessageRenderer": {"reason": {"simpleText": "Private video"}, "subreason": {"runs": [{"text": "Sign in if you've been granted access to this video."}]}}}),
    ))));
    assert!(m.contains("Private video"), "{m}");
    assert!(m.contains("--cookies"), "{m}");
}

#[test]
fn test_removed_video_error() {
    let m = message(&extract_err(&both_clients(status_body(
        "UNPLAYABLE",
        "This video has been removed by the uploader",
        json!(null),
    ))));
    assert_eq!(
        m,
        "[youtube] jNQXAC9IVRw: This video has been removed by the uploader"
    );
}

#[test]
fn test_members_only_error() {
    let m = message(&extract_err(&both_clients(status_body(
        "UNPLAYABLE",
        "Join this channel to get access to members-only content like this video, and other exclusive perks.",
        json!(null),
    ))));
    assert!(m.contains("members-only content"), "{m}");
}

#[test]
fn test_geo_blocked_error_names_the_restriction() {
    let m = message(&extract_err(&both_clients(status_body(
        "UNPLAYABLE",
        "Video unavailable",
        json!({"playerErrorMessageRenderer": {
            "reason": {"simpleText": "Video unavailable"},
            "subreason": {"simpleText": "The uploader has not made this video available in your country"}}}),
    ))));
    assert!(
        m.contains("The uploader has not made this video available in your country"),
        "{m}"
    );
    assert!(m.contains("VPN"), "{m}");
}

#[test]
fn test_subreason_html_is_flattened_and_appended() {
    let m = message(&extract_err(&both_clients(status_body(
        "UNPLAYABLE",
        "Video unavailable",
        json!({"playerErrorMessageRenderer": {"reason": {"simpleText": "Video unavailable"},
               "subreason": {"runs": [{"text": "This video is not available "}, {"text": "<b>anymore</b> &amp; never"}]}}}),
    ))));
    assert!(
        m.contains("Video unavailable. This video is not available anymore & never"),
        "{m}"
    );
}

#[test]
fn test_captcha_and_rate_limit_errors() {
    let m = message(&extract_err(&both_clients(status_body(
        "UNPLAYABLE",
        "Video unavailable",
        json!({"playerCaptchaViewModel": {}}),
    ))));
    assert!(m.contains("captcha"), "{m}");
    let m = message(&extract_err(&both_clients(status_body(
        "ERROR",
        "This content isn't available, try again later.",
        json!(null),
    ))));
    assert!(m.contains("rate-limited"), "{m}");
}

#[test]
fn test_live_stream_is_reported_as_unsupported() {
    let body = json!({
        "playabilityStatus": {"status": "OK"},
        "videoDetails": {"videoId": VIDEO_ID, "isLive": true, "isLiveContent": true},
        "streamingData": {"hlsManifestUrl": "https://manifest.googlevideo.com/x.m3u8"}
    })
    .to_string();
    let m = message(&extract_err(&both_clients(body)));
    assert!(
        m.contains("live stream") && m.contains("not supported"),
        "{m}"
    );
}

#[test]
fn test_finished_live_streams_with_dvr_download_normally() {
    let mut v: serde_json::Value =
        serde_json::from_str(&fixture("youtube/player_visionos_jNQXAC9IVRw.json")).unwrap();
    v["videoDetails"]["isLive"] = json!(true);
    v["videoDetails"]["isPostLiveDvr"] = json!(true);
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, "<html></html>")
        .post("/youtubei/v1/player", "VISIONOS", 200, v.to_string())
        .post("/youtubei/v1/player", "TVHTML5", 200, v.to_string());
    assert!(extract_video(&f, VIDEO_ID, &Cache::disabled()).is_ok());
}

#[test]
fn test_upcoming_live_event_error_carries_youtubes_reason() {
    let m = message(&extract_err(&both_clients(status_body(
        "LIVE_STREAM_OFFLINE",
        "This live event will begin in 3 days.",
        json!(null),
    ))));
    assert!(m.contains("This live event will begin in 3 days"), "{m}");
}

#[test]
fn test_no_reason_at_all_still_gives_a_clear_error() {
    let m = message(&extract_err(&both_clients(
        json!({"playabilityStatus": {"status": "OK"}}).to_string(),
    )));
    assert_eq!(m, "[youtube] jNQXAC9IVRw: No video formats found");
}

#[test]
fn test_api_error_object_is_reported() {
    let body = json!({"error": {"code": 400, "message": "Precondition check failed."}}).to_string();
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, "<html></html>")
        .route(
            Method::Post,
            "/youtubei/v1/player",
            None,
            400,
            body.into_bytes(),
        );
    let m = message(&extract_err(&f));
    assert!(m.contains("Precondition check failed"), "{m}");
}

#[test]
fn test_garbage_player_answers_are_errors_not_panics() {
    for body in ["", "not json", "[]", "null", "{}", "{\"x\":1}"] {
        let f = both_clients(body.to_string());
        assert!(
            extract_video(&f, VIDEO_ID, &Cache::disabled()).is_err(),
            "{body}"
        );
    }
}

#[test]
fn test_http_error_on_the_player_api_is_reported_with_its_status() {
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, "<html></html>")
        .route(
            Method::Post,
            "/youtubei/v1/player",
            None,
            503,
            b"<html>down</html>".to_vec(),
        );
    match extract_err(&f) {
        Error::Http { status, .. } => assert_eq!(status, 503),
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_network_failure_is_a_network_error() {
    let e = extract_video(&RouteFetcher::offline(), VIDEO_ID, &Cache::disabled()).unwrap_err();
    assert!(matches!(e, Error::Network(_)), "{e:?}");
}

#[test]
fn test_watch_page_404_is_an_http_error() {
    let e = extract_video(&RouteFetcher::new(), VIDEO_ID, &Cache::disabled()).unwrap_err();
    assert!(matches!(e, Error::Http { status: 404, .. }), "{e:?}");
}

#[test]
fn test_watch_page_429_falls_through_to_the_api() {
    let f = RouteFetcher::new().get("/watch?v=", 429, "slow down").post(
        "/youtubei/v1/player",
        "VISIONOS",
        200,
        fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
    );
    assert!(extract_video(&f, VIDEO_ID, &Cache::disabled()).is_ok());
    assert_eq!(player_posts(&f), 2);
}

// ---- through the registry and the CLI path ----------------------------------

#[test]
fn test_registry_picks_youtube_for_youtube_urls() {
    let url = telluride::url::Url::parse("https://youtu.be/jNQXAC9IVRw").unwrap();
    assert_eq!(telluride::extractor::find(&url).unwrap().key(), "Youtube");
    let other = telluride::url::Url::parse("https://example.com/x").unwrap();
    assert_eq!(telluride::extractor::find(&other).unwrap().key(), "Generic");
}

// ---- fallback clients --------------------------------------------------------

#[test]
fn test_made_for_kids_videos_fall_back_to_the_producer_app() {
    let kids_page = "<html>this video is made for kids</html>";
    let refused = json!({"playabilityStatus": {"status": "UNPLAYABLE", "reason": "This video is not available"}}).to_string();
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, kids_page)
        .post("/youtubei/v1/player", "TVHTML5", 200, refused.clone())
        .post("/youtubei/v1/player", "VISIONOS", 200, refused)
        .post(
            "/youtubei/v1/player",
            "IOS_PRODUCER",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        );
    let info = extract_video(&f, VIDEO_ID, &Cache::disabled()).unwrap();
    assert!(!info.formats.is_empty());
    assert_eq!(
        player_posts(&f),
        4,
        "two main clients, then ios_producer and web_embedded"
    );
}

#[test]
fn test_age_gate_tries_the_embedded_player_and_accepts_its_formats() {
    let gated = fixture("youtube/player_error_age_gate.json");
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, "<html></html>")
        .post("/youtubei/v1/player", "TVHTML5", 200, gated.clone())
        .post("/youtubei/v1/player", "VISIONOS", 200, gated)
        .post(
            "/youtubei/v1/player",
            "WEB_EMBEDDED_PLAYER",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        );
    let info = extract_video(&f, VIDEO_ID, &Cache::disabled()).unwrap();
    assert!(!info.formats.is_empty());
    assert_eq!(player_posts(&f), 3);
    let embedded = f
        .requests()
        .into_iter()
        .find(|(_, _, b)| b.contains("WEB_EMBEDDED_PLAYER"))
        .unwrap();
    assert!(
        embedded.2.contains("embedUrl"),
        "the embedded client sends a third-party embed url"
    );
}

#[test]
fn test_sign_in_request_without_age_gate_tries_the_embedded_player() {
    // yt-dlp 29fd6035d: some videos make the stream clients ask to sign in with the plain reason
    // "Please sign in" (not a bot check, not an age gate); the embedded player can still play them.
    let signin =
        json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Please sign in"}})
            .to_string();
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, "<html></html>")
        .post("/youtubei/v1/player", "TVHTML5", 200, signin.clone())
        .post("/youtubei/v1/player", "VISIONOS", 200, signin)
        .post(
            "/youtubei/v1/player",
            "WEB_EMBEDDED_PLAYER",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        );
    let info = extract_video(&f, VIDEO_ID, &Cache::disabled()).unwrap();
    assert!(!info.formats.is_empty());
    assert_eq!(
        player_posts(&f),
        3,
        "two main clients, then web_embedded only"
    );
}

#[test]
fn test_bot_check_sign_in_does_not_burn_extra_requests() {
    // "Sign in to confirm you're not a bot" is a different LOGIN_REQUIRED: the embedded player
    // does not get around it, so no extra request goes out.
    let bot = json!({"playabilityStatus": {"status": "LOGIN_REQUIRED", "reason": "Sign in to confirm you\u{2019}re not a bot"}}).to_string();
    let f = both_clients(bot);
    let _ = extract_err(&f);
    assert_eq!(player_posts(&f), 2);
}

#[test]
fn test_plain_unavailable_videos_do_not_burn_extra_requests() {
    let f = both_clients(fixture("youtube/player_error_unavailable.json"));
    let _ = extract_err(&f);
    assert_eq!(player_posts(&f), 2);
}

#[cfg(not(feature = "js"))]
#[test]
fn test_without_the_js_feature_only_challenge_free_formats_are_returned() {
    let f = full_fetcher();
    let info = extract_video(&f, VIDEO_ID, &Cache::disabled()).unwrap();
    assert!(
        info.formats.iter().all(|f| f.format_id != "18"),
        "tv_samsung URLs need the solver"
    );
    assert!(info.formats.iter().any(|f| f.format_id == "251"));
    assert_eq!(
        player_downloads(&f),
        0,
        "nothing downloads a player without a solver"
    );
}

// ---- the fast path (session cache) -------------------------------------------

#[cfg(feature = "js")]
mod fast {
    use super::*;
    use telluride::extractor::youtube::page::parse_watch_page;

    fn web_body() -> String {
        parse_watch_page(&page())
            .player_response
            .unwrap()
            .to_string()
    }

    /// Full fetcher plus the `web` client answer the fast path asks for.
    fn fetcher_with_web() -> RouteFetcher {
        full_fetcher().post(
            "/youtubei/v1/player",
            "\"clientName\":\"WEB\"",
            200,
            web_body(),
        )
    }

    fn gets(f: &RouteFetcher, needle: &str) -> usize {
        f.requests()
            .iter()
            .filter(|(m, u, _)| *m == Method::Get && u.contains(needle))
            .count()
    }

    #[test]
    fn test_second_run_skips_the_watch_page_and_matches_the_first() {
        let (cache, dir) = temp_cache("fast-match");
        let first = fetcher_with_web();
        let a = extract_video(&first, VIDEO_ID, &cache).unwrap();
        assert_eq!(gets(&first, "/watch?v="), 1);
        let second = fetcher_with_web();
        let b = extract_video(&second, VIDEO_ID, &cache).unwrap();
        assert_eq!(
            gets(&second, "/watch?v="),
            0,
            "no watch page: {:?}",
            second.urls()
        );
        assert_eq!(
            player_posts(&second),
            3,
            "tv_samsung, visionos and web in one round"
        );
        assert_eq!(player_downloads(&second), 0);
        assert_eq!(
            (a.title, a.upload_date, a.duration, a.uploader),
            (b.title, b.upload_date, b.duration, b.uploader)
        );
        assert_eq!(a.formats, b.formats);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_fast_path_sends_the_remembered_sts_and_visitor_id() {
        let (cache, dir) = temp_cache("fast-request");
        extract_video(&fetcher_with_web(), VIDEO_ID, &cache).unwrap();
        let again = fetcher_with_web();
        extract_video(&again, VIDEO_ID, &cache).unwrap();
        let posts: Vec<_> = again
            .requests()
            .into_iter()
            .filter(|(m, ..)| *m == Method::Post)
            .collect();
        assert_eq!(posts.len(), 3);
        for (_, _, body) in &posts {
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            assert_eq!(
                v["playbackContext"]["contentPlaybackContext"]["signatureTimestamp"],
                20779
            );
        }
        let session = std::fs::read_to_string(dir.join("youtube/session/youtube.json")).unwrap();
        assert!(
            session.contains("b485e332")
                && session.contains("20779")
                && session.contains("visitor_data")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_stale_sts_means_the_player_rotated_and_the_full_path_runs() {
        let (cache, dir) = temp_cache("fast-stale");
        extract_video(&fetcher_with_web(), VIDEO_ID, &cache).unwrap();
        let reload = json!({"playabilityStatus": {"status": "UNPLAYABLE", "reason": "The page needs to be reloaded."}}).to_string();
        let f = RouteFetcher::new()
            .get("/watch?v=", 200, page())
            .post(
                "/youtubei/v1/player",
                "\"clientName\":\"WEB\"",
                200,
                web_body(),
            )
            .post(
                "/youtubei/v1/player",
                "VISIONOS",
                200,
                fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
            )
            .post("/youtubei/v1/player", "TVHTML5", 200, reload)
            .get(PLAYER_URL_FRAGMENT, 200, real_player_js());
        let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
        assert_eq!(gets(&f, "/watch?v="), 1, "fell back to the full path");
        assert!(!info.formats.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_fast_path_declines_without_web_metadata_or_with_a_failed_client() {
        for web in [
            json!({"playabilityStatus": {"status": "OK"}}).to_string(),
            "not json".to_string(),
        ] {
            let (cache, dir) = temp_cache("fast-noweb");
            extract_video(&fetcher_with_web(), VIDEO_ID, &cache).unwrap();
            let f = full_fetcher().post("/youtubei/v1/player", "\"clientName\":\"WEB\"", 200, web);
            let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
            assert_eq!(gets(&f, "/watch?v="), 1, "full path used");
            assert_eq!(info.title, "Me at the zoo");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn test_fast_path_declines_for_live_streams() {
        let (cache, dir) = temp_cache("fast-live");
        extract_video(&fetcher_with_web(), VIDEO_ID, &cache).unwrap();
        let mut web: serde_json::Value = serde_json::from_str(&web_body()).unwrap();
        web["videoDetails"]["isLive"] = json!(true);
        let f = full_fetcher().post(
            "/youtubei/v1/player",
            "\"clientName\":\"WEB\"",
            200,
            web.to_string(),
        );
        let info = extract_video(&f, VIDEO_ID, &cache);
        assert_eq!(gets(&f, "/watch?v="), 1);
        assert!(
            info.is_ok(),
            "the clients' own answers decide; the page said not live"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_session_keeps_the_four_newest_players() {
        let (cache, dir) = temp_cache("fast-session");
        for (i, id) in ["aaaaaaa1", "bbbbbbb2", "ccccccc3", "ddddddd4", "eeeeeee5"]
            .iter()
            .enumerate()
        {
            let html = page()
                .replace("b485e332", id)
                .replace("20779", &format!("2078{i}"));
            let f = RouteFetcher::new()
                .get("/watch?v=", 200, html)
                .post(
                    "/youtubei/v1/player",
                    "TVHTML5",
                    200,
                    fixture("youtube/player_error_bot_check.json"),
                )
                .post(
                    "/youtubei/v1/player",
                    "VISIONOS",
                    200,
                    fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
                );
            extract_video(&f, VIDEO_ID, &cache).unwrap();
        }
        let v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("youtube/session/youtube.json")).unwrap(),
        )
        .unwrap();
        let ids: Vec<&str> = v["players"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["eeeeeee5", "ddddddd4", "ccccccc3", "bbbbbbb2"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_cold_run_starts_the_player_download_from_iframe_api() {
        let (cache, dir) = temp_cache("iframe");
        let f = fetcher_with_web().get(
            "/iframe_api",
            200,
            "var x='https:\\/\\/www.youtube.com\\/s\\/player\\/b485e332\\/www-widgetapi.js'",
        );
        let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
        assert!(info.formats.iter().any(|f| f.format_id == "18"));
        assert_eq!(
            player_downloads(&f),
            1,
            "the early download is the one that is used: {:?}",
            f.urls()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_an_iframe_player_that_differs_from_the_pages_is_not_used_for_solving() {
        let (cache, dir) = temp_cache("iframe-differs");
        let f = fetcher_with_web()
            .get("/iframe_api", 200, "player\\/99999999\\/x.js")
            .get(
                "/s/player/99999999/",
                200,
                "x".repeat(3000) + "_yt_player garbage",
            );
        let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
        assert!(
            info.formats.iter().any(|f| f.format_id == "18"),
            "solved with the page's player"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_fast_path_declines_expired_session_and_refreshes_visitor_data() {
        let (cache, dir) = temp_cache("fast-expired");
        // Seed a session whose saved_at is older than SESSION_TTL_SECS.
        cache.store(
            "session",
            "youtube",
            &json!({
                "players": [{"id": "b485e332", "sts": 20779}],
                "visitor_data": "STALE_VISITOR_DATA",
                "saved_at": 1_000_000u64,
            }),
        );
        let f = fetcher_with_web();
        let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
        assert_eq!(
            gets(&f, "/watch?v="),
            1,
            "expired session must fall back to full_path"
        );
        assert!(!info.formats.is_empty());
        let saved: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("youtube/session/youtube.json")).unwrap(),
        )
        .unwrap();
        assert_ne!(saved["visitor_data"], "STALE_VISITOR_DATA");
        assert!(saved["saved_at"].as_u64().unwrap_or(0) > 1_000_000);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_fast_path_declines_legacy_session_without_saved_at() {
        let (cache, dir) = temp_cache("fast-legacy");
        // Pre-fix Build 49-52 session files carry no saved_at timestamp.
        cache.store(
            "session",
            "youtube",
            &json!({
                "players": [{"id": "b485e332", "sts": 20779}],
                "visitor_data": "LEGACY_VISITOR_DATA",
            }),
        );
        let f = fetcher_with_web();
        extract_video(&f, VIDEO_ID, &cache).unwrap();
        assert_eq!(
            gets(&f, "/watch?v="),
            1,
            "legacy session without saved_at must refresh once"
        );
        let saved: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("youtube/session/youtube.json")).unwrap(),
        )
        .unwrap();
        assert!(saved["saved_at"].as_u64().is_some());
        assert_ne!(saved["visitor_data"], "LEGACY_VISITOR_DATA");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_tcl_watch_page_does_not_reuse_classic_iframe_prefetch_and_persists_tcl_url() {
        let (cache, dir) = temp_cache("fast-tcl");
        let tcl_html = page()
            .replace("player_es6.vflset", "player_es6_tcl.vflset")
            .replace("20779", "20801001");
        let f = RouteFetcher::new()
            .get("/watch?v=", 200, tcl_html)
            .get(
                "/iframe_api",
                200,
                "var x='https:\\/\\/www.youtube.com\\/s\\/player\\/b485e332\\/www-widgetapi.js'",
            )
            // Classic es6 build returns garbage; tcl build returns the real player.
            .get(
                "player_es6.vflset",
                200,
                "x".repeat(3000) + "_yt_player wrong classic build",
            )
            .get("player_es6_tcl.vflset", 200, real_player_js())
            .post(
                "/youtubei/v1/player",
                "TVHTML5",
                200,
                fixture("youtube/player_tv_samsung_jNQXAC9IVRw.json"),
            )
            .post(
                "/youtubei/v1/player",
                "VISIONOS",
                200,
                fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
            );
        let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
        assert!(
            info.formats.iter().any(|fmt| fmt.format_id == "18"),
            "tcl player solved format 18"
        );
        let saved: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("youtube/session/youtube.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["players"][0]["sts"], 20801001);
        assert!(saved["players"][0]["url"]
            .as_str()
            .unwrap()
            .contains("player_es6_tcl.vflset"));

        // Second run uses fast_path and the cached tcl player (no watch page, no player download).
        let second = RouteFetcher::new()
            .post(
                "/youtubei/v1/player",
                "\"clientName\":\"WEB\"",
                200,
                web_body(),
            )
            .post(
                "/youtubei/v1/player",
                "TVHTML5",
                200,
                fixture("youtube/player_tv_samsung_jNQXAC9IVRw.json"),
            )
            .post(
                "/youtubei/v1/player",
                "VISIONOS",
                200,
                fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
            );
        let b = extract_video(&second, VIDEO_ID, &cache).unwrap();
        assert_eq!(gets(&second, "/watch?v="), 0);
        assert_eq!(player_downloads(&second), 0);
        assert!(b.formats.iter().any(|fmt| fmt.format_id == "18"));
        let _ = std::fs::remove_dir_all(dir);
    }
}

// ---- client ordering and unreachable tv_samsung extras ---------------------------

fn tall_tv_response() -> String {
    json!({"playabilityStatus": {"status": "OK"}, "streamingData": {"adaptiveFormats": [{
        "itag": 401, "url": "https://rr9.googlevideo.com/videoplayback?itag=401&c=TVHTML5&sig=x",
        "mimeType": "video/mp4; codecs=\"av01.0.12M.08\"", "height": 2160, "width": 3840, "contentLength": "1000"}]}})
    .to_string()
}

fn with_tall_tv(tv_status: u16) -> RouteFetcher {
    RouteFetcher::new()
        .get("/watch?v=", 200, "<html></html>")
        .post("/youtubei/v1/player", "TVHTML5", 200, tall_tv_response())
        .post(
            "/youtubei/v1/player",
            "VISIONOS",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        )
        .get("rr9.googlevideo.com", tv_status, "x")
}

#[test]
fn test_visionos_wins_duplicate_streams_because_it_is_listed_first() {
    let f = full_fetcher();
    let (cache, dir) = temp_cache("order");
    let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
    // Both recorded clients offer 133, 134, 140, 251...; the kept URL is visionos'.
    for id in ["133", "134", "140", "251", "160"] {
        let fmt = info.formats.iter().find(|f| f.format_id == id).unwrap();
        assert!(fmt.url.contains("c=VISIONOS"), "{id}: {}", fmt.url);
    }
    let tv_only: Vec<&str> = info
        .formats
        .iter()
        .filter(|f| f.url.contains("c=TVHTML5"))
        .map(|f| f.format_id.as_str())
        .collect();
    // tv_samsung URLs need the `n` challenge solved, which takes the JS engine;
    // without it they are dropped.
    let expected: &[&str] = if cfg!(feature = "js") { &["18"] } else { &[] };
    assert_eq!(
        tv_only, expected,
        "only the muxed stream is unique to tv_samsung"
    );
    assert_eq!(
        telluride::extractor::youtube::clients::STREAM_CLIENTS[0].name,
        "visionos"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_a_taller_tv_format_is_kept_once_it_answers() {
    let info = extract_video(&with_tall_tv(206), VIDEO_ID, &Cache::disabled()).unwrap();
    assert!(info
        .formats
        .iter()
        .any(|f| f.format_id == "401" && f.height == Some(2160)));
}

#[test]
fn test_a_taller_tv_format_that_keeps_answering_403_is_dropped_so_best_is_downloadable() {
    let f = with_tall_tv(403);
    let t = std::time::Instant::now();
    let info = extract_video(&f, VIDEO_ID, &Cache::disabled()).unwrap();
    assert!(info.formats.iter().all(|f| f.format_id != "401"));
    assert!(!info.formats.is_empty(), "the visionos formats stay");
    assert_eq!(
        f.urls().iter().filter(|u| u.contains("rr9.")).count(),
        6,
        "polled for ~3 s"
    );
    assert!(t.elapsed() >= std::time::Duration::from_secs(2));
}

#[test]
fn test_a_tv_format_that_is_not_taller_costs_no_tv_probe() {
    let f = full_fetcher().get("c=VISIONOS", 206, "x");
    let _ = extract_video(&f, VIDEO_ID, &Cache::disabled()).unwrap();
    assert!(
        f.urls()
            .iter()
            .all(|u| !(u.contains("googlevideo.com/videoplayback") && u.contains("c=TVHTML5"))),
        "no tv_samsung media probe when visionos is healthy and tv is not taller: {:?}",
        f.urls()
    );
}

#[cfg(feature = "js")]
#[test]
fn test_visionos_tail_403_falls_back_to_tv_samsung_formats() {
    let (cache, dir) = temp_cache("visionos-tail-403");
    let f = full_fetcher()
        .get("c=VISIONOS", 403, "")
        .get("c=TVHTML5", 206, "x");
    let info = extract_video(&f, VIDEO_ID, &cache).unwrap();
    assert!(!info.formats.is_empty());
    assert!(
        info.formats.iter().all(|fmt| fmt.url.contains("c=TVHTML5")),
        "all formats switched to tv_samsung when visionos tail returned 403: {:?}",
        info.formats
            .iter()
            .map(|fmt| (&fmt.format_id, &fmt.url))
            .collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_visionos_tail_403_without_tv_formats_keeps_visionos() {
    let f = RouteFetcher::new()
        .get("/watch?v=", 200, page())
        .post(
            "/youtubei/v1/player",
            "TVHTML5",
            200,
            fixture("youtube/player_error_bot_check.json"),
        )
        .post(
            "/youtubei/v1/player",
            "VISIONOS",
            200,
            fixture("youtube/player_visionos_jNQXAC9IVRw.json"),
        )
        .get("c=VISIONOS", 403, "");
    let info = extract_video(&f, VIDEO_ID, &Cache::disabled()).unwrap();
    assert!(!info.formats.is_empty());
    assert!(info
        .formats
        .iter()
        .all(|fmt| fmt.url.contains("c=VISIONOS")));
}
