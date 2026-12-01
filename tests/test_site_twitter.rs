//! X / Twitter tweets: matching, the GraphQL and syndication routes against
//! recorded answers, cards, selection by media index, failure paths, live smoke.
//!
//! Recorded (2026-11-29, guest token, no account): the `tweet_*.json`,
//! `broadcast_*` and `syndication_tweet.json` fixtures. The error shapes
//! (tombstone, unavailable, protected, API errors, vmap card) are synthetic,
//! built from the field names in yt-dlp's `twitter.py`.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::twitter::{
    js_radix36, status_id, syndication_token, tweet_graphql_url, EXTRACTOR,
};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info, Playlist};
use telluride::url::Url;

const GUEST: &str = "https://api.x.com/1.1/guest/activate.json";
const GUEST_BODY: &str = r#"{"guest_token":"2127269856957616578"}"#;

const SINGLE: &str = "1578353380363501568";
const FOUR: &str = "1577719286659006464";
const PHOTO_VIDEO: &str = "1577855540407197696";
const UNIFIED_CARD: &str = "1349794411333394432";
const BROADCAST_CARD: &str = "2077785645645209727";
const SPACE_CARD: &str = "1550101959377551360";

const VIDEO_MASTER: &str =
    "https://video.twimg.com/ext_tw_video/1578353250088411138/pu/pl/iQQx34XdIo3Tn8do.m3u8?tag=12&v=051";

fn tweet_url(id: &str) -> String {
    format!("https://x.com/someone/status/{id}")
}

/// A mock with the guest token, and `body` as the GraphQL answer for `id`.
fn mock_with(id: &str, body: &str) -> MockFetcher {
    MockFetcher::new()
        .post_json(GUEST, GUEST_BODY)
        .page(&tweet_graphql_url(id), body)
}

fn recorded(id: &str, name: &str) -> MockFetcher {
    mock_with(id, &fixture(&format!("twitter/{name}")))
        .page(VIDEO_MASTER, &fixture("twitter/video_master.m3u8"))
}

fn run(f: &MockFetcher, url: &str) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract(&ctx, url)
}

fn video(f: &MockFetcher, url: &str) -> Result<Info, Error> {
    match run(f, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn playlist(f: &MockFetcher, url: &str) -> Playlist {
    match run(f, url).unwrap() {
        Extracted::Playlist(p) => p,
        Extracted::Video(_) => panic!("unexpected video"),
    }
}

fn message(e: Error) -> String {
    match e {
        Error::Extractor { message, .. } => message,
        other => panic!("not an extractor error: {other:?}"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

#[test]
fn test_twitter_suitable_matrix() {
    for ok in [
        "https://twitter.com/freethenipple/status/643211948184596480",
        "https://x.com/SpaceX/status/2077785645645209727",
        "https://www.x.com/SpaceX/status/2077785645645209727?s=20",
        "https://mobile.twitter.com/a/status/1/video/2",
        "https://m.twitter.com/i/web/status/910031516746514432",
        "https://twitter.com/i/status/910031516746514432",
        "https://twitter.com/statuses/910031516746514432",
        "https://twitter.com/giphz/status/657991469417025536/photo/1",
        "https://x.com/i/spaces/1lPJqmBeeNAJb",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://x.com/",
        "https://x.com/SpaceX",
        "https://x.com/SpaceX/status/",
        "https://x.com/SpaceX/status/notanumber",
        "https://x.com/i/broadcasts/1MKgNNXAZdmxL",
        "https://nottwitter.com/a/status/1",
        "https://x.com.evil.example/a/status/1",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        status_id(&Url::parse("https://x.com/a/status/42/video/3").unwrap()),
        Some(("42".into(), Some(3)))
    );
    assert_eq!(
        status_id(&Url::parse("https://x.com/a/status/42").unwrap()),
        Some(("42".into(), None))
    );
}

/// Reference values computed with yt-dlp's `js_number_to_string` (da452a5).
#[test]
fn test_syndication_token_matches_yt_dlp() {
    for (id, token) in [
        ("1578353380363501568", "3tqjk85bxqa"),
        ("1577719286659006464", "3tojuiek1l"),
        ("2077785645645209727", "51bkqc7ftn"),
        ("1349794411333394432", "39si5g9b29u"),
        ("1", "bhi2ay3f28n"),
        ("20", "6dq1a2xwd93"),
        ("643211948184596480", "1k4pk2jnx8j"),
    ] {
        assert_eq!(syndication_token(id).as_deref(), Some(token), "{id}");
    }
    assert_eq!(syndication_token("not a number"), None);
    assert_eq!(js_radix36(35.0), "z");
    assert_eq!(js_radix36(36.0), "10");
    assert_eq!(js_radix36(0.5), "0.i");
}

#[test]
fn test_tweet_video_selected_by_number_has_formats_and_metadata() {
    // This tweet also quotes a video tweet, so its own video is #1 of two.
    let f = recorded(SINGLE, "tweet_video.json");
    let info = video(
        &f,
        &format!("https://x.com/DavidToons_/status/{SINGLE}/video/1"),
    )
    .unwrap();
    assert_eq!(info.id, "1578353250088411138", "the media id, like yt-dlp");
    assert_eq!(info.extractor, "twitter");
    assert_eq!(info.extractor_key, "Twitter");
    assert_eq!(
        info.webpage_url,
        format!("https://x.com/DavidToons_/status/{SINGLE}/video/1")
    );
    assert!(info.title.ends_with(" #1"), "{}", info.title);
    assert!(
        info.title.starts_with("David Toons") && info.title.contains("Linda from Bob's Burgers"),
        "{}",
        info.title
    );
    assert!(
        !info.title.contains("https://t.co"),
        "links are stripped: {}",
        info.title
    );
    assert!(
        info.title.chars().count() <= 72 + "David Toons 🔜 MFF - ".chars().count() + " #1".len()
    );
    assert_eq!(info.uploader.as_deref(), Some("David Toons 🔜 MFF"));
    assert_eq!(info.upload_date.as_deref(), Some("20221007"));
    assert_eq!(info.duration, Some(4));
    assert!(
        info.thumbnail
            .as_deref()
            .is_some_and(|t| t.ends_with("_HJA261N8nCcsXwF.jpg?name=orig")),
        "{:?}",
        info.thumbnail
    );
    let ids: Vec<&str> = info.formats.iter().map(|f| f.format_id.as_str()).collect();
    for want in ["http-432", "http-832", "http-1280"] {
        assert!(ids.contains(&want), "{want} in {ids:?}");
    }
    assert!(ids.iter().any(|i| i.starts_with("hls-")), "{ids:?}");
    let best_http = info
        .formats
        .iter()
        .find(|f| f.format_id == "http-1280")
        .unwrap();
    assert_eq!((best_http.width, best_http.height), (Some(720), Some(720)));
    assert_eq!(best_http.tbr, Some(1280.0));
    assert!(best_http.url.contains("/720x720/"));
    let last = info.formats.last().unwrap();
    assert_eq!(last.height, Some(720), "best format is last: {ids:?}");
    // At equal height the playlist wins (yt-dlp's `proto:m3u8` sort field).
    assert!(
        last.protocol
            .as_deref()
            .is_some_and(|p| p.starts_with("m3u8")),
        "{last:?}"
    );
}

#[test]
fn test_requests_use_the_guest_token_and_the_bearer() {
    let f = recorded(SINGLE, "tweet_video.json");
    run(&f, &tweet_url(SINGLE)).unwrap();
    let seen = f.requested();
    assert_eq!(seen[0], GUEST);
    assert_eq!(seen[1], tweet_graphql_url(SINGLE));
    assert!(seen[1].starts_with("https://x.com/i/api/graphql/2ICDjqPd81tulZcYrtpTuQ/TweetResultByRestId?variables=%7B%22tweetId%22%3A%22"));
    assert!(seen[1]
        .contains("&features=%7B%22creator_subscriptions_tweet_preview_api_enabled%22%3Atrue"));
    assert!(seen[1].ends_with("&fieldToggles=%7B%22withArticleRichContentState%22%3Afalse%7D"));
}

/// The recorded tweet quotes a video tweet: yt-dlp yields both videos too.
#[test]
fn test_a_quoting_tweet_lists_its_video_and_the_quoted_one() {
    let f = recorded(SINGLE, "tweet_video.json");
    let p = playlist(&f, &tweet_url(SINGLE));
    assert_eq!(p.entries.len(), 2);
    assert_eq!(
        p.entries[0].url,
        format!("https://x.com/i/web/status/{SINGLE}/video/1")
    );
    assert_eq!(
        p.entries[1].url,
        format!("https://x.com/i/web/status/{SINGLE}/video/2")
    );
    assert_eq!(p.entries[0].id, "1578353250088411138");
    assert_ne!(p.entries[1].id, p.entries[0].id);
    // Every entry resolves to its own video.
    let second = video(&f, &p.entries[1].url).unwrap();
    assert_eq!(second.id, p.entries[1].id);
    assert!(second.title.ends_with(" #2"), "{}", second.title);
}

#[test]
fn test_several_videos_make_a_playlist_of_selectable_urls() {
    let f = recorded(FOUR, "tweet_four_videos.json");
    let p = playlist(&f, &tweet_url(FOUR));
    assert_eq!(p.extractor, "Twitter");
    assert_eq!(p.entries.len(), 4);
    for (i, e) in p.entries.iter().enumerate() {
        let n = i + 1;
        assert_eq!(
            e.url,
            format!("https://x.com/i/web/status/{FOUR}/video/{n}")
        );
        assert!(e.title.ends_with(&format!(" #{n}")), "{}", e.title);
    }
    assert_eq!(
        p.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        [
            "1577719236209922048",
            "1577719236201414657",
            "1577719236209872897",
            "1577719236214022144"
        ]
    );
}

#[test]
fn test_a_media_index_selects_one_video_and_numbers_the_title() {
    let f = recorded(FOUR, "tweet_four_videos.json");
    let info = video(&f, &format!("https://x.com/i/web/status/{FOUR}/video/2")).unwrap();
    assert_eq!(info.id, "1577719236201414657");
    assert!(info.title.ends_with(" #2"), "{}", info.title);
    assert!(!info.formats.is_empty());
}

#[test]
fn test_a_photo_is_skipped_and_cannot_be_selected() {
    let f = recorded(PHOTO_VIDEO, "tweet_photo_and_video.json");
    let info = video(&f, &tweet_url(PHOTO_VIDEO)).unwrap();
    assert_eq!(info.id, "1577855447914409984", "only the video counts");
    assert!(
        !info.title.ends_with(" #1"),
        "a single video gets no number: {}",
        info.title
    );
    let by_index = video(&f, &format!("https://x.com/a/status/{PHOTO_VIDEO}/video/2")).unwrap();
    assert_eq!(by_index.id, "1577855447914409984");
    assert_eq!(
        message(video(&f, &format!("https://x.com/a/status/{PHOTO_VIDEO}/photo/1")).unwrap_err()),
        "Media #1 is not a video"
    );
    assert_eq!(
        message(video(&f, &format!("https://x.com/a/status/{PHOTO_VIDEO}/video/9")).unwrap_err()),
        "Video #9 is unavailable"
    );
}

#[test]
fn test_unified_card_video() {
    let f = recorded(UNIFIED_CARD, "tweet_unified_card.json");
    let info = video(&f, &tweet_url(UNIFIED_CARD)).unwrap();
    assert_eq!(info.id, "1349774757969989634");
    let ids: Vec<&str> = info.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert!(ids.iter().any(|i| i.starts_with("http-")), "{ids:?}");
    assert!(
        info.formats.iter().any(|f| f.height == Some(720)),
        "{ids:?}"
    );
}

#[test]
fn test_broadcast_card_is_handed_to_the_broadcast_extractor() {
    let f = recorded(BROADCAST_CARD, "tweet_broadcast_card.json");
    // Nothing is mocked for the broadcast itself: the extractor is reached and fails there.
    let e = video(&f, &tweet_url(BROADCAST_CARD)).unwrap_err();
    assert!(
        f.requested().iter().any(|u| u.contains("BroadcastQuery")),
        "{:?} / {e}",
        f.requested()
    );
}

#[test]
fn test_a_space_card_is_refused_clearly() {
    let f = recorded(SPACE_CARD, "tweet_no_video.json");
    assert_eq!(
        message(video(&f, &tweet_url(SPACE_CARD)).unwrap_err()),
        "Twitter Spaces are not supported"
    );
}

fn result_json(inner: &str) -> String {
    format!(r#"{{"data":{{"tweetResult":{{"result":{inner}}}}}}}"#)
}

#[test]
fn test_a_spaces_url_is_refused_without_a_request() {
    let f = MockFetcher::new();
    assert_eq!(
        message(video(&f, "https://x.com/i/spaces/1lPJqmBeeNAJb").unwrap_err()),
        "Twitter Spaces are not supported"
    );
    assert!(f.requested().is_empty());
}

#[test]
fn test_tombstone_unavailable_and_protected_tweets_use_yt_dlps_wording() {
    let cases = [
        (
            r#"{"__typename":"TweetTombstone","tombstone":{"text":{"text":"This Post was deleted by the Post author. Learn more"}}}"#,
            "Twitter API says: This Post was deleted by the Post author",
        ),
        (
            r#"{"__typename":"TweetTombstone","tombstone":{}}"#,
            "Twitter API says: Unknown error",
        ),
        (
            // what X sends a logged-out viewer for a hidden tweet (2029796145849917575)
            r#"{"__typename":"TweetTombstone"}"#,
            "This tweet is not available to logged-out viewers (it may be age-restricted, protected or deleted); X only shows it to a logged-in account",
        ),
        (
            r#"{"__typename":"TweetUnavailable","reason":"NsfwLoggedOut"}"#,
            "NSFW tweet requires authentication",
        ),
        (
            r#"{"__typename":"TweetUnavailable","reason":"NsfwViewerHasNoStatedAge"}"#,
            "NSFW tweet requires authentication",
        ),
        (
            r#"{"__typename":"TweetUnavailable","reason":"Protected"}"#,
            "You are not authorized to view this protected tweet",
        ),
        (
            r#"{"__typename":"TweetUnavailable","reason":"Suspended"}"#,
            "Suspended",
        ),
        (
            r#"{"__typename":"TweetUnavailable"}"#,
            "Requested tweet is unavailable",
        ),
    ];
    for (inner, want) in cases {
        let f = mock_with("5", &result_json(inner));
        assert_eq!(
            message(video(&f, "https://x.com/a/status/5").unwrap_err()),
            want
        );
    }
}

#[test]
fn test_api_errors_and_login_messages() {
    let f = mock_with(
        "5",
        r#"{"errors":[{"message":"Not authorized to view the specified tweet."},{"message":"Not authorized to view the specified tweet."}]}"#,
    );
    assert_eq!(
        message(video(&f, "https://x.com/a/status/5").unwrap_err()),
        "Not authorized to view the specified tweet"
    );
    let f = mock_with(
        "5",
        r#"{"errors":[{"message":"Over capacity"},{"message":"Try later"}]}"#,
    );
    assert_eq!(
        message(video(&f, "https://x.com/a/status/5").unwrap_err()),
        "Error(s) while querying API: Over capacity, Try later"
    );
}

#[test]
fn test_the_dependency_unspecified_error_is_ignored() {
    let body = r#"{"errors":[{"message":"Dependency: Unspecified"}],"data":{"tweetResult":{"result":{"__typename":"Tweet","legacy":{"full_text":"hi","extended_entities":{"media":[{"id_str":"9","type":"video","video_info":{"variants":[{"bitrate":832000,"content_type":"video/mp4","url":"https://video.twimg.com/ext_tw_video/9/pu/vid/540x960/a.mp4"}]}}]}}}}}}"#;
    let info = video(&mock_with("5", body), "https://x.com/a/status/5").unwrap();
    assert_eq!(info.id, "9");
    assert_eq!(info.formats[0].format_id, "http-832");
    assert_eq!(
        (info.formats[0].width, info.formats[0].height),
        (Some(540), Some(960))
    );
}

#[test]
fn test_a_retweet_is_extracted_from_the_original() {
    let body = result_json(
        r#"{"__typename":"Tweet","core":{"user_results":{"result":{"legacy":{"name":"Retweeter"}}}},"legacy":{"full_text":"RT @orig: nice","retweeted_status_result":{"result":{"core":{"user_results":{"result":{"legacy":{"name":"Original","screen_name":"orig"}}}},"legacy":{"full_text":"the original","created_at":"Fri Oct 07 11:55:44 +0000 2022","extended_entities":{"media":[{"id_str":"77","type":"video","video_info":{"variants":[{"bitrate":256000,"url":"https://video.twimg.com/ext_tw_video/77/pu/vid/320x180/a.mp4"}]}}]}}}}}}"#,
    );
    let info = video(&mock_with("5", &body), "https://x.com/a/status/5").unwrap();
    assert_eq!(info.id, "77");
    assert_eq!(info.title, "Original - the original");
    assert_eq!(info.uploader.as_deref(), Some("Original"));
    assert_eq!(info.upload_date.as_deref(), Some("20221007"));
}

#[test]
fn test_a_tweet_without_media_follows_its_link_or_gives_up() {
    let with_link = result_json(
        r#"{"__typename":"Tweet","legacy":{"full_text":"look","entities":{"urls":[{"expanded_url":"https://streamable.com/dnd1"}]}}}"#,
    );
    let f = mock_with("5", &with_link);
    let _ = video(&f, "https://x.com/a/status/5");
    assert!(
        f.requested().iter().any(|u| u.contains("streamable.com")),
        "{:?}",
        f.requested()
    );

    let nothing = result_json(r#"{"__typename":"Tweet","legacy":{"full_text":"just words"}}"#);
    assert_eq!(
        message(video(&mock_with("5", &nothing), "https://x.com/a/status/5").unwrap_err()),
        "No video could be found in this tweet"
    );
    // A link back to the tweet itself is not followed.
    let selfref = result_json(
        r#"{"__typename":"Tweet","legacy":{"full_text":"x","entities":{"urls":[{"expanded_url":"https://x.com/a/status/5"}]}}}"#,
    );
    assert_eq!(
        message(video(&mock_with("5", &selfref), "https://x.com/a/status/5").unwrap_err()),
        "No video could be found in this tweet"
    );
}

#[test]
fn test_a_vmap_card_gives_its_variants() {
    let card = r#"{"__typename":"Tweet","legacy":{"full_text":"promo"},"card":{"legacy":{"name":"promo_video_convo","binding_values":[{"key":"player_stream_url","value":{"type":"STRING","string_value":"https://amp.twimg.com/vmap/1.vmap"}},{"key":"player_content_id","value":{"type":"STRING","string_value":"c1"}},{"key":"content_duration_seconds","value":{"type":"STRING","string_value":"31"}},{"key":"player_image_large","value":{"type":"IMAGE","image_value":{"url":"https://pbs.twimg.com/card_img/1/large.jpg","width":800,"height":450}}}]}}}"#;
    let vmap = r#"<?xml version="1.0"?><vmap:VMAP xmlns:vmap="http://www.iab.net/videosuite/vmap"><twitter:videoVariant xmlns:twitter="http://twitter.com/schema/videoVMapV2.xsd" url="https%3A%2F%2Fvideo.twimg.com%2Famplify_video%2F1%2Fvid%2F640x360%2Fa.mp4" content_type="video/mp4" bit_rate="832000"/><MediaFile><![CDATA[https://video.twimg.com/amplify_video/1/vid/1280x720/b.mp4]]></MediaFile></vmap:VMAP>"#;
    let f = mock_with("5", &result_json(card)).page("https://amp.twimg.com/vmap/1.vmap", vmap);
    let info = video(&f, "https://x.com/a/status/5").unwrap();
    assert_eq!(info.id, "5", "a vmap card keeps the tweet id");
    assert_eq!(info.duration, Some(31));
    assert_eq!(
        info.thumbnail.as_deref(),
        Some("https://pbs.twimg.com/card_img/1/large.jpg")
    );
    let urls: Vec<&str> = info.formats.iter().map(|f| f.url.as_str()).collect();
    assert!(
        urls.iter().any(|u| u.ends_with("/640x360/a.mp4")),
        "{urls:?}"
    );
    assert!(
        urls.iter().any(|u| u.ends_with("/1280x720/b.mp4")),
        "{urls:?}"
    );
}

#[test]
fn test_rate_limit_falls_back_to_the_syndication_endpoint() {
    let token = syndication_token(SINGLE).unwrap();
    let syndication =
        format!("https://cdn.syndication.twimg.com/tweet-result?id={SINGLE}&token={token}");
    let f = MockFetcher::new()
        .post_json(GUEST, GUEST_BODY)
        .route(
            &tweet_graphql_url(SINGLE),
            429,
            "application/json",
            br#"{"errors":[{"message":"Rate limit exceeded"}]}"#.to_vec(),
        )
        .page(&syndication, &fixture("twitter/syndication_tweet.json"))
        .page(VIDEO_MASTER, &fixture("twitter/video_master.m3u8"));
    let info = video(
        &f,
        &format!("https://x.com/DavidToons_/status/{SINGLE}/video/1"),
    )
    .unwrap();
    assert_eq!(info.id, "1578353250088411138");
    assert!(info.title.starts_with("David Toons"), "{}", info.title);
    assert_eq!(info.upload_date.as_deref(), Some("20221007"));
    assert!(info.formats.iter().any(|f| f.format_id == "http-832"));
}

#[test]
fn test_an_empty_syndication_answer_is_an_error() {
    let token = syndication_token("5").unwrap();
    let f = MockFetcher::new()
        .post_json(GUEST, GUEST_BODY)
        .route(
            &tweet_graphql_url("5"),
            429,
            "application/json",
            b"{}".to_vec(),
        )
        .page(
            &format!("https://cdn.syndication.twimg.com/tweet-result?id=5&token={token}"),
            "{}",
        );
    assert_eq!(
        message(video(&f, "https://x.com/a/status/5").unwrap_err()),
        "Syndication endpoint returned empty JSON response"
    );
}

#[test]
fn test_guest_token_and_http_failures() {
    let f = MockFetcher::new().post_json(GUEST, r#"{"nope":1}"#);
    assert_eq!(
        message(video(&f, "https://x.com/a/status/5").unwrap_err()),
        "Could not retrieve guest token"
    );
    assert!(matches!(
        video(&MockFetcher::new(), "https://x.com/a/status/5"),
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        video(&MockFetcher::offline(), "https://x.com/a/status/5"),
        Err(Error::Network(_))
    ));
    let f = MockFetcher::new().post_json(GUEST, GUEST_BODY).route(
        &tweet_graphql_url("5"),
        500,
        "text/html",
        b"oops".to_vec(),
    );
    assert!(matches!(
        video(&f, "https://x.com/a/status/5"),
        Err(Error::Http { status: 500, .. })
    ));
    let f = MockFetcher::new()
        .post_json(GUEST, GUEST_BODY)
        .page(&tweet_graphql_url("5"), "<html>not json</html>");
    assert!(matches!(
        video(&f, "https://x.com/a/status/5"),
        Err(Error::Parse(_))
    ));
}

#[test]
fn test_non_object_answers_do_not_panic() {
    for body in [
        "null",
        "[]",
        "42",
        r#"{"data":null}"#,
        r#"{"data":{"tweetResult":[]}}"#,
    ] {
        assert!(
            video(&mock_with("5", body), "https://x.com/a/status/5").is_err(),
            "{body}"
        );
    }
}

/// Live: the same tweet FrostWire's tests use, as a guest.
#[test]
#[ignore = "network"]
fn test_live_tweet_with_video() {
    let f = telluride::http::UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    match extract(
        &ctx,
        "https://x.com/DavidToons_/status/1578353380363501568/video/1",
    )
    .unwrap()
    {
        Extracted::Video(info) => {
            assert!(info
                .formats
                .iter()
                .any(|f| f.format_id.starts_with("http-")));
            assert!(info.title.contains("David Toons"));
        }
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}
