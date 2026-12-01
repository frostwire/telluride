//! `api::warm_up`: with nothing to reach it must answer None and never panic.
#![cfg(feature = "js")]

mod common;
use common::MockFetcher;

#[test]
fn test_warm_up_without_a_reachable_youtube_is_none() {
    let f = MockFetcher::new();
    assert_eq!(telluride::api::warm_up(&f), None);
}

#[test]
fn test_warm_up_with_a_cached_player_downloads_nothing() {
    let dir = std::env::temp_dir().join(format!("telluride-warm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    telluride::js::set_cache_dir(&dir);
    // iframe_api names the current player; its preprocessed form is already cached
    let f = MockFetcher::new().page(
        "https://www.youtube.com/iframe_api",
        r#"var s="https:\/\/www.youtube.com\/s\/player\/abcdef12\/www-widgetapi.js";"#,
    );
    let cache = telluride::js::ChallengeCache::at(&dir);
    cache.store_text(
        "player",
        &format!("abcdef12-ejs{}", telluride::js::SOLVER_VERSION),
        "pre",
    );
    let id = telluride::api::warm_up(&f);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(id.as_deref(), Some("abcdef12"));
    assert!(
        f.requested().iter().all(|u| !u.contains("base.js")),
        "{:?}",
        f.requested()
    );
}
