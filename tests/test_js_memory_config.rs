//! The JS heap limit is configurable (environment variable, process-wide
//! setter, per-solver) and exceeding it is an error, never an abort. One test
//! per file because it changes process-global state.
#![cfg(feature = "js")]

use telluride::js::{
    default_memory_limit, set_default_memory_limit, ChallengeKind, ChallengeRequest, Solver,
    MEMORY_LIMIT,
};

fn hog() -> String {
    "var _yt_player={};(function(g){var window=this;g.a=(function(){var a=[];while(true){a.push(new Array(100000).fill(1));}})();})(_yt_player);".into()
}

#[test]
fn test_memory_limit_precedence_and_enforcement() {
    std::env::remove_var("TELLURIDE_JS_MEMORY_MB");
    set_default_memory_limit(0);
    assert_eq!(default_memory_limit(), MEMORY_LIMIT);
    assert_eq!(MEMORY_LIMIT, 256 * 1024 * 1024);

    std::env::set_var("TELLURIDE_JS_MEMORY_MB", "96");
    assert_eq!(default_memory_limit(), 96 * 1024 * 1024);
    for bad in ["", "0", "abc", "-5"] {
        std::env::set_var("TELLURIDE_JS_MEMORY_MB", bad);
        assert_eq!(default_memory_limit(), MEMORY_LIMIT, "{bad:?}");
    }

    std::env::set_var("TELLURIDE_JS_MEMORY_MB", "96");
    set_default_memory_limit(48 * 1024 * 1024);
    assert_eq!(
        default_memory_limit(),
        48 * 1024 * 1024,
        "the setter wins over the environment"
    );

    // A new Solver picks the default up, and going over it is an Error::Js.
    let req = [ChallengeRequest {
        kind: ChallengeKind::N,
        challenges: vec!["abc".into()],
    }];
    let err = Solver::new()
        .solve(&hog(), &req)
        .expect_err("the 48 MiB limit must stop the hog");
    assert!(matches!(err, telluride::Error::Js(_)), "{err:?}");

    set_default_memory_limit(0);
    std::env::remove_var("TELLURIDE_JS_MEMORY_MB");
}
