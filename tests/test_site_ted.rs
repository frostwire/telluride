//! TED extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::ted::{next_data, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const TALK: &str = "https://www.ted.com/talks/sir_ken_robinson_do_schools_kill_creativity";

fn video(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Info, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    match extract(&ctx, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

fn page_with(video_data: &str) -> String {
    format!(
        r#"<title>x</title><meta property="og:image" content="https://i.example/og.jpg?w=1"><meta property="og:description" content="OG desc"><meta property="video:duration" content="1:05"><script id="__NEXT_DATA__" type="application/json">{{"props":{{"pageProps":{{"videoData":{video_data}}}}}}}</script>"#
    )
}

#[test]
fn test_ted_suitable_matrix() {
    for ok in [
        TALK,
        "https://www.ted.com/talks/lang/es/some_talk-1",
        "https://embed.ted.com/talks/janet_stovall_how_to_get_serious",
        "https://embed-ssl.ted.com/talks/x",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.ted.com/",
        "https://www.ted.com/playlists/171/the_most_popular_talks_of_all",
        "https://www.ted.com/series/small_thing_big_idea",
        "https://ted.com/talks/x",
        "https://www.tedx.com/talks/x",
        "https://example.com/https://www.ted.com/talks/x",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_ted_talk_from_fixture() {
    let f = MockFetcher::new().page(TALK, &fixture("sites/ted/sir_ken.html"));
    let i = video(&f, TALK).unwrap();
    assert_eq!(i.id, "66");
    assert_eq!(i.title, "Do schools kill creativity?");
    assert_eq!(i.uploader.as_deref(), Some("Sir Ken Robinson"));
    assert_eq!(i.duration, Some(1151));
    assert_eq!(i.upload_date.as_deref(), Some("20060627"));
    assert_eq!(i.view_count, Some(80_834_458));
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://pe.tedcdn.com/images/ted/0fa21bf9f73bd5815bf7fcc9f95682ff4e80c6db_2400x1800.jpg")
    );
    let ids: Vec<(&str, Option<&str>)> = i
        .formats
        .iter()
        .map(|f| (f.format_id.as_str(), f.protocol.as_deref()))
        .collect();
    assert_eq!(
        ids,
        [("hls", Some("m3u8_native")), ("h264-1200k", Some("https"))]
    );
    assert_eq!(i.formats[1].tbr, Some(1200.0));
    assert!(i.formats[1].url.ends_with("-1200k.mp4"));
}

#[test]
fn test_ted_embed_url_is_rewritten_to_the_talk_page() {
    let f = MockFetcher::new().page(TALK, &fixture("sites/ted/sir_ken.html"));
    let i = video(
        &f,
        "https://embed.ted.com/talks/sir_ken_robinson_do_schools_kill_creativity",
    )
    .unwrap();
    assert_eq!(i.id, "66");
    assert_eq!(
        f.requested()[0],
        TALK,
        "the embed host is rewritten to the talk page"
    );
}

#[test]
fn test_ted_audio_download_and_og_fallbacks() {
    let page = page_with(
        r#"{"id":7,"title":"T","audioDownload":"https://a.example/t.mp3","videoPlayerData":{"resources":{"h264":[{"file":"https://v.example/x.mp4"},{"bitrate":5}]}}}"#,
    );
    let f = MockFetcher::new().page(TALK, &page);
    let i = video(&f, TALK).unwrap();
    assert_eq!(i.id, "7");
    assert_eq!(i.duration, Some(65), "falls back to og video:duration");
    assert_eq!(i.description.as_deref(), Some("OG desc"));
    assert_eq!(i.thumbnail.as_deref(), Some("https://i.example/og.jpg"));
    let audio = i.formats.iter().find(|f| f.format_id == "audio").unwrap();
    assert_eq!((audio.vcodec.as_str(), audio.ext.as_str()), ("none", "mp3"));
    assert!(i.formats.iter().any(|f| f.format_id == "h264-nonek"));
}

#[test]
fn test_ted_external_youtube_talk_is_delegated() {
    let page = page_with(
        r#"{"id":"9","title":"T","videoPlayerData":{"external":{"service":"YouTube","code":"abc123"}}}"#,
    );
    let f = MockFetcher::new().page(TALK, &page);
    let _ = video(&f, TALK);
    assert!(
        f.requested()
            .contains(&"https://www.youtube.com/watch?v=abc123".to_string()),
        "{:?}",
        f.requested()
    );
    let page = page_with(
        r#"{"id":"9","title":"T","videoPlayerData":{"external":{"service":"Other","uri":"https://other.example/v.mp4"}}}"#,
    );
    let f = MockFetcher::new().page(TALK, &page);
    let i = video(&f, TALK).unwrap();
    assert_eq!(i.formats[0].url, "https://other.example/v.mp4");
}

#[test]
fn test_ted_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, TALK),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(TALK, "<html>no data</html>");
    assert!(video(&f, TALK).unwrap_err().to_string().contains("next.js"));
    let f = MockFetcher::new().page(TALK, &page_with("null"));
    assert!(video(&f, TALK)
        .unwrap_err()
        .to_string()
        .contains("talk data"));
    let f = MockFetcher::new().page(TALK, &page_with(r#"{"title":"T"}"#));
    assert!(video(&f, TALK).unwrap_err().to_string().contains("talk id"));
    let f = MockFetcher::new().page(
        TALK,
        &page_with(r#"{"id":1,"title":"T","videoPlayerData":{}}"#),
    );
    assert!(video(&f, TALK)
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let og_title = r#"<meta property="og:title" content="OG title"><meta property="og:image""#;
    let page = page_with(
        r#"{"id":1,"videoPlayerData":{"resources":{"h264":[{"file":"https://v.example/a.mp4"}]}}}"#,
    )
    .replace(r#"<meta property="og:image""#, og_title);
    let f = MockFetcher::new().page(TALK, &page);
    assert_eq!(
        video(&f, TALK).unwrap().title,
        "OG title",
        "title falls back to og:title"
    );
    assert!(next_data(r#"<script id="__NEXT_DATA__">{bad</script>"#).is_none());
}

#[test]
fn test_ted_rejects_foreign_url() {
    let f = MockFetcher::new();
    let ctx = Context {
        fetcher: &f,
        max_entries: 1,
    };
    assert!(EXTRACTOR
        .extract(&ctx, &Url::parse("https://example.com/").unwrap())
        .is_err());
}

#[test]
#[ignore = "live network"]
fn test_ted_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, TALK).unwrap();
    assert_eq!(i.id, "66");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, &f.protocol))
            .collect::<Vec<_>>()
    );
    assert!(i.formats.iter().any(|f| f.format_id.starts_with("h264")));
}

#[test]
fn test_ted_self_referencing_external_page_stops_after_three_hops() {
    let page = page_with(&format!(
        r#"{{"id":"9","title":"T","videoPlayerData":{{"external":{{"service":"Other","uri":"{TALK}"}}}}}}"#
    ));
    let f = MockFetcher::new().page(TALK, &page);
    let e = video(&f, TALK).unwrap_err();
    assert!(
        e.to_string()
            .contains("Too many embedded-page redirections"),
        "{e}"
    );
    assert_eq!(
        f.requested().len(),
        4,
        "the page itself plus three delegated fetches"
    );
    // The counter is restored: the next extraction starts from zero again.
    let f = MockFetcher::new().page(TALK, &fixture("sites/ted/sir_ken.html"));
    assert_eq!(video(&f, TALK).unwrap().id, "66");
}

#[test]
fn test_ted_hls_renditions_get_progressive_twins() {
    let page = page_with(
        r#"{"id":5,"title":"T","videoPlayerData":{"resources":{"hls":{"stream":"https://h.example/m.m3u8"},"h264":[{"file":"https://v.example/talk-1200k.mp4","bitrate":1200}]}}}"#,
    );
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=450000,RESOLUTION=640x360,CODECS=\"avc1.42001e\"\nhttps://h.example/450k.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=950000,RESOLUTION=1280x720,CODECS=\"avc1.64001f\"\nhttps://h.example/950k.m3u8\n";
    let f = MockFetcher::new()
        .page(TALK, &page)
        .page("https://h.example/m.m3u8", master)
        .page("https://v.example/talk-450k.mp4", "");
    let i = video(&f, TALK).unwrap();
    let twin = i
        .formats
        .iter()
        .find(|f| f.format_id.starts_with("http-"))
        .expect("a progressive twin");
    assert_eq!(twin.url, "https://v.example/talk-450k.mp4");
    assert_eq!(twin.height, Some(360));
    assert_eq!(twin.protocol.as_deref(), Some("https"));
    assert_eq!(
        i.formats
            .iter()
            .filter(|f| f.format_id.starts_with("http-"))
            .count(),
        1,
        "950k does not exist"
    );
}
