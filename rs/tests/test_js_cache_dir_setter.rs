//! `set_cache_dir` (what the JNI `init` calls) beats the environment and the
//! platform default, and an empty path clears it. This test owns its process
//! (one test per file) because the setting is global.
#![cfg(feature = "js")]

use telluride::js::{default_cache_dir, set_cache_dir, ChallengeCache};

#[test]
fn test_set_cache_dir_wins_over_the_environment_and_can_be_cleared() {
    let env_dir = std::env::temp_dir().join(format!("telluride-env-{}", std::process::id()));
    let app_dir = std::env::temp_dir().join(format!("telluride-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&app_dir);
    std::env::set_var("TELLURIDE_CACHE_DIR", &env_dir);
    assert_eq!(default_cache_dir(), Some(env_dir.clone()));

    set_cache_dir(&app_dir);
    assert_eq!(default_cache_dir(), Some(app_dir.clone()));
    ChallengeCache::system().store("n", "k", &serde_json::json!("v"));
    assert!(app_dir.join("youtube/n/k.json").is_file());

    set_cache_dir("");
    assert_eq!(
        default_cache_dir(),
        Some(env_dir),
        "empty restores the fallback"
    );
    let _ = std::fs::remove_dir_all(app_dir);
}
