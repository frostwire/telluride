//! Cloudflare's bot check is named, in words, instead of surfacing as a bare "HTTP Error 403",
//! and an embedding app gets the reason with the failure.

mod common;
use common::MockFetcher;
use telluride::api::{error_json, query_video_answer};
use telluride::error::Error;
use telluride::http::{get_ok, is_cloudflare_challenge, Request, Response};

const URL: &str = "https://blocked.example/video/1";
const CHALLENGE: &str = "<html><head><title>Attention Required! | Cloudflare</title></head><body>Sorry, you have been blocked</body></html>";

fn response(status: u16, headers: &[(&str, &str)], body: &str) -> Response {
    Response {
        status,
        final_url: URL.into(),
        headers: headers
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body: body.as_bytes().to_vec(),
    }
}

#[test]
fn test_challenge_pages_are_recognised_by_status_and_marker() {
    assert!(is_cloudflare_challenge(&response(403, &[], CHALLENGE)));
    assert!(is_cloudflare_challenge(&response(
        503,
        &[],
        "<title>Just a moment...</title><script src=\"/cdn-cgi/challenge-platform/x.js\">"
    )));
    assert!(is_cloudflare_challenge(&response(
        403,
        &[("cf-mitigated", "challenge")],
        "<html></html>"
    )));
    // a plain 403 and a 200 that happens to mention Cloudflare are not challenges
    assert!(!is_cloudflare_challenge(&response(403, &[], "Forbidden")));
    assert!(!is_cloudflare_challenge(&response(200, &[], CHALLENGE)));
    assert!(!is_cloudflare_challenge(&response(404, &[], CHALLENGE)));
}

#[test]
fn test_get_ok_names_the_bot_check() {
    let f = MockFetcher::new().route(URL, 403, "text/html", CHALLENGE.as_bytes().to_vec());
    match get_ok(&f, &Request::get(URL)) {
        Err(Error::Extractor { extractor, message }) => {
            assert_eq!(extractor, "Cloudflare");
            assert!(message.contains("blocked.example"), "{message}");
            assert!(message.contains("Cloudflare"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    // an ordinary refusal keeps its status
    let f = MockFetcher::new().route(URL, 403, "text/html", b"nope".to_vec());
    assert!(matches!(
        get_ok(&f, &Request::get(URL)),
        Err(Error::Http { status: 403, .. })
    ));
}

#[test]
fn test_the_answer_for_an_app_carries_the_reason() {
    let f = MockFetcher::new().route(URL, 403, "text/html", CHALLENGE.as_bytes().to_vec());
    let reason = query_video_answer(&f, URL).unwrap_err();
    assert!(reason.contains("Cloudflare"), "{reason}");
    // the JNI wraps it as {"type":"error","message":...}
    let json = error_json(&reason);
    assert!(
        json.starts_with(r#"{"message":"#) || json.contains(r#""type":"error""#),
        "{json}"
    );
    assert!(json.contains("Cloudflare"));
}

#[test]
fn test_a_missing_page_still_answers_with_a_reason() {
    let reason = query_video_answer(&MockFetcher::new(), URL).unwrap_err();
    assert!(!reason.is_empty());
}
