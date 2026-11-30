//! X broadcasts against recorded answers (2026-11-29, guest token), with
//! synthetic variants for the refusal paths.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::twitter::graphql_url;
use telluride::extractor::twitter_broadcast::{broadcast_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const GUEST: &str = "https://api.x.com/1.1/guest/activate.json";
const GUEST_BODY: &str = r#"{"guest_token":"2127269856957616578"}"#;
const ID: &str = "1MKgNNXAZdmxL";
const URL: &str = "https://x.com/i/broadcasts/1MKgNNXAZdmxL";
const STATUS: &str = "https://api.x.com/1.1/live_video_stream/status/28_2077115883705815040";

fn query_url(id: &str) -> String {
    graphql_url(
        "0THBwNgta8LrS-cno61adw/BroadcastQuery",
        &format!(r#"{{"id":"{id}"}}"#),
        None,
        None,
    )
}

fn master_url() -> String {
    let status: serde_json::Value =
        serde_json::from_str(&fixture("twitter/broadcast_stream_status.json")).unwrap();
    status["source"]["noRedirectPlaybackUrl"]
        .as_str()
        .unwrap()
        .to_string()
}

fn recorded() -> MockFetcher {
    MockFetcher::new()
        .post_json(GUEST, GUEST_BODY)
        .page(&query_url(ID), &fixture("twitter/broadcast_query.json"))
        .page(STATUS, &fixture("twitter/broadcast_stream_status.json"))
        .page(&master_url(), &fixture("twitter/broadcast_master.m3u8"))
}

fn video(f: &MockFetcher, url: &str) -> Result<Info, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    match extract(&ctx, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn message(e: Error) -> String {
    match e {
        Error::Extractor { message, .. } => message,
        other => panic!("not an extractor error: {other:?}"),
    }
}

/// A broadcast answer with `fields` merged over a replay that is available.
fn with_query(fields: &str) -> MockFetcher {
    let body = format!(r#"{{"data":{{"broadcast":{fields}}}}}"#);
    MockFetcher::new()
        .post_json(GUEST, GUEST_BODY)
        .page(&query_url(ID), &body)
}

#[test]
fn test_broadcast_suitable_matrix() {
    for ok in [
        "https://x.com/i/broadcasts/1yNGaQLWpejGj",
        "https://twitter.com/i/broadcasts/1ZkKzeyrPbaxv",
        "https://www.x.com/i/broadcasts/1OyKAVQrgzwGb?s=20",
        "https://mobile.twitter.com/i/broadcasts/abc",
    ] {
        assert!(EXTRACTOR.suitable(&Url::parse(ok).unwrap()), "{ok}");
    }
    for bad in [
        "https://x.com/i/broadcasts/",
        "https://x.com/i/status/1",
        "https://x.com/someone/status/1",
        "https://x.com/i/spaces/abc",
        "https://nottwitter.com/i/broadcasts/abc",
    ] {
        assert!(!EXTRACTOR.suitable(&Url::parse(bad).unwrap()), "{bad}");
    }
    assert_eq!(broadcast_id(&Url::parse(URL).unwrap()).as_deref(), Some(ID));
}

#[test]
fn test_replay_has_the_hls_renditions_and_the_metadata() {
    let info = video(&recorded(), URL).unwrap();
    assert_eq!(info.id, ID);
    assert_eq!(info.extractor, "twitter:broadcast");
    assert_eq!(info.extractor_key, "TwitterBroadcast");
    assert_eq!(info.title, "Starship's Thirteenth Flight Test");
    assert!(info.uploader.is_some(), "{:?}", info.uploader);
    assert_eq!(info.view_count, Some(1_460_548));
    assert_eq!(info.upload_date.as_deref(), Some("20260716"));
    assert!(info
        .thumbnail
        .as_deref()
        .is_some_and(|t| t.contains("replay_thumbnail")));
    let heights: Vec<Option<u32>> = info.formats.iter().map(|f| f.height).collect();
    assert_eq!(heights, [Some(480), Some(720), Some(1080), Some(2160)]);
    assert!(
        info.formats
            .iter()
            .all(|f| f.format_id.starts_with("replay-")),
        "m3u8 id comes from the `type` query parameter: {:?}",
        info.formats
            .iter()
            .map(|f| &f.format_id)
            .collect::<Vec<_>>()
    );
    assert!(info.formats[0]
        .url
        .starts_with("https://prod-fastly-a.video.pscp.tv/a/Transcoding/"));
}

#[test]
fn test_requests_follow_the_documented_flow() {
    let f = recorded();
    video(&f, URL).unwrap();
    let seen = f.requested();
    assert_eq!(seen[0], GUEST);
    assert_eq!(seen[1], query_url(ID));
    assert!(seen[1].starts_with("https://x.com/i/api/graphql/0THBwNgta8LrS-cno61adw/BroadcastQuery?variables=%7B%22id%22%3A%22"));
    assert!(seen.contains(&STATUS.to_string()));
    assert!(seen.contains(&master_url()));
}

#[test]
fn test_an_ended_broadcast_without_replay_is_gone() {
    let f = with_query(
        r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"Ended","available_for_replay":false,"media_key":"k"}"#,
    );
    assert_eq!(
        message(video(&f, URL).unwrap_err()),
        "This broadcast is no longer available"
    );
    let f = with_query("null");
    assert_eq!(
        message(video(&f, URL).unwrap_err()),
        "This broadcast is no longer available"
    );
}

#[test]
fn test_scheduled_broadcasts_are_refused_with_yt_dlps_wording() {
    let f = with_query(
        r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"NotStarted","scheduled_start_time":1800000000000,"media_key":"k"}"#,
    );
    assert!(
        message(video(&f, URL).unwrap_err()).starts_with("This broadcast is scheduled to start")
    );
    let f =
        with_query(r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"PrePublished","media_key":"k"}"#);
    assert_eq!(
        message(video(&f, URL).unwrap_err()),
        "This broadcast has not yet started"
    );
}

#[test]
fn test_missing_media_key_and_geoblocked_streams() {
    let f = with_query(
        r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"Ended","available_for_replay":true}"#,
    );
    assert_eq!(
        message(video(&f, URL).unwrap_err()),
        "Unable to extract media key"
    );

    let f = with_query(r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"Ended","available_for_replay":true,"media_key":"k1"}"#).page(
        "https://api.x.com/1.1/live_video_stream/status/k1",
        r#"{"source":{"location":"https://prod-fastly.video.pscp.tv/live_video_stream/geoblocked/x.m3u8"}}"#,
    );
    assert_eq!(
        message(video(&f, URL).unwrap_err()),
        "This video is not available from your location due to geo restriction"
    );
    let f = with_query(r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"Ended","available_for_replay":true,"media_key":"k2"}"#)
        .page("https://api.x.com/1.1/live_video_stream/status/k2", r#"{"source":{}}"#);
    assert_eq!(
        message(video(&f, URL).unwrap_err()),
        "Unable to extract the stream URL"
    );
}

#[test]
fn test_a_single_rendition_takes_the_broadcast_dimensions() {
    let f = with_query(r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"Running","media_key":"k3","width":1280,"height":720,"status":"  Live <b>now</b> ","total_watched":7}"#)
        .page(
            "https://api.x.com/1.1/live_video_stream/status/k3",
            r#"{"source":{"location":"https://prod-fastly.video.pscp.tv/live/single.m3u8?type=live"}}"#,
        )
        .page(
            "https://prod-fastly.video.pscp.tv/live/single.m3u8?type=live",
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000\nchunklist.m3u8\n",
        );
    let info = video(&f, URL).unwrap();
    assert_eq!(info.title, "Live now");
    assert_eq!(info.formats.len(), 1);
    assert_eq!(
        (info.formats[0].width, info.formats[0].height),
        (Some(1280), Some(720))
    );
    assert!(
        info.formats[0].format_id.starts_with("live"),
        "{}",
        info.formats[0].format_id
    );
}

#[test]
fn test_title_falls_back_to_the_user_name_then_the_id() {
    let named = r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"Ended","available_for_replay":true,"media_key":"k4","user_results":{"result":{"core":{"name":"Some Body","screen_name":"sb"}}}}"#;
    let f = with_query(named)
        .page(
            "https://api.x.com/1.1/live_video_stream/status/k4",
            r#"{"source":{"location":"https://v.example.com/a.m3u8?type=replay"}}"#,
        )
        .page(
            "https://v.example.com/a.m3u8?type=replay",
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nb.m3u8\n",
        );
    let info = video(&f, URL).unwrap();
    assert_eq!(info.title, "Some Body - X Broadcast");
    assert_eq!(info.uploader.as_deref(), Some("Some Body"));
    let bare = r#"{"broadcast_id":"1MKgNNXAZdmxL","state":"Ended","available_for_replay":true,"media_key":"k5"}"#;
    let f = with_query(bare)
        .page(
            "https://api.x.com/1.1/live_video_stream/status/k5",
            r#"{"source":{"location":"https://v.example.com/a.m3u8"}}"#,
        )
        .page(
            "https://v.example.com/a.m3u8",
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nb.m3u8\n",
        );
    assert_eq!(video(&f, URL).unwrap().title, ID);
}

#[test]
fn test_errors_are_typed() {
    assert!(matches!(
        video(&MockFetcher::new(), URL),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), URL),
        Err(Error::Network(_))
    ));
    let f = MockFetcher::new().post_json(GUEST, GUEST_BODY).page(
        &query_url(ID),
        r#"{"errors":[{"message":"Not authorized to view the specified broadcast."}]}"#,
    );
    assert_eq!(
        message(video(&f, URL).unwrap_err()),
        "Not authorized to view the specified broadcast"
    );
}

/// Live: the broadcast from the SpaceX tweet used as a fixture.
#[test]
#[ignore = "network"]
fn test_live_replay() {
    let f = telluride::http::UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    match extract(&ctx, URL).unwrap() {
        Extracted::Video(info) => assert!(info.formats.len() >= 2),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}
