//! Facebook extractor: matching, recorded-page extraction (checked against
//! yt-dlp's answer for the same pages), the other delivery shapes, failure
//! paths and a live smoke test.

mod common;
use common::{fixture, MockFetcher};
use serde_json::json;
use telluride::error::Error;
use telluride::extractor::facebook::EXTRACTOR;
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const WATCH: &str = "https://www.facebook.com/watch/?v=647537299265662";
const CNN: &str = "https://www.facebook.com/cnn/videos/10155529876156509/";
const REEL: &str = "https://www.facebook.com/reel/1195289147628387";
const REEL_PAGE: &str = "https://www.facebook.com/watch/?v=1195289147628387&_rdr";

fn extracted(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Extracted, Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract(&ctx, url)
}

fn video(f: &dyn telluride::http::Fetcher, url: &str) -> Result<Info, Error> {
    match extracted(f, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

fn suitable(u: &str) -> bool {
    EXTRACTOR.suitable(&Url::parse(u).unwrap())
}

fn recorded(url: &str, fixture_name: &str) -> MockFetcher {
    MockFetcher::new().page(
        url,
        &fixture(&format!("sites/facebook/{fixture_name}.html")),
    )
}

/// A page whose only content is one relay data block carrying `media`.
fn page_with(media: serde_json::Value) -> String {
    let block = json!({"require": [["RelayPrefetchedStreamCache", "next", [], ["k", {"__bbox": {"result": {"data": {
        "video": {"story": {"attachments": [{"media": media}]}}, "playable_url": null
    }}}}]]]});
    format!(
        r#"<html><head><title>Some video | Facebook</title></head><body><script type="application/json" data-sjs>{block}</script></body></html>"#
    )
}

fn playable(extra: serde_json::Value) -> serde_json::Value {
    let mut m = json!({"__typename": "Video", "id": "42", "videoDeliveryLegacyFields": {}});
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    m
}

/// `(format_id, width, height, vcodec, acodec, tbr)`
type Expected<'a> = (
    &'a str,
    Option<u32>,
    Option<u32>,
    &'a str,
    &'a str,
    Option<f64>,
);

fn assert_formats(i: &Info, expected: &[Expected<'_>]) {
    let got: Vec<_> = i
        .formats
        .iter()
        .map(|f| {
            (
                f.format_id.as_str(),
                f.width,
                f.height,
                f.vcodec.as_str(),
                f.acodec.as_str(),
                f.tbr,
            )
        })
        .collect();
    assert_eq!(got, expected);
    for f in &i.formats {
        // browser User-Agents are rate limited; big files need ranged requests
        assert_eq!(
            f.http_headers.get("User-Agent").map(String::as_str),
            Some("facebookexternalhit/1.1"),
            "{}",
            f.format_id
        );
        assert_eq!(f.http_chunk_size, Some(250 << 20), "{}", f.format_id);
    }
}

#[test]
fn test_facebook_suitable_matrix() {
    for ok in [
        "https://www.facebook.com/watch/?v=647537299265662",
        "https://www.facebook.com/watch?v=647537299265662",
        "https://www.facebook.com/watch/live/?v=1823658634322275",
        "https://m.facebook.com/watch/?v=1195289147628387&_rdr",
        "https://www.facebook.com/video.php?v=637842556329505&fref=nf",
        "https://www.facebook.com/video/video.php?v=1",
        "https://www.facebook.com/photo.php?v=1",
        "https://www.facebook.com/video/embed?video_id=1",
        "https://www.facebook.com/cnn/videos/10155529876156509/",
        "https://www.facebook.com/ChristyClarkForBC/videos/vb.22819070941/10153870694020942/?type=2&theater",
        "https://zh-hk.facebook.com/peoplespower/videos/1135894589806027/",
        "https://www.facebook.com/100033620354545/videos/106560053808006/",
        "https://www.facebook.com/maxlayn/posts/10153807558977570",
        "https://www.facebook.com/attn/posts/pfbid0j1Czf2gGDVqeQ8KiMLFm3pWN8GxsQmeRrVhimWDzMuKQoR8r4b1knNsejELmUgyhl",
        "https://m.facebook.com/story.php?story_fbid=1035862816472149&id=116132035111903",
        "https://www.facebook.com/permalink.php?story_fbid=pfbid0fqQuVEQyXRa9Dp4RcaTR14KHU3uULHV1EK7eckNXSH63JMuoALsAvVCJ97zAGitil&id=100068861234290",
        "https://www.facebook.com/groups/1024490957622648/permalink/1396382447100162/",
        "https://www.facebook.com/groups/1645456212344334/posts/3737828833107051/",
        "https://www.facebook.com/groups/1513990329015294/posts/d41d8cd9/2013209885760000/?app=fbl",
        "https://m.facebook.com/events/1509582499515440",
        "https://www.facebook.com/watchparty/211641140192478",
        "http://www.facebook.com/watch/?v=1",
        // reels, embeds and share links
        "https://www.facebook.com/reel/1195289147628387",
        "https://web.facebook.com/reel/1195289147628387/?s=tab",
        "https://www.facebook.com/plugins/video.php?href=https%3A%2F%2Fwww.facebook.com%2Fgov.sg%2Fvideos%2F10154383743583686%2F&show_text=0&width=560",
        "https://www.facebook.com/plugins/video.php?href=https://www.facebook.com/gov.sg/videos/10154383743583686/&show_text=0",
        "https://fb.watch/abc123_XYZ/",
        "https://www.facebook.com/share/v/1AS8x5E3Nw/",
        "https://www.facebook.com/share/r/1AS8x5E3Nw/",
        "https://www.facebook.com/share/p/1AS8x5E3Nw/",
        "https://www.facebook.com/share/1AS8x5E3Nw/",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://www.facebook.com/",
        "https://www.facebook.com/cnn",
        "https://www.facebook.com/cnn/videos/",
        "https://www.facebook.com/cnn/videos/abc/",
        "https://www.facebook.com/watch/",
        "https://www.facebook.com/watch/?v=abc",
        "https://www.facebook.com/marketplace/item/123/",
        "https://www.facebook.com/groups/123/",
        "https://www.facebook.com/reel/",
        "https://www.facebook.com/reel/abc",
        "https://www.facebook.com/plugins/video.php?width=560",
        "https://a.b.facebook.com/watch/?v=1",
        "https://evilfacebook.com/watch/?v=1",
        "https://facebook.com.evil.example/watch/?v=1",
        "https://fb.watch/",
        "https://notfb.watch/abc/",
        "ftp://www.facebook.com/watch/?v=1",
        "https://www.instagram.com/reel/C8x5kXlRYPr/",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
}

#[test]
fn test_facebook_watch_page_matches_yt_dlp() {
    let i = video(&recorded(WATCH, "watch_647537299265662"), WATCH).unwrap();
    // FrostWire shows "Cloud:" + `extractor`: yt-dlp's IE_NAME is lower case here.
    assert_eq!(i.extractor, "facebook");
    assert_eq!(i.extractor_key, "Facebook");
    assert_eq!(i.id, "647537299265662");
    assert_eq!(i.webpage_url, WATCH);
    assert_eq!(
        i.title,
        "Padre enseña a su hijo a cómo bañar un recién nacido junto con su gato y se hace viral, mirá el video 😍"
    );
    assert!(i
        .description
        .as_deref()
        .unwrap()
        .starts_with("Padre enseña a su hijo"));
    assert_eq!(i.uploader.as_deref(), Some("InfoPico"));
    assert_eq!(i.upload_date.as_deref(), Some("20201116"));
    assert_eq!(i.duration, Some(136));
    assert_eq!(i.view_count, Some(19_581_440));
    assert!(i
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://scontent-den2-1.xx.fbcdn.net/"));
    assert_formats(
        &i,
        &[
            (
                "946537014817549a",
                None,
                None,
                "none",
                "mp4a.40.5",
                Some(45.517),
            ),
            ("sd", None, None, "unknown", "unknown", None),
            ("hd", None, None, "unknown", "unknown", None),
            (
                "741818234911414v",
                Some(360),
                Some(640),
                "vp09.00.21.08.00.01.01.01.00",
                "none",
                Some(284.697),
            ),
            (
                "1608140083210422v",
                Some(540),
                Some(960),
                "vp09.00.30.08.00.01.01.01.00",
                "none",
                Some(685.614),
            ),
            (
                "2101075653735394v",
                Some(720),
                Some(1280),
                "vp09.00.31.08.00.01.01.01.00",
                "none",
                Some(1211.968),
            ),
        ],
    );
}

#[test]
fn test_facebook_page_video_matches_yt_dlp() {
    let i = video(&recorded(CNN, "video_10155529876156509"), CNN).unwrap();
    assert_eq!(i.id, "10155529876156509");
    assert_eq!(i.title, "Holocaust survivor becomes US citizen");
    assert_eq!(i.uploader.as_deref(), Some("CNN"));
    assert_eq!(i.upload_date.as_deref(), Some("20161030"));
    assert_eq!(i.duration, Some(44));
    assert_eq!(i.view_count, Some(744_245));
    assert!(i
        .description
        .as_deref()
        .unwrap()
        .starts_with("She survived the holocaust"));
    assert_formats(
        &i,
        &[
            (
                "1406037693452367a",
                None,
                None,
                "none",
                "mp4a.40.29",
                Some(49.237),
            ),
            ("sd", None, None, "unknown", "unknown", None),
            ("hd", None, None, "unknown", "unknown", None),
            (
                "1740195447241844v",
                Some(360),
                Some(360),
                "vp09.00.21.08.01.02.02.02.00",
                "none",
                Some(348.76),
            ),
            (
                "1740195463908509v",
                Some(540),
                Some(540),
                "vp09.00.30.08.01.02.02.02.00",
                "none",
                Some(823.768),
            ),
            (
                "1740195453908510v",
                Some(720),
                Some(720),
                "vp09.00.30.08.01.02.02.02.00",
                "none",
                Some(1358.794),
            ),
            (
                "1740195457241843v",
                Some(1080),
                Some(1080),
                "vp09.00.40.08.01.02.02.02.00",
                "none",
                Some(1872.083),
            ),
        ],
    );
}

#[test]
fn test_facebook_reel_goes_through_the_watch_page_and_keeps_the_page_title() {
    let f = recorded(REEL_PAGE, "reel_1195289147628387");
    let i = video(&f, REEL).unwrap();
    assert_eq!(f.requested(), [REEL_PAGE]);
    assert_eq!(i.id, "1195289147628387");
    // yt-dlp hands the reel to FacebookIE as the m. watch URL, and reports that
    assert_eq!(
        i.webpage_url,
        "https://m.facebook.com/watch/?v=1195289147628387&_rdr"
    );
    assert_eq!(i.extractor, "facebook");
    assert!(
        i.title
            .contains(" reactions | When your trying to help your partner out"),
        "{}",
        i.title
    );
    assert!(i.title.ends_with("| Beast Camp Training"), "{}", i.title);
    assert_eq!(i.uploader.as_deref(), Some("Beast Camp Training"));
    assert_eq!(i.upload_date.as_deref(), Some("20211121"));
    assert_eq!(i.duration, Some(10));
    assert_eq!(i.view_count, Some(435));
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["sd", "hd", "1417507216490308v", "1417507223156974v"]);
}

#[test]
fn test_facebook_plugin_embed_and_share_links_delegate() {
    let f = recorded(
        "https://www.facebook.com/gov.sg/videos/10154383743583686/",
        "video_10155529876156509",
    );
    let i = video(
        &f,
        "https://www.facebook.com/plugins/video.php?href=https%3A%2F%2Fwww.facebook.com%2Fgov.sg%2Fvideos%2F10154383743583686%2F&show_text=0&width=560",
    )
    .unwrap();
    assert_eq!(i.extractor, "facebook");
    assert_eq!(
        i.webpage_url,
        "https://www.facebook.com/gov.sg/videos/10154383743583686/"
    );

    for share in [
        "https://fb.watch/abc123_XYZ/",
        "https://www.facebook.com/share/v/1AS8x5E3Nw/",
        "https://www.facebook.com/share/r/1AS8x5E3Nw/",
    ] {
        let f = recorded(CNN, "video_10155529876156509").redirect(share, CNN);
        let i = video(&f, share).unwrap();
        assert_eq!(i.id, "10155529876156509", "{share}");
        // without it, a browser's User-Agent gets a 400 instead of the redirect
        let sent = f.request_headers(share);
        assert_eq!(sent.len(), 1, "{share}");
        assert_eq!(
            sent[0].get("Sec-Fetch-Mode").map(String::as_str),
            Some("navigate"),
            "{share}"
        );
    }
    // a share link that goes nowhere must not loop
    let f = MockFetcher::new().page("https://fb.watch/abc/", "<html></html>");
    assert!(matches!(
        video(&f, "https://fb.watch/abc/"),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn test_facebook_progressive_hls_and_dash_delivery_response() {
    let mpd = r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" mediaPresentationDuration="PT10S"><Period><AdaptationSet mimeType="video/mp4"><Representation id="v1" bandwidth="500000" width="640" height="360" codecs="avc1.4d401e"><BaseURL>https://cdn.example/v1.mp4</BaseURL><SegmentBase indexRange="0-100"><Initialization range="0-50"/></SegmentBase></Representation></AdaptationSet></Period></MPD>"#;
    let media = playable(json!({
        "videoDeliveryLegacyFields": null,
        "name": "Delivery response",
        "savable_description": {"text": "About it"},
        "publish_time": 1_700_000_000,
        "length_in_second": 12.4,
        "thumbnailImage": {"uri": "https://cdn.example/t.jpg"},
        "videoDeliveryResponseFragment": {"videoDeliveryResponseResult": {
            "dash_manifests": [{"manifest_xml": mpd}],
            "progressive_urls": [
                {"progressive_url": "https://cdn.example/sd.mp4", "metadata": {"quality": "SD"}},
                {"progressive_url": "https://cdn.example/hd.mp4", "metadata": {"quality": "HD"}},
                {"metadata": {"quality": "HD"}}
            ],
            "hls_playlist_urls": [{"hls_playlist_url": "https://cdn.example/master.m3u8"}]
        }}
    }));
    let f = MockFetcher::new()
        .page(WATCH, &page_with(media))
        .page(
            "https://cdn.example/master.m3u8",
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=1280x720,CODECS=\"avc1.4d401f,mp4a.40.2\"\nhi.m3u8\n",
        );
    let i = video(&f, WATCH).unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|x| x.format_id.as_str()).collect();
    for want in ["v1", "sd", "hd"] {
        assert!(ids.contains(&want), "{want} in {ids:?}");
    }
    assert!(ids.iter().any(|x| x.starts_with("hls-")), "{ids:?}");
    // progressive files rank below real renditions
    let pos = |id: &str| ids.iter().position(|x| *x == id).unwrap();
    assert!(pos("sd") < pos("v1"), "{ids:?}");
    assert_eq!(i.upload_date.as_deref(), Some("20231114"));
    assert_eq!(i.duration, Some(12));
    assert_eq!(i.thumbnail.as_deref(), Some("https://cdn.example/t.jpg"));
    assert_eq!(i.description.as_deref(), Some("About it"));
    // the page title is a fallback only after the video's own name... but the
    // page <title> wins like yt-dlp's merge order (webpage info first)
    assert_eq!(i.title, "Some video");
}

#[test]
fn test_facebook_legacy_urls_and_dash_manifest_url() {
    let media = playable(json!({
        "videoDeliveryLegacyFields": {
            "playable_url": "https://cdn.example/legacy_sd.mp4",
            "playable_url_quality_hd": "https://cdn.example/legacy_hd.mp4",
            "browser_native_sd_url": "https://cdn.example/native_sd.mp4",
            "playable_url_dash": "https://cdn.example/manifest.mpd"
        }
    }));
    let mpd = r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011"><Period><AdaptationSet mimeType="audio/mp4"><Representation id="a1" bandwidth="48000" codecs="mp4a.40.2"><BaseURL>https://cdn.example/a1.mp4</BaseURL><SegmentBase indexRange="0-100"><Initialization range="0-50"/></SegmentBase></Representation></AdaptationSet></Period></MPD>"#;
    let f = MockFetcher::new()
        .page(WATCH, &page_with(media))
        .page("https://cdn.example/manifest.mpd", mpd);
    let i = video(&f, WATCH).unwrap();
    let urls: Vec<&str> = i.formats.iter().map(|x| x.url.as_str()).collect();
    for u in [
        "https://cdn.example/legacy_sd.mp4",
        "https://cdn.example/legacy_hd.mp4",
        "https://cdn.example/native_sd.mp4",
    ] {
        assert!(urls.contains(&u), "{u} in {urls:?}");
    }
    assert!(i.formats.iter().any(|x| x.format_id == "a1"));
}

#[test]
fn test_facebook_reel_story_uses_the_playback_video() {
    let block = json!({"require": [["RelayPrefetchedStreamCache", "next", [], ["k", {"__bbox": {"result": {"data": {
        "video": {"id": "7", "creation_story": {"short_form_video_context": {
            "playback_video": {"id": "7", "videoDeliveryLegacyFields": {"browser_native_hd_url": "https://cdn.example/reel.mp4"}, "playable_duration_in_ms": 4500},
            "video_owner": {"name": "Reel Owner", "id": "9"}
        }}}, "playable_url": null
    }}}}]]]});
    let page = format!(
        r#"<html><head><meta property="og:title" content="Cool reel | Reel Owner" /></head><body><script data-sjs>{block}</script></body></html>"#
    );
    let f = MockFetcher::new().page(WATCH, &page);
    let i = video(&f, WATCH).unwrap();
    assert_eq!(i.formats.len(), 1);
    assert_eq!(i.formats[0].url, "https://cdn.example/reel.mp4");
    assert_eq!(i.duration, Some(5));
}

#[test]
fn test_facebook_several_videos_in_one_post_make_a_playlist() {
    let block = json!({"require": [["RelayPrefetchedStreamCache", "next", [], ["k", {"__bbox": {"result": {"data": {
        "video": {"story": {"attachments": [
            {"media": {"__typename": "Video", "id": "1", "name": "One", "videoDeliveryLegacyFields": {"browser_native_sd_url": "https://cdn.example/1.mp4"}}},
            {"media": {"__typename": "Video", "id": "2", "name": "Two", "videoDeliveryLegacyFields": {"browser_native_sd_url": "https://cdn.example/2.mp4"}}},
            {"media": {"__typename": "Photo", "id": "3"}}
        ]}}, "playable_url": null
    }}}}]]]});
    let page = format!("<html><body><script data-sjs>{block}</script></body></html>");
    let f = MockFetcher::new().page(WATCH, &page);
    let Extracted::Playlist(p) = extracted(&f, WATCH).unwrap() else {
        panic!("expected a playlist")
    };
    let ids: Vec<&str> = p.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["1", "2"]);
    assert_eq!(p.entries[0].title, "One");
    assert_eq!(p.extractor, "facebook");
}

#[test]
fn test_facebook_untitled_video_gets_yt_dlps_placeholder_title() {
    let media = playable(
        json!({"videoDeliveryLegacyFields": {"browser_native_sd_url": "https://cdn.example/x.mp4"}}),
    );
    let page = page_with(media).replace("<title>Some video | Facebook</title>", "");
    let i = video(&MockFetcher::new().page(WATCH, &page), WATCH).unwrap();
    // the page metadata names the video by the id in the URL, as yt-dlp does
    assert_eq!(i.title, "Facebook video #647537299265662");
}

#[test]
fn test_facebook_failure_messages() {
    let err = |body: &str| {
        video(&MockFetcher::new().page(WATCH, body), WATCH)
            .unwrap_err()
            .to_string()
    };
    assert!(
        err(r#"<div class="uiInterstitialContent x"><div>This content isn't available right now</div></div>"#)
            .contains(r#"The video is not available, Facebook said: "This content isn't available right now""#)
    );
    assert!(err(r#"<form id="login_form"></form>"#)
        .contains("This video is only available for registered users"));
    assert!(
        err("<p>You must log in to continue</p>").contains("only available for registered users")
    );
    assert!(err(r#"<script>{"is_age_gated":true}</script>"#)
        .contains("This video is age-restricted and requires authentication"));
    assert!(err("<html><body>nothing</body></html>").contains("No video found"));
    assert!(err("").contains("No video found"));
    // relay data without any playable stream
    let page = page_with(json!({"__typename": "Video", "id": "42"}));
    assert!(err(&page).contains("No video formats found"));
}

#[test]
fn test_facebook_malformed_input_is_an_error_not_a_panic() {
    for body in [
        "<script data-sjs>{</script>",
        r#"<script data-sjs>{"dash_manifest":</script>"#,
        r#"<script data-sjs>{"require":"dash_manifest"}</script>"#,
        r#"<script data-sjs>{"require":[["RelayPrefetchedStreamCache",1,[],[2]]]} "dash_manifest"</script>"#,
        r#"<script data-sjs>{"dash_manifest":[[[[[[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]]]]]]}</script>"#,
    ] {
        let f = MockFetcher::new().page(WATCH, body);
        assert!(video(&f, WATCH).is_err(), "{body}");
    }
    // a manifest that is not XML contributes nothing
    let media =
        playable(json!({"videoDeliveryLegacyFields": {"dash_manifest_xml_string": "not xml"}}));
    let f = MockFetcher::new().page(WATCH, &page_with(media));
    assert!(video(&f, WATCH).is_err());
    assert!(matches!(
        video(&MockFetcher::offline(), WATCH),
        Err(Error::Network(_))
    ));
    assert!(matches!(
        video(&MockFetcher::new(), WATCH),
        Err(Error::Http { status: 404, .. })
    ));
}

/// Live: a public CNN video. Skipped by default; Facebook changes its pages often.
#[test]
#[ignore = "network"]
fn test_facebook_live_public_video() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, CNN).unwrap();
    assert_eq!(i.id, "10155529876156509");
    assert!(i.formats.iter().any(|x| x.height.is_some()));
}
