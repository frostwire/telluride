//! Website text must stay within the CLI's single error line.

mod common;
use common::MockFetcher;
use telluride::app;

fn assert_error(url: &str, fetcher: &MockFetcher, expected: &str) {
    let mut out = Vec::new();
    assert_eq!(app::run(&[url.to_owned()], fetcher, &mut out), 1);
    let text = String::from_utf8(out).unwrap();
    let (_, output) = text.split_once("\n\n").unwrap();
    assert_eq!(output, format!("ERROR: {expected}\n"));
}

#[test]
fn playlist_error_cannot_control_the_terminal() {
    let url = &format!("https://example.com/bad-{}.m3u8", std::process::id());
    let playlist =
        b"#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXTINF:5,\n//\x1b]0;x\x07/a.ts\n#EXT-X-ENDLIST\n";
    let fetcher =
        MockFetcher::new().route(url, 200, "application/vnd.apple.mpegurl", playlist.to_vec());
    assert_error(
        url,
        &fetcher,
        "Unable to parse: bad URI in playlist: // ]0;x /a.ts",
    );
}

fn assert_site_error(message: &str, expected: &str) {
    let fetcher = MockFetcher::new().route(
        "https://coub.com/api/v2/coubs/abc.json",
        400,
        "application/json",
        serde_json::to_vec(&serde_json::json!({"error": message})).unwrap(),
    );
    assert_error(
        "https://coub.com/view/abc",
        &fetcher,
        &format!("[Coub] coub said: {expected}"),
    );
}

#[test]
fn site_error_cannot_forge_a_destination() {
    assert_site_error(
        "Denied\n[download] Destination: /tmp/x",
        "Denied [download] Destination: /tmp/x",
    );
}

#[test]
fn site_error_preserves_unicode() {
    assert_site_error("Vidéo indisponible 😢", "Vidéo indisponible 😢");
}

#[test]
fn site_error_replaces_each_control_with_one_space() {
    assert_site_error("a\r\nb\x7fc\u{80}d\u{9f}e", "a  b c d e");
}
