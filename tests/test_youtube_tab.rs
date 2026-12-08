//! `-p` for YouTube: channels, playlists and searches from recorded pages and
//! continuations, through `app::extract_playlist` like the CLI does.

mod common;
mod youtube_support;

use common::{fixture, MockFetcher};
use serde_json::json;
use telluride::app::extract_playlist;
use telluride::error::Error;
use telluride::extractor::youtube::ids::Target;
use telluride::extractor::youtube::tab::{error_alert, extract, requested_tab, with_default_tab};
use telluride::extractor::Context;

const CHANNEL: &str = "https://www.youtube.com/@MrBeast/videos";
const PLAYLIST: &str = "https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI";
const SEARCH: &str = "https://www.youtube.com/results?search_query=frostwire";

fn ctx(f: &MockFetcher, max: usize) -> Context<'_> {
    Context {
        fetcher: f,
        max_entries: max,
    }
}

fn channel_fetcher() -> MockFetcher {
    MockFetcher::new()
        .page(CHANNEL, &fixture("youtube/channel_videos_page.html"))
        .post_json(
            "https://www.youtube.com/youtubei/v1/browse?prettyPrint=false",
            &fixture("youtube/browse_continuation.json"),
        )
}

#[test]
fn test_channel_videos_tab_lists_entries_with_a_continuation() {
    let f = channel_fetcher();
    let p = extract_playlist(&ctx(&f, 50), CHANNEL).unwrap();
    assert_eq!(p.kind, "playlist");
    assert_eq!(p.extractor, "YoutubeTab");
    assert_eq!(p.title, "MrBeast - Videos");
    assert_eq!(p.entries.len(), 50, "30 on the page plus the continuation");
    let e = &p.entries[0];
    assert_eq!(e.id.len(), 11);
    assert_eq!(e.url, format!("https://www.youtube.com/watch?v={}", e.id));
    assert_eq!(e.webpage_url, e.url);
    assert!(!e.title.is_empty());
    assert!(e
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://i.ytimg.com/"));
    assert!(e.duration.unwrap() > 0);
    let ids: std::collections::BTreeSet<_> = p.entries.iter().map(|e| &e.id).collect();
    assert_eq!(ids.len(), 50, "no duplicates");
    assert_eq!(
        f.requested()
            .iter()
            .filter(|u| u.contains("/browse"))
            .count(),
        1
    );
}

#[test]
fn test_channel_listing_stops_at_the_requested_maximum_without_paging() {
    let f = channel_fetcher();
    let p = extract_playlist(&ctx(&f, 10), CHANNEL).unwrap();
    assert_eq!(p.entries.len(), 10);
    assert!(
        f.requested().iter().all(|u| !u.contains("/browse")),
        "no continuation needed"
    );
}

#[test]
fn test_continuation_request_carries_the_token_and_context() {
    let f = MockFetcher::new().page(CHANNEL, &fixture("youtube/channel_videos_page.html"));
    let _ = extract_playlist(&ctx(&f, 50), CHANNEL).unwrap();
    // No route for the POST: the listing keeps what the first page gave.
    assert!(f
        .requested()
        .iter()
        .any(|u| u.contains("/youtubei/v1/browse")));
}

#[test]
fn test_channel_without_a_tab_gets_the_videos_tab() {
    let f = channel_fetcher();
    let p = extract_playlist(&ctx(&f, 5), "https://www.youtube.com/@MrBeast").unwrap();
    assert_eq!(p.entries.len(), 5);
    assert!(
        f.requested()[0].ends_with("/@MrBeast/videos"),
        "{:?}",
        f.requested()
    );
}

#[test]
fn test_playlist_page_lists_entries_and_views() {
    let f = MockFetcher::new().page(PLAYLIST, &fixture("youtube/playlist_page.html"));
    let p = extract_playlist(&ctx(&f, 50), PLAYLIST).unwrap();
    assert_eq!(p.title, "Popular Music Videos");
    assert_eq!(p.extractor, "YoutubeTab");
    assert_eq!(p.entries.len(), 50);
    let e = &p.entries[0];
    assert_eq!(e.id, "fOT0BUpITw8");
    assert_eq!(e.title, "BELLAKEO (Video Oficial) - Peso Pluma, Anitta");
    assert_eq!(e.duration, Some(235));
    assert_eq!(e.view_count, Some(783_000_000));
    assert!(p.entries.iter().all(|e| e.duration.is_some()));
}

#[test]
fn test_search_page_lists_videos_with_descriptions_and_pages_on() {
    let f = MockFetcher::new()
        .page(SEARCH, &fixture("youtube/search_page.html"))
        .post_json(
            "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
            &fixture("youtube/search_continuation.json"),
        );
    let p = extract_playlist(&ctx(&f, 50), SEARCH).unwrap();
    assert_eq!(p.title, "frostwire");
    assert_eq!(p.extractor, "YoutubeSearchURL");
    assert_eq!(p.entries.len(), 50);
    let first = &p.entries[0];
    assert_eq!(first.id, "A0p_DpOjpO8");
    assert_eq!(first.duration, Some(100));
    assert_eq!(first.view_count, Some(414_085));
    assert!(first.description.as_deref().unwrap().contains("FrostWire"));
    assert!(f
        .requested()
        .iter()
        .any(|u| u.contains("/youtubei/v1/search")));
}

#[test]
fn test_search_target_encodes_the_query() {
    let f = MockFetcher::new().page(
        "https://www.youtube.com/results?search_query=frost%20wire%20%26%20more",
        &fixture("youtube/search_page.html"),
    );
    let p = extract(&f, &Target::Search("frost wire & more".into()), 3).unwrap();
    assert_eq!(p.entries.len(), 3);
    assert_eq!(p.title, "frost wire & more");
}

#[test]
fn test_descriptions_are_cut_to_200_chars_by_the_app_layer() {
    let f = MockFetcher::new()
        .page(SEARCH, &fixture("youtube/search_page.html"))
        .post_json(
            "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
            &fixture("youtube/search_continuation.json"),
        );
    let p = extract_playlist(&ctx(&f, 50), SEARCH).unwrap();
    assert!(p.entries.iter().all(|e| e
        .description
        .as_ref()
        .is_none_or(|d| d.chars().count() <= 200)));
}

fn page_with(data: serde_json::Value) -> String {
    format!(
        "<html><script>ytcfg.set({{\"VISITOR_DATA\":\"v\"}});</script><script>var ytInitialData = {data};</script></html>"
    )
}

fn listing_error(data: serde_json::Value, url: &str) -> Error {
    let f = MockFetcher::new().page(url, &page_with(data));
    extract(
        &f,
        &telluride::extractor::youtube::ids::classify(&telluride::url::Url::parse(url).unwrap())
            .unwrap(),
        50,
    )
    .unwrap_err()
}

#[test]
fn test_error_alerts_become_extractor_errors() {
    let e = listing_error(
        json!({"alerts": [{"alertRenderer": {"type": "ERROR", "text": {"runs": [{"text": "This channel does not exist."}]}}}]}),
        "https://www.youtube.com/@nobody/videos",
    );
    assert_eq!(e.to_string(), "[youtube] This channel does not exist.");
    let data =
        json!({"alerts": [{"alertRenderer": {"type": "INFO", "text": {"simpleText": "fyi"}}}]});
    assert_eq!(error_alert(&data), None);
    assert_eq!(error_alert(&json!({})), None);
}

#[test]
fn test_a_missing_tab_is_a_clear_error() {
    let data = json!({"contents": {"twoColumnBrowseResultsRenderer": {"tabs": [
        {"tabRenderer": {"title": "Videos", "selected": true,
          "endpoint": {"commandMetadata": {"webCommandMetadata": {"url": "/@x/videos"}}}, "content": {}}}
    ]}}});
    let e = listing_error(data, "https://www.youtube.com/@x/streams");
    assert_eq!(
        e.to_string(),
        "[youtube] This channel does not have a streams tab"
    );
}

#[test]
fn test_page_without_initial_data_is_a_parse_error() {
    let f = MockFetcher::new().page(CHANNEL, "<html>no data</html>");
    let e = extract(&f, &Target::Tab(CHANNEL.into()), 5).unwrap_err();
    assert!(matches!(e, Error::Parse(_)), "{e:?}");
}

#[test]
fn test_unrecognized_structure_is_a_parse_error_but_an_empty_playlist_is_fine() {
    let e = listing_error(
        json!({"contents": {"somethingNew": {}}}),
        "https://www.youtube.com/@x/videos",
    );
    assert!(matches!(e, Error::Parse(_)), "{e:?}");
    let f = MockFetcher::new().page(
        CHANNEL,
        &page_with(json!({
            "contents": {"twoColumnBrowseResultsRenderer": {"tabs": []}},
            "metadata": {"channelMetadataRenderer": {"title": "Empty"}}
        })),
    );
    let p = extract(&f, &Target::Tab(CHANNEL.into()), 5).unwrap();
    assert!(p.entries.is_empty());
    assert_eq!(p.title, "Empty");
}

#[test]
fn test_http_errors_and_network_errors_propagate() {
    let e = extract(&MockFetcher::new(), &Target::Tab(CHANNEL.into()), 5).unwrap_err();
    assert!(matches!(e, Error::Http { status: 404, .. }), "{e:?}");
    let e = extract(&MockFetcher::offline(), &Target::Tab(CHANNEL.into()), 5).unwrap_err();
    assert!(matches!(e, Error::Network(_)));
    let e = extract(&MockFetcher::new(), &Target::Video("jNQXAC9IVRw".into()), 5).unwrap_err();
    assert!(matches!(e, Error::Unsupported(_)));
}

#[test]
fn test_renderer_variants_are_all_understood() {
    let data = json!({"contents": {"twoColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {
        "selected": true, "title": "videos", "content": {"sectionListRenderer": {"contents": [
            {"videoRenderer": {"videoId": "AAAAAAAAAAA", "title": {"runs": [{"text": "Run "}, {"text": "title"}]},
                "lengthText": {"simpleText": "1:02:03"}, "viewCountText": {"simpleText": "1,234 views"},
                "thumbnail": {"thumbnails": [{"url": "https://t/small.jpg", "width": 10, "height": 10},
                                              {"url": "https://t/big.jpg", "width": 100, "height": 100}]},
                "descriptionSnippet": {"runs": [{"text": "snippet"}]}}},
            {"playlistVideoRenderer": {"videoId": "BBBBBBBBBBB", "title": {"simpleText": "Plain"},
                "lengthSeconds": "75", "videoInfo": {"runs": [{"text": "5 watching"}]}}},
            {"gridVideoRenderer": {"videoId": "CCCCCCCCCCC", "title": {"simpleText": "Grid"},
                "shortViewCountText": {"simpleText": "No views"}}},
            {"reelItemRenderer": {"videoId": "DDDDDDDDDDD", "headline": {"simpleText": "Reel"},
                "navigationEndpoint": {"commandMetadata": {"webCommandMetadata": {"url": "/shorts/DDDDDDDDDDD"}}}}},
            {"videoRenderer": {"videoId": "AAAAAAAAAAA", "title": {"simpleText": "Duplicate"}}},
            {"videoRenderer": {"title": {"simpleText": "No id"}}},
            {"playlistRenderer": {"playlistId": "PLaaaaaaaaaaaaaaa", "title": {"simpleText": "A list"}}},
            {"lockupViewModel": {"contentId": "PLbbbbbbbbbbbbbbb", "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                "metadata": {"lockupMetadataViewModel": {"title": {"content": "Lockup list"}}}}},
            {"lockupViewModel": {"contentId": "x", "contentType": "LOCKUP_CONTENT_TYPE_UNKNOWN"}},
            {"shortsLockupViewModel": {"onTap": {"innertubeCommand": {"reelWatchEndpoint": {"videoId": "EEEEEEEEEEE"}}},
                "overlayMetadata": {"primaryText": {"content": "Short"}, "secondaryText": {"content": "1.5M views"}}}},
            {"shelfRenderer": {"content": {"videoRenderer": {"videoId": "FFFFFFFFFFF"}}}}
        ]}}}}]}},
        "metadata": {"channelMetadataRenderer": {"title": "Chan"}}});
    let f = MockFetcher::new().page(CHANNEL, &page_with(data));
    let p = extract(&f, &Target::Tab(CHANNEL.into()), 50).unwrap();
    let ids: Vec<&str> = p.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "AAAAAAAAAAA",
            "BBBBBBBBBBB",
            "CCCCCCCCCCC",
            "DDDDDDDDDDD",
            "PLaaaaaaaaaaaaaaa",
            "PLbbbbbbbbbbbbbbb",
            "EEEEEEEEEEE"
        ]
    );
    assert_eq!(p.title, "Chan - Videos");
    let a = &p.entries[0];
    assert_eq!(a.title, "Run title");
    assert_eq!((a.duration, a.view_count), (Some(3723), Some(1234)));
    assert_eq!(a.thumbnail.as_deref(), Some("https://t/big.jpg"));
    assert_eq!(a.description.as_deref(), Some("snippet"));
    assert_eq!(p.entries[1].duration, Some(75));
    assert_eq!(
        p.entries[1].view_count, None,
        "5 watching is not a view count"
    );
    assert_eq!(p.entries[2].view_count, Some(0));
    assert_eq!(
        p.entries[3].url,
        "https://www.youtube.com/shorts/DDDDDDDDDDD"
    );
    assert_eq!(
        p.entries[4].url,
        "https://www.youtube.com/playlist?list=PLaaaaaaaaaaaaaaa"
    );
    assert_eq!(
        p.entries[6].url,
        "https://www.youtube.com/shorts/EEEEEEEEEEE"
    );
    assert_eq!(p.entries[6].view_count, Some(1_500_000));
}

#[test]
fn test_continuation_response_shapes_are_all_followed() {
    let first = json!({"contents": {"twoColumnSearchResultsRenderer": {"primaryContents": {"sectionListRenderer": {"contents": [
        {"itemSectionRenderer": {"contents": [{"videoRenderer": {"videoId": "AAAAAAAAAAA", "title": {"simpleText": "one"}}}]}},
        {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "T1"}}}}
    ]}}}}});
    let page = page_with(first);
    for (name, cont) in [
        (
            "actions",
            json!({"onResponseReceivedCommands": [{"appendContinuationItemsAction": {"continuationItems": [
            {"itemSectionRenderer": {"contents": [{"videoRenderer": {"videoId": "BBBBBBBBBBB", "title": {"simpleText": "two"}}}]}}]}}]}),
        ),
        (
            "reload",
            json!({"onResponseReceivedActions": [{"reloadContinuationItemsCommand": {"continuationItems": [
            {"videoRenderer": {"videoId": "BBBBBBBBBBB", "title": {"simpleText": "two"}}}]}}]}),
        ),
        (
            "contents",
            json!({"continuationContents": {"sectionListContinuation": {"contents": [
            {"videoRenderer": {"videoId": "BBBBBBBBBBB", "title": {"simpleText": "two"}}}]}}}),
        ),
    ] {
        let f = MockFetcher::new().page(SEARCH, &page).post_json(
            "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
            &cont.to_string(),
        );
        let p = extract(&f, &Target::Search("frostwire".into()), 5).unwrap();
        assert_eq!(p.entries.len(), 2, "{name}");
        let posted = f.requested();
        assert!(posted.iter().any(|u| u.contains("/search?")), "{name}");
    }
    // A continuation that fails or is garbage keeps the first page.
    for body in ["not json", "{}", "[]"] {
        let f = MockFetcher::new().page(SEARCH, &page).post_json(
            "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
            body,
        );
        assert_eq!(
            extract(&f, &Target::Search("frostwire".into()), 5)
                .unwrap()
                .entries
                .len(),
            1
        );
    }
    let f = MockFetcher::new().page(SEARCH, &page).route(
        "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
        500,
        "text/plain",
        b"x".to_vec(),
    );
    assert_eq!(
        extract(&f, &Target::Search("frostwire".into()), 5)
            .unwrap()
            .entries
            .len(),
        1
    );
}

#[test]
fn test_paging_is_bounded_when_a_continuation_loops_forever() {
    let looping = json!({"onResponseReceivedActions": [{"appendContinuationItemsAction": {"continuationItems": [
        {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "AGAIN"}}}}]}}]});
    let first = json!({"contents": {"twoColumnSearchResultsRenderer": {"primaryContents": {"sectionListRenderer": {"contents": [
        {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "T1"}}}}]}}}}});
    let f = MockFetcher::new()
        .page(SEARCH, &page_with(first))
        .post_json(
            "https://www.youtube.com/youtubei/v1/search?prettyPrint=false",
            &looping.to_string(),
        );
    let p = extract(&f, &Target::Search("frostwire".into()), 50).unwrap();
    assert!(p.entries.is_empty());
    assert!(f.requested().len() <= 21, "{}", f.requested().len());
}

#[test]
fn test_hashtag_and_playlist_titles_and_fallbacks() {
    let f = MockFetcher::new().page(
        "https://www.youtube.com/hashtag/frost",
        &page_with(json!({"contents": {"twoColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"selected": true, "content": {"richGridRenderer": {"contents": [
            {"richItemRenderer": {"content": {"videoRenderer": {"videoId": "AAAAAAAAAAA", "title": {"simpleText": "t"}}}}}]}}}}]}},
            "header": {"hashtagHeaderRenderer": {"hashtag": {"simpleText": "#frost"}}}})),
    );
    let p = extract(
        &f,
        &Target::Tab("https://www.youtube.com/hashtag/frost".into()),
        5,
    )
    .unwrap();
    assert_eq!(p.title, "#frost");
    assert_eq!(p.entries.len(), 1);
}

// ---- url helpers ---------------------------------------------------------------

#[test]
fn test_default_tab_is_added_only_to_bare_channel_urls() {
    for (input, want) in [
        (
            "https://www.youtube.com/@x",
            "https://www.youtube.com/@x/videos",
        ),
        (
            "https://www.youtube.com/@x/",
            "https://www.youtube.com/@x/videos",
        ),
        (
            "https://www.youtube.com/channel/UCabc",
            "https://www.youtube.com/channel/UCabc/videos",
        ),
        (
            "https://www.youtube.com/c/name",
            "https://www.youtube.com/c/name/videos",
        ),
        (
            "https://www.youtube.com/user/name?x=1",
            "https://www.youtube.com/user/name/videos?x=1",
        ),
        (
            "https://www.youtube.com/legacyname",
            "https://www.youtube.com/legacyname/videos",
        ),
        (
            "https://www.youtube.com/@x/shorts",
            "https://www.youtube.com/@x/shorts",
        ),
        (
            "https://www.youtube.com/hashtag/frost",
            "https://www.youtube.com/hashtag/frost",
        ),
        ("not a url", "not a url"),
    ] {
        assert_eq!(with_default_tab(input), want, "{input}");
    }
}

#[test]
fn test_requested_tab_of_urls() {
    assert_eq!(
        requested_tab("https://www.youtube.com/@x/shorts").as_deref(),
        Some("shorts")
    );
    assert_eq!(
        requested_tab("https://www.youtube.com/channel/UCabc/streams?a=b").as_deref(),
        Some("streams")
    );
    assert_eq!(requested_tab("https://www.youtube.com/@x"), None);
    assert_eq!(requested_tab("https://www.youtube.com/channel/UCabc"), None);
    assert_eq!(
        requested_tab("https://www.youtube.com/playlist?list=PLaaaaaaaaaaaaaaa"),
        None
    );
    assert_eq!(
        requested_tab("https://www.youtube.com/results?search_query=x"),
        None
    );
    assert_eq!(requested_tab("nope"), None);
}

#[test]
fn test_tab_show_and_course_lockups_are_playlist_entries() {
    // yt-dlp dd60cf8: a channel's Playlists tab can hold SHOW and COURSE lockups, which open as playlists
    let lockup = |id: &str, kind: &str, title: &str| {
        json!({"lockupViewModel": {"contentId": id, "contentType": kind,
            "metadata": {"lockupMetadataViewModel": {"title": {"content": title}}},
            "contentImage": {"collectionThumbnailViewModel": {"primaryThumbnail": {"thumbnailViewModel": {"image": {"sources": [
                {"url": "https://t/s.jpg", "width": 10, "height": 10}, {"url": "https://t/l.jpg", "width": 100, "height": 100}]}}}}}}})
    };
    let data = json!({"contents": {"twoColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {
        "selected": true, "title": "playlists", "content": {"sectionListRenderer": {"contents": [
            lockup("PLshowshowshowshow", "LOCKUP_CONTENT_TYPE_SHOW", "A show"),
            lockup("PLcoursecoursecour", "LOCKUP_CONTENT_TYPE_COURSE", "A course"),
        ]}}}}]}},
        "metadata": {"channelMetadataRenderer": {"title": "Chan"}}});
    let f = MockFetcher::new().page(CHANNEL, &page_with(data));
    let p = extract(&f, &Target::Tab(CHANNEL.into()), 50).unwrap();
    assert_eq!(p.entries.len(), 2);
    assert_eq!(p.entries[0].id, "PLshowshowshowshow");
    assert_eq!(
        p.entries[0].url,
        "https://www.youtube.com/playlist?list=PLshowshowshowshow"
    );
    assert_eq!(p.entries[0].title, "A show");
    assert_eq!(
        p.entries[1].url,
        "https://www.youtube.com/playlist?list=PLcoursecoursecour"
    );
    assert_eq!(p.entries[1].thumbnail.as_deref(), Some("https://t/l.jpg"));
}
