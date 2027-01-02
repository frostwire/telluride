//! Rutube extractor: matching, fixture extraction, failure paths, live smoke.

mod common;
use common::{fixture, MockFetcher};
use telluride::error::Error;
use telluride::extractor::rutube::{video_id, EXTRACTOR};
use telluride::extractor::{extract, Context, Extractor};
use telluride::model::{Extracted, Info};
use telluride::url::Url;

const ID: &str = "3eac3b4561676c17df9132a9a1e62e3e";
const BALANCER: &str = "https://bl.rutube.ru/route/3eac3b4561676c17df9132a9a1e62e3e.m3u8?x=1";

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

fn site() -> MockFetcher {
    MockFetcher::new()
        .page(
            &format!("https://rutube.ru/api/play/options/{ID}/?format=json&no_404=true"),
            &fixture("sites/rutube/options.json"),
        )
        .page(
            &format!("https://rutube.ru/api/video/{ID}/?format=json"),
            &fixture("sites/rutube/info.json"),
        )
        .page(BALANCER, &fixture("sites/rutube/master.m3u8"))
}

#[test]
fn test_rutube_suitable_matrix() {
    for ok in [
        "https://rutube.ru/video/3eac3b4561676c17df9132a9a1e62e3e/",
        "https://rutube.ru/video/private/3eac3b4561676c17df9132a9a1e62e3e/?p=abc",
        "https://rutube.ru/live/video/3eac3b4561676c17df9132a9a1e62e3e",
        "https://rutube.ru/play/embed/a10e53b86e8f349080f718582ce4c661",
        "https://rutube.ru/video/embed/6722881?vk_puid37=&vk_puid38=",
        "https://rutube.ru/play/embed/8083783",
    ] {
        assert!(suitable(ok), "{ok}");
    }
    for bad in [
        "https://rutube.ru/",
        "https://rutube.ru/channel/123/",
        "https://rutube.ru/video/short/",
        "https://notrutube.ru/video/3eac3b4561676c17df9132a9a1e62e3e/",
        "https://rutube.com/video/3eac3b4561676c17df9132a9a1e62e3e/",
    ] {
        assert!(!suitable(bad), "{bad}");
    }
    assert_eq!(
        video_id(&Url::parse("https://rutube.ru/play/embed/8083783").unwrap()),
        Some(("8083783".into(), true))
    );
}

#[test]
fn test_rutube_video_from_fixtures() {
    let i = video(
        &site(),
        "https://rutube.ru/video/3eac3b4561676c17df9132a9a1e62e3e/",
    )
    .unwrap();
    assert_eq!(i.id, ID);
    assert_eq!(i.title, "Раненный кенгуру забежал в аптеку");
    assert_eq!(i.uploader.as_deref(), Some("NTDRussian"));
    assert_eq!(i.duration, Some(81));
    assert_eq!(i.upload_date.as_deref(), Some("20131016"));
    assert_eq!(i.view_count, Some(12220));
    let mut ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        ["default-662-0", "default-662-1", "m3u8-662-0", "m3u8-662-1"]
    );
    assert!(i
        .formats
        .iter()
        .all(|f| f.height == Some(368) && f.protocol.as_deref() == Some("m3u8_native")));
}

#[test]
fn test_rutube_numeric_embed_is_resolved_through_the_options_api() {
    let f = MockFetcher::new()
        .page(
            "https://rutube.ru/api/play/options/6722881/?format=json&no_404=true&vk_puid37=&vk_puid38=",
            &fixture("sites/rutube/options.json"),
        )
        .page(
            &format!("https://rutube.ru/api/video/{ID}/?format=json&vk_puid37=&vk_puid38="),
            &fixture("sites/rutube/info.json"),
        )
        .page(BALANCER, &fixture("sites/rutube/master.m3u8"));
    let i = video(
        &f,
        "https://rutube.ru/video/embed/6722881?vk_puid37=&vk_puid38=",
    )
    .unwrap();
    assert_eq!(
        i.id, ID,
        "the effective video id replaces the numeric embed id"
    );
}

#[test]
fn test_rutube_private_token_and_concurrent_manifests() {
    let opts = r#"{"video_balancer":{"balancer":"https://c.example/master.m3u8","direct":"https://c.example/v.mp4","bad":5},"live_streams":{"hls":[{"url":"https://c.example/live.m3u8"},{}]}}"#;
    let f = MockFetcher::new()
        .page(
            &format!("https://rutube.ru/api/play/options/{ID}/?format=json&no_404=true&p=tok"),
            opts,
        )
        .page(
            &format!("https://rutube.ru/api/video/{ID}/?format=json&p=tok"),
            r#"{"id":"abc","title":"T"}"#,
        );
    let f = common::ManifestFetcher::new(
        f.page(
            "https://c.example/master.m3u8",
            &fixture("sites/rutube/master.m3u8"),
        ),
        2,
    );
    let i = video(
        &f,
        &format!("https://rutube.ru/video/private/{ID}/?p=tok&format=xml"),
    )
    .unwrap();
    assert_eq!(i.id, "abc");
    let ids: Vec<&str> = i.formats.iter().map(|f| f.format_id.as_str()).collect();
    assert_eq!(ids, ["hls", "direct", "balancer-662-0", "balancer-662-1"]);
    f.assert_overlap();
}

#[test]
fn test_rutube_failure_paths() {
    let f = MockFetcher::new();
    assert!(matches!(
        video(&f, &format!("https://rutube.ru/video/{ID}/")),
        Err(Error::Http { status: 404, .. })
    ));
    let f = MockFetcher::new().page(
        &format!("https://rutube.ru/api/play/options/{ID}/?format=json&no_404=true"),
        "<html>",
    );
    assert!(matches!(
        video(&f, &format!("https://rutube.ru/video/{ID}/")),
        Err(Error::Parse(_))
    ));
    let f = MockFetcher::new()
        .page(
            &format!("https://rutube.ru/api/play/options/{ID}/?format=json&no_404=true"),
            "{}",
        )
        .page(
            &format!("https://rutube.ru/api/video/{ID}/?format=json"),
            r#"{"id":"x"}"#,
        );
    assert!(video(&f, &format!("https://rutube.ru/video/{ID}/"))
        .unwrap_err()
        .to_string()
        .contains("title"));
    let f = MockFetcher::new()
        .page(
            &format!("https://rutube.ru/api/play/options/{ID}/?format=json&no_404=true"),
            "{}",
        )
        .page(
            &format!("https://rutube.ru/api/video/{ID}/?format=json"),
            r#"{"id":"x","title":"T"}"#,
        );
    assert!(video(&f, &format!("https://rutube.ru/video/{ID}/"))
        .unwrap_err()
        .to_string()
        .contains("No video formats"));
    let f = MockFetcher::new().page(
        "https://rutube.ru/api/play/options/77/?format=json&no_404=true",
        "{}",
    );
    assert!(video(&f, "https://rutube.ru/play/embed/77")
        .unwrap_err()
        .to_string()
        .contains("embedded"));
}

#[test]
fn test_rutube_blocking_rule_surfaces_the_message_the_site_gives() {
    // With `no_404=true` the options API answers a blocked video with a JSON `blocking_rule` detail
    // (and a 200) instead of a bare 404: its first language title is the reason to show.
    let blocked = r#"{"detail":{"type":"blocking_rule","languages":[{"title":"Video is not available in your country"}]}}"#;
    let f = MockFetcher::new()
        .page(
            &format!("https://rutube.ru/api/play/options/{ID}/?format=json&no_404=true"),
            blocked,
        )
        .page(
            &format!("https://rutube.ru/api/video/{ID}/?format=json"),
            r#"{"id":"x","title":"T"}"#,
        );
    let err = video(&f, &format!("https://rutube.ru/video/{ID}/"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Video is not available in your country"),
        "{err}"
    );

    // no title in the rule: the generic wording
    let f = MockFetcher::new()
        .page(
            &format!("https://rutube.ru/api/play/options/{ID}/?format=json&no_404=true"),
            r#"{"detail":{"type":"blocking_rule"}}"#,
        )
        .page(
            &format!("https://rutube.ru/api/video/{ID}/?format=json"),
            r#"{"id":"x","title":"T"}"#,
        );
    let err = video(&f, &format!("https://rutube.ru/video/{ID}/"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Request is blocked for unknown reasons"),
        "{err}"
    );

    // the numeric embed route resolves through the same options call
    let f = MockFetcher::new().page(
        "https://rutube.ru/api/play/options/77/?format=json&no_404=true",
        blocked,
    );
    let err = video(&f, "https://rutube.ru/play/embed/77")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Video is not available in your country"),
        "{err}"
    );
}

#[test]
fn test_rutube_rejects_foreign_url() {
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
fn test_rutube_live() {
    let f = telluride::http::UreqFetcher::new(false);
    let i = video(&f, &format!("https://rutube.ru/video/{ID}/")).unwrap();
    assert_eq!(i.title, "Раненный кенгуру забежал в аптеку");
    eprintln!(
        "{:?}",
        i.formats
            .iter()
            .map(|f| (&f.format_id, f.height))
            .collect::<Vec<_>>()
    );
    assert!(!i.formats.is_empty());
}
