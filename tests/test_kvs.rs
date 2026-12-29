//! KVS (Kernel Video Sharing, kt_player) pages through the generic extractor.
//! Expected values come from yt-dlp's own `_kvs_get_real_url` / `_extract_kvs`.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::{extract, Context};
use telluride::kvs;
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const JUSTPORN: &str =
    "https://www.justporn.com/video/21670/juniper-ren-blows-and-gets-plowed-by-an-older-man/?asgtbndr=1";
const DEMO: &str = "https://kvs-demo.test/video/5123/some-and-title/";

fn video(fetcher: &MockFetcher, url: &str) -> Result<Info, Error> {
    let ctx = Context {
        fetcher,
        max_entries: 50,
    };
    match extract(&ctx, url)? {
        Extracted::Video(i) => Ok(*i),
        Extracted::Playlist(_) => panic!("unexpected playlist"),
    }
}

/// The license token and the hash permutation, against yt-dlp's values.
#[test]
fn test_license_token_and_real_url_match_yt_dlp() {
    let tok = kvs::license_token("$536827617710883").unwrap();
    assert_eq!(
        tok,
        [
            6, 4, 7, 9, 7, 0, 2, 6, 9, 1, 5, 0, 6, 0, 5, 4, 0, 5, 4, 9, 0, 9, 4, 0, 1, 6, 2, 2, 2,
            8, 8, 2
        ]
    );
    assert_eq!(
        kvs::real_url(
            "function/0/https://www.example-kvs.com/get_file/1/0123456789abcdef0123456789abcdef/30000/30001/30001_720p.mp4/?br=1",
            "$536827617710883"
        )
        .as_deref(),
        Some("https://www.example-kvs.com/get_file/1/74f6d50a456980f3ebbedc73ac219281/30000/30001/30001_720p.mp4/?br=1")
    );
    // a 16 digit code gives a 36 entry token
    assert_eq!(
        kvs::real_url(
            "function/0/https://k.test/get_file/9/aabbccddeeff00112233445566778899/1/2/x.mp4/?a=b&c=d",
            "$7105928364017582"
        )
        .as_deref(),
        Some("https://k.test/get_file/9/0ef0c92e5759f71a43812acbb43d8d66/1/2/x.mp4/?a=b&c=d")
    );
    // not obfuscated: returned as is
    assert_eq!(
        kvs::real_url("https://a.test/get_file/1/x.mp4/", "$536827617710883").as_deref(),
        Some("https://a.test/get_file/1/x.mp4/")
    );
}

/// Untrusted input never panics: a short or non-numeric license, or a path too short to hold
/// the hash, gives no URL instead.
#[test]
fn test_bad_license_codes_and_paths_are_none_not_a_panic() {
    assert!(kvs::license_token("").is_none());
    assert!(kvs::license_token("$12ab").is_none());
    assert!(kvs::license_token("$1").is_none());
    // too short a token for the 32 swaps
    assert!(kvs::real_url(
        "function/0/https://k.test/get_file/1/aabbccddeeff00112233445566778899/1/x.mp4/",
        "$12345678"
    )
    .is_none());
    // a path without the hash segment
    assert!(kvs::real_url("function/0/https://k.test/x.mp4", "$536827617710883").is_none());
    // a hash segment shorter than 32
    assert!(kvs::real_url(
        "function/0/https://k.test/get_file/1/abc/1/x.mp4/",
        "$536827617710883"
    )
    .is_none());
}

/// A real recording of justporn.com: plain `get_file` URLs with an access token, 480p and 720p.
#[test]
fn test_justporn_page_gives_the_flashvars_formats() {
    let f = MockFetcher::new().page(JUSTPORN, &fixture("kvs/justporn_page.html"));
    let i = video(&f, JUSTPORN).unwrap();
    assert_eq!(i.id, "21670");
    assert_eq!(i.title, "Juniper Ren Blows And Gets Plowed By An Older Man");
    assert_eq!(i.extractor_key, "Generic");
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://c847a9a666.mjedge.net/contents/videos_screenshots/21000/21670/preview.jpg")
    );
    assert_eq!(i.duration, Some(18 * 60 + 12));
    let ids: Vec<&str> = i.formats.iter().map(|x| x.format_id.as_str()).collect();
    assert_eq!(ids, ["480p", "720p"], "worst to best");
    assert_eq!(i.formats[0].height, Some(480));
    assert_eq!(i.formats[1].height, Some(720));
    assert_eq!(
        i.formats[1].width, None,
        "yt-dlp does not read video_alt_url_size either"
    );
    assert_eq!(
        i.formats[1].url,
        "https://www.justporn.com/get_file/5/142bd7e9bda374c396b7249fc4dd7f9c/21000/21670/21670_720p.mp4/?v-acctoken=NTY0fDIwODM0fDB8MzcxZjA4MmNjMWZjMzZhNTRlMjRjMTVjNTc0Yzg1ZDI0c106909ffe1929a"
    );
    for x in &i.formats {
        assert_eq!(x.ext, "mp4");
        assert_eq!(x.protocol.as_deref(), Some("https"));
        assert_eq!(
            x.http_headers.get("Referer").map(String::as_str),
            Some(JUSTPORN),
            "the page, as yt-dlp sends it"
        );
    }
    // the JSON-LD contentUrl (no token: it redirects to an ip-limit video) is not offered
    assert!(i
        .formats
        .iter()
        .all(|x| !x.url.contains("21670_720p.mp4/\"")));
    assert_eq!(f.requested().len(), 1, "one page request, nothing else");
}

/// `function/0/` URLs decoded with the license code, a plain one, and one without `get_file`.
#[test]
fn test_obfuscated_urls_are_decoded_like_yt_dlp() {
    let f = MockFetcher::new().page(DEMO, &fixture("kvs/kvs_obfuscated.html"));
    let i = video(&f, DEMO).unwrap();
    assert_eq!(i.id, "5123");
    let got: Vec<(&str, &str)> = i
        .formats
        .iter()
        .map(|x| (x.format_id.as_str(), x.url.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("360p", "https://cdn.kvs.test/get_file/2/b2c9cf74aea8f03665d581e0734b129dff/5000/5123/5123.mp4/"),
            ("480p", "https://cdn.kvs.test/get_file/2/4d36308b51570fc99a2a7e1f8cb4ed62/5000/5123/5123_480p.mp4/?br=1"),
            ("1080p", "https://cdn.kvs.test/get_file/2/aaaabbbbccccddddeeeeffff00001111/5000/5123/5123_1080p.mp4/"),
        ]
    );
    // protocol-relative thumbnail takes the page's scheme
    assert_eq!(
        i.thumbnail.as_deref(),
        Some("https://cdn.kvs.test/contents/videos_screenshots/5000/5123/preview.jpg")
    );
    // quotes, escapes and braces inside flashvars strings survive
    assert_eq!(i.title, "Some & Title with a 'quote' and { brace");
}

/// The `kt_player.swf?v=` call is detected without the script tag, and an `/embed/` page works.
#[test]
fn test_embed_page_is_handled_like_a_watch_page() {
    let embed = "https://kvs-demo.test/embed/5123";
    let f = MockFetcher::new().page(embed, &fixture("kvs/kvs_obfuscated.html"));
    let i = video(&f, embed).unwrap();
    assert_eq!(i.formats.len(), 3);
    assert_eq!(
        i.formats[0].http_headers.get("Referer").map(String::as_str),
        Some(embed)
    );
}

/// Detection: both player markers, and only them.
#[test]
fn test_detection() {
    assert!(kvs::is_kvs_page(
        r#"<script type="text/javascript" src="https://x.test/player/kt_player.js?v=1.8.7"></script>"#
    ));
    assert!(kvs::is_kvs_page(
        "kt_player('kt_player', 'https://x.test/player/kt_player.swf?v=5.5.1', '100%', '100%', flashvars);"
    ));
    assert!(!kvs::is_kvs_page(
        "<html><body>kt_player is mentioned</body></html>"
    ));
    assert!(!kvs::is_kvs_page(""));
}

/// A KVS page with no usable stream falls back to the generic scraping, and a page that is not
/// KVS at all is untouched.
#[test]
fn test_failure_pages() {
    let no_flashvars = r#"<html><head><title>T</title></head><body>
        <script src="https://x.test/player/kt_player.js?v=1.8.7"></script></body></html>"#;
    let f = MockFetcher::new().page(DEMO, no_flashvars);
    assert!(matches!(video(&f, DEMO), Err(Error::Unsupported(_))));

    let no_get_file = r#"<html><head><title>T</title></head><body>
        <script src="https://x.test/player/kt_player.js?v=1.8.7"></script>
        <script>var flashvars = { video_id: '1', license_code: '$536827617710883',
          video_url: 'https://x.test/other.mp4' };</script></body></html>"#;
    let f = MockFetcher::new().page(DEMO, no_get_file);
    assert!(matches!(video(&f, DEMO), Err(Error::Unsupported(_))));

    // an undecodable `function/0/` URL is dropped, the plain one stays
    let mixed = r#"<html><head><title>T</title></head><body>
        <script src="https://x.test/player/kt_player.js?v=1.8.7"></script>
        <script>var flashvars = { video_id: '1', license_code: '$12',
          video_url: 'function/0/https://x.test/get_file/1/aabbccddeeff00112233445566778899/1/a.mp4/',
          video_url_text: '480p',
          video_alt_url: 'https://x.test/get_file/1/aabbccddeeff00112233445566778899/1/b.mp4/',
          video_alt_url_text: '720p' };</script></body></html>"#;
    let f = MockFetcher::new().page(DEMO, mixed);
    let i = video(&f, DEMO).unwrap();
    assert_eq!(i.formats.len(), 1);
    assert_eq!(i.formats[0].format_id, "720p");

    // a page without the player behaves as before
    let plain = r#"<html><head><title>T</title></head><body><p>nothing</p></body></html>"#;
    let f = MockFetcher::new().page(DEMO, plain);
    assert!(matches!(video(&f, DEMO), Err(Error::Unsupported(_))));
}

/// Formats without a resolution in their text or URL are kept and rank above the sized ones, as
/// yt-dlp's `quality: 1` does.
#[test]
fn test_format_without_a_resolution_gets_quality_one() {
    let page = r#"<html><head><title>T</title></head><body>
        <script src="https://x.test/player/kt_player.js?v=1.8.7"></script>
        <script>var flashvars = { video_id: '1', license_code: '$536827617710883',
          video_url: 'https://x.test/get_file/1/aabbccddeeff00112233445566778899/1/a.mp4/',
          video_url_text: 'Low',
          video_alt_url: 'https://x.test/get_file/1/aabbccddeeff00112233445566778899/1/b_720p.mp4/',
          video_alt_url_text: '720p' };</script></body></html>"#;
    let f = MockFetcher::new().page(DEMO, page);
    let i = video(&f, DEMO).unwrap();
    let ids: Vec<&str> = i.formats.iter().map(|x| x.format_id.as_str()).collect();
    assert_eq!(ids, ["720p", "Low"]);
    assert_eq!(i.formats[1].height, None);
}

/// A relative `get_file` URL is resolved against the page.
#[test]
fn test_relative_urls_resolve_against_the_page() {
    let page = r#"<html><head><title>T</title></head><body>
        <script src="/player/kt_player.js?v=1.8.7"></script>
        <script src="https://x.test/player/kt_player.js?v=1.8.7"></script>
        <script>var flashvars = { video_id: '1', license_code: '$536827617710883',
          video_url: '/get_file/1/aabbccddeeff00112233445566778899/1/a_480p.mp4/',
          video_url_text: '480p' };</script></body></html>"#;
    let f = MockFetcher::new().page(DEMO, page);
    let i = video(&f, DEMO).unwrap();
    assert_eq!(
        i.formats[0].url,
        "https://kvs-demo.test/get_file/1/aabbccddeeff00112233445566778899/1/a_480p.mp4/"
    );
    let _ = Url::parse(DEMO).unwrap();
}

fn player_video(markup: &str, fields: &str) -> Info {
    let page = format!(
        r#"<html>{markup}<script src="{DEMO}kt_player.js?v=1.8.7"></script>
        <script>var flashvars = {{
            video_url: '/get_file/1/a.mp4/', {fields}}};</script></html>"#
    );
    video(&MockFetcher::new().page(DEMO, &page), DEMO).unwrap()
}

#[test]
fn test_player_title_escapes() {
    for (literal, expected) in [
        (r"A \ud83d\ude00 B", "A 😀 B"),
        (r"\u00e9\xe9", "éé"),
        (r"\uD83D", "�"),
        (r"\ude00", "�"),
        (r"\ud83d\u0041", "�A"),
        (r"\ud83d\ud83d\ude00", "�😀"),
        (r"\u+041", "+041"),
        (r"\u12zz", "12zz"),
        (r"\u123é", "123é"),
        (r"\u12", "u12"),
    ] {
        let info = player_video("", &format!("video_title: '{literal}'"));
        assert_eq!(info.title, expected, "{literal}");
    }
}

#[test]
fn test_player_fields_after_nested_values_and_non_pairs() {
    let info = player_video(
        "",
        r#"options: [1, {video_title: 'ignored', label: 'a\',b'}], 'skip' + 1,
           video_id: 42, video_url_text: '1920x1080',
           video_alt_url: '/get_file/1/b.mp4/', video_alt_url_text: '4k'"#,
    );
    assert_eq!(info.id, "42");
    assert_eq!(info.title, "42");
    let sizes: Vec<_> = info.formats.iter().map(|f| (f.width, f.height)).collect();
    assert_eq!(sizes, [(Some(1920), Some(1080)), (None, Some(2160))]);
}

#[test]
fn test_player_title_falls_back_to_heading_then_page_title() {
    let heading = player_video("<title>Page</title><h1>Video: A &amp; B</h1>", "");
    assert_eq!(heading.title, "A & B");
    let page = player_video("<title>Video: Page</title>", "");
    assert_eq!(page.title, "Page");
}

/// Live: needs network; run with `cargo test -- --ignored`.
#[test]
#[ignore = "live network"]
fn test_live_justporn() {
    let f = telluride::http::UreqFetcher::new(false);
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    let Extracted::Video(i) = extract(&ctx, JUSTPORN).unwrap() else {
        panic!("playlist")
    };
    assert!(i.formats.iter().any(|x| x.height == Some(720)));
}
