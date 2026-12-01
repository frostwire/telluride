//! Playlists an extractor leaves unexpanded beside plain files (Pornhub's): the core fetches them
//! only when a plain file turns out dead, so the common case spends no round trip on them.

mod common;
use common::{fixture, MockFetcher};
use telluride::app::extract_video;
use telluride::extractor::{extract, Context};
use telluride::http::Fetcher;
use telluride::model::{Extracted, Info};

const PAGE: &str = "https://www.pornhub.com/view_video.php?viewkey=ph5a1b2c3d4e5f6";
const GET_MEDIA: &str = "https://www.pornhub.com/video/get_media?s=eyJrIjoiMSJ9&v=ph5a1b2c3d4e5f6";
const HLS_720: &str = "https://hv-h.phncdn.com/hls/videos/202507/27/17288605/720P_4000K_17288605.mp4/master.m3u8?h=abc&e=1796019238&f=1";
const HLS_240: &str = "https://hv-h.phncdn.com/hls/videos/202507/27/17288605/240P_1000K_17288605.mp4/master.m3u8?h=def&e=1796019238&f=1";

fn site() -> MockFetcher {
    MockFetcher::new()
        .page(PAGE, &fixture("sites/pornhub/video.html"))
        .route(
            GET_MEDIA,
            200,
            "application/json",
            fixture("sites/pornhub/get_media.json").into_bytes(),
        )
        .route(
            HLS_720,
            200,
            "application/vnd.apple.mpegurl",
            fixture("sites/pornhub/master.m3u8").into_bytes(),
        )
        .route(
            HLS_240,
            200,
            "application/vnd.apple.mpegurl",
            fixture("sites/pornhub/master_240.m3u8").into_bytes(),
        )
}

/// The plain file links the extractor offers.
fn plain_links() -> Vec<String> {
    let f = site();
    let ctx = Context {
        fetcher: &f,
        max_entries: 50,
    };
    let Extracted::Video(info) = extract(&ctx, PAGE).unwrap() else {
        panic!("not a video")
    };
    let urls: Vec<String> = info
        .formats
        .iter()
        .filter(|x| telluride::probe::is_direct(x))
        .map(|x| x.url.clone())
        .collect();
    assert!(urls.len() >= 2, "{urls:?}");
    urls
}

/// The site with every plain file answering `status` except those in `alive`.
fn site_with_files(status: u16, alive: &[String]) -> MockFetcher {
    let mut f = site();
    for u in plain_links() {
        let ok = alive.contains(&u);
        f = f.route(
            &u,
            if ok { 206 } else { status },
            "video/mp4",
            if ok { vec![0] } else { Vec::new() },
        );
    }
    f
}

fn run(f: &dyn Fetcher) -> Result<Info, telluride::error::Error> {
    let ctx = Context {
        fetcher: f,
        max_entries: 50,
    };
    extract_video(&ctx, PAGE)
}

fn playlists_fetched(f: &MockFetcher) -> usize {
    f.requested()
        .iter()
        .filter(|u| u.contains("master.m3u8"))
        .count()
}

#[test]
fn test_live_plain_files_spend_no_round_trip_on_playlists() {
    let f = site_with_files(410, &plain_links());
    let info = run(&f).unwrap();
    assert_eq!(playlists_fetched(&f), 0, "{:?}", f.requested());
    assert!(info
        .formats
        .iter()
        .all(|x| x.protocol.as_deref() != Some("m3u8_native")));
    assert!(info.formats.len() >= 2);
}

#[test]
fn test_one_dead_plain_file_brings_the_playlists_back() {
    let links = plain_links();
    let f = site_with_files(410, &links[1..]); // the first link is dead
    let info = run(&f).unwrap();
    assert!(playlists_fetched(&f) > 0, "{:?}", f.requested());
    assert!(info
        .formats
        .iter()
        .any(|x| x.protocol.as_deref() == Some("m3u8_native")));
    assert!(info
        .formats
        .iter()
        .any(|x| x.protocol.as_deref() != Some("m3u8_native")));
}

#[test]
fn test_all_plain_files_dead_still_gives_the_playlists_not_an_error() {
    let f = site_with_files(410, &[]);
    let info = run(&f).unwrap();
    assert!(!info.formats.is_empty());
    assert!(info
        .formats
        .iter()
        .all(|x| x.protocol.as_deref() == Some("m3u8_native")));
}

#[test]
fn test_deferred_playlists_never_reach_the_json() {
    let f = site_with_files(410, &plain_links());
    let info = run(&f).unwrap();
    assert!(info.deferred_playlists.is_empty());
    assert!(!serde_json::to_string(&info).unwrap().contains("deferred"));
}
