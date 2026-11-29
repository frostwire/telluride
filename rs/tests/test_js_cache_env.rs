//! `TELLURIDE_CACHE_DIR` overrides the OS cache location. This test owns its
//! process (one test per file) because it changes the environment.
#![cfg(feature = "js")]

use telluride::js::{default_cache_dir, ChallengeCache};

#[test]
fn test_cache_dir_environment_override_is_honoured_and_usable() {
    let dir = std::env::temp_dir().join(format!("telluride-env-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("TELLURIDE_CACHE_DIR", &dir);
    assert_eq!(default_cache_dir(), Some(dir.clone()));
    let cache = ChallengeCache::system();
    cache.store("n", "k", &serde_json::json!("v"));
    assert!(dir.join("youtube/n/k.json").is_file());
    std::env::set_var("TELLURIDE_CACHE_DIR", "");
    assert_ne!(default_cache_dir(), Some(dir.clone()), "empty means unset");
    let _ = std::fs::remove_dir_all(dir);
}
