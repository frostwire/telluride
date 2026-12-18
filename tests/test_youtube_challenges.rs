//! Solving challenges end to end with the recorded real player: cold, warm,
//! corrupt cache entries, player variants and the disk layout.
#![cfg(feature = "js")]

mod common;
mod youtube_support;

use serde_json::json;
use telluride::extractor::youtube::challenges::{
    fetch_player, needs_player_download, player_candidates, solve, Cache,
};
use telluride::extractor::youtube::formats::{
    apply_signature, build_formats, collect_challenges, ClientResponse,
};
use telluride::js::{ChallengeKind, ChallengeRequest, Solver};
use youtube_support::{real_player_js, temp_cache, RouteFetcher, PLAYER_URL_FRAGMENT};

const PLAYER_URL: &str =
    "https://www.youtube.com/s/player/b485e332/player_es6.vflset/en_US/base.js";

fn cipher_response(s: &str) -> ClientResponse {
    let url =
        "https://rr1.googlevideo.com/videoplayback?itag=140&n=6Qzc4YbjAkbUXXrn4&mime=audio%2Fmp4";
    let cipher = format!(
        "s={}&sp=sig&url={}",
        telluride::url::percent_encode(s),
        telluride::url::percent_encode(url)
    );
    ClientResponse {
        client: "web",
        body: json!({"streamingData": {"adaptiveFormats": [{
            "itag": 140, "signatureCipher": cipher, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
            "averageBitrate": 130000, "contentLength": "1000"
        }]}}),
    }
}

fn sig_input() -> String {
    // 110 characters from the URL-safe alphabet, all distinct positions matter.
    let alphabet: Vec<char> = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
        .chars()
        .collect();
    (0..110).map(|i| alphabet[i % 64]).collect()
}

fn fetcher_with_player() -> RouteFetcher {
    RouteFetcher::new().get(PLAYER_URL_FRAGMENT, 200, real_player_js())
}

#[test]
fn test_cold_solve_answers_n_and_sig_and_caches_them() {
    let (cache, dir) = temp_cache("cold");
    let r = cipher_response(&sig_input());
    let needs = collect_challenges(std::slice::from_ref(&r));
    assert!(needs.sig_lens.contains(&110) && needs.n.contains("6Qzc4YbjAkbUXXrn4"));
    assert!(needs_player_download(&cache, PLAYER_URL));
    let f = fetcher_with_player();
    let solved = solve(&f, &cache, PLAYER_URL, None, &needs);
    assert_eq!(solved.n["6Qzc4YbjAkbUXXrn4"], "k6BdrhTno6u_DQ");
    assert_eq!(solved.sig[&110].len(), 109);
    assert_eq!(f.urls().len(), 1, "one player download");
    assert!(
        !needs_player_download(&cache, PLAYER_URL),
        "preprocessed player is cached"
    );
    assert!(dir
        .join("youtube/n/b485e332-6Qzc4YbjAkbUXXrn4.json")
        .is_file());
    assert!(dir.join("youtube/sigfuncs/b485e332-110.json").is_file());

    // The signature is applied exactly as the solver's permutation says.
    let direct = Solver::new()
        .solve(
            &real_player_js(),
            &[ChallengeRequest {
                kind: ChallengeKind::Sig,
                challenges: vec![(0..110u32).filter_map(char::from_u32).collect()],
            }],
        )
        .unwrap();
    let spec: Vec<usize> = direct[0]
        .as_ref()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .chars()
        .map(|c| c as usize)
        .collect();
    assert_eq!(solved.sig[&110], spec);
    let formats = build_formats(&[r], &solved, None);
    let expected = apply_signature(&sig_input(), &spec).unwrap();
    assert!(
        formats[0].url.contains(&format!("&sig={expected}")),
        "{}",
        formats[0].url
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_warm_solve_needs_neither_network_nor_javascript() {
    let (cache, dir) = temp_cache("warm-solve");
    let needs = collect_challenges(&[cipher_response(&sig_input())]);
    let _ = solve(&fetcher_with_player(), &cache, PLAYER_URL, None, &needs);
    let offline = RouteFetcher::offline();
    let again = solve(&offline, &cache, PLAYER_URL, None, &needs);
    assert_eq!(again.n["6Qzc4YbjAkbUXXrn4"], "k6BdrhTno6u_DQ");
    assert!(again.sig.contains_key(&110));
    assert!(offline.urls().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_prefetched_player_is_used_without_downloading() {
    let (cache, dir) = temp_cache("prefetched");
    let needs = collect_challenges(&[cipher_response(&sig_input())]);
    let offline = RouteFetcher::offline();
    let solved = solve(&offline, &cache, PLAYER_URL, Some(real_player_js()), &needs);
    assert!(solved.n.contains_key("6Qzc4YbjAkbUXXrn4"));
    assert!(offline.urls().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_corrupt_cache_entries_are_re_solved() {
    let (cache, dir) = temp_cache("corrupt-solve");
    let needs = collect_challenges(&[cipher_response(&sig_input())]);
    let _ = solve(&fetcher_with_player(), &cache, PLAYER_URL, None, &needs);
    std::fs::write(
        dir.join("youtube/n/b485e332-6Qzc4YbjAkbUXXrn4.json"),
        "[1,2",
    )
    .unwrap();
    std::fs::write(
        dir.join("youtube/sigfuncs/b485e332-110.json"),
        "[\"not numbers\"]",
    )
    .unwrap();
    std::fs::write(
        dir.join("youtube/player/b485e332-ejs0.9.0.json"),
        "garbage that is not a player",
    )
    .unwrap();
    let f = fetcher_with_player();
    let solved = solve(&f, &cache, PLAYER_URL, None, &needs);
    assert_eq!(solved.n["6Qzc4YbjAkbUXXrn4"], "k6BdrhTno6u_DQ");
    assert_eq!(solved.sig[&110].len(), 109);
    assert_eq!(f.urls().len(), 1, "fell back to the real player");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_unsolvable_challenges_stay_absent() {
    let (cache, dir) = temp_cache("unsolvable");
    let mut needs = collect_challenges(&[cipher_response(&sig_input())]);
    needs.sig_lens.insert(5000); // beyond what we will ask a player for
    needs.sig_lens.insert(0);
    let solved = solve(&fetcher_with_player(), &cache, PLAYER_URL, None, &needs);
    assert!(!solved.sig.contains_key(&5000) && !solved.sig.contains_key(&0));
    assert!(solved.sig.contains_key(&110));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn test_no_player_id_means_nothing_is_solved() {
    let needs = collect_challenges(&[cipher_response(&sig_input())]);
    let solved = solve(
        &RouteFetcher::offline(),
        &Cache::disabled(),
        "https://example.com/nope.js",
        None,
        &needs,
    );
    assert!(solved.n.is_empty() && solved.sig.is_empty());
    assert!(!needs_player_download(
        &Cache::disabled(),
        "https://example.com/nope.js"
    ));
}

#[test]
fn test_nothing_to_solve_touches_nothing() {
    let f = RouteFetcher::offline();
    let solved = solve(
        &f,
        &Cache::disabled(),
        PLAYER_URL,
        None,
        &Default::default(),
    );
    assert!(solved.n.is_empty());
    assert!(f.urls().is_empty());
}

#[test]
fn test_player_candidates_prefer_the_pages_own_build_then_siblings() {
    let c = player_candidates(PLAYER_URL);
    assert_eq!(c[0], PLAYER_URL);
    assert_eq!(c.len(), 4, "{c:?}");
    assert!(c
        .iter()
        .any(|u| u.ends_with("tv-player-ias.vflset/tv-player-ias.js")));
    assert!(c
        .iter()
        .any(|u| u.ends_with("tv-player-es6.vflset/tv-player-es6.js")));
    assert!(c
        .iter()
        .any(|u| u.ends_with("player_ias.vflset/en_US/base.js")));
    let unique: std::collections::BTreeSet<_> = c.iter().collect();
    assert_eq!(unique.len(), c.len());
    assert_eq!(
        player_candidates("https://example.com/x.js"),
        ["https://example.com/x.js"]
    );
}

#[test]
fn test_player_candidates_stay_in_the_signature_timestamp_family_of_the_page_player() {
    // yt-dlp 129be0853: the `tcl` builds carry an eight-digit STS, the others five; a sibling of
    // the other family would not match the STS we send, so siblings come from the page's family.
    let tcl = "https://www.youtube.com/s/player/b485e332/player_ias_tcl.vflset/en_US/base.js";
    let c = player_candidates(tcl);
    assert_eq!(c[0], tcl);
    assert_eq!(c.len(), 4, "{c:?}");
    assert!(c.iter().all(|u| u.contains("tcl")), "{c:?}");
    assert!(c
        .iter()
        .any(|u| u.ends_with("player_es6_tcl.vflset/en_US/base.js")));
    assert!(c
        .iter()
        .any(|u| u.ends_with("tv-player-ias-tcl.vflset/tv-player-ias-tcl.js")));
    assert!(c
        .iter()
        .any(|u| u.ends_with("tv-player-es6-tcl.vflset/tv-player-es6-tcl.js")));
    // the classic family never offers a `tcl` sibling
    assert!(player_candidates(PLAYER_URL)
        .iter()
        .all(|u| !u.contains("tcl")));
}

#[test]
fn test_fetch_player_accepts_only_plausible_players() {
    let f = RouteFetcher::new()
        .get("/ok.js", 200, real_player_js())
        .get("/short.js", 200, "_yt_player")
        .get("/html.js", 200, "<html>".repeat(500))
        .get("/gone.js", 404, "nope");
    assert!(fetch_player(&f, "https://h/ok.js").is_some());
    for bad in ["short", "html", "gone", "missing"] {
        assert!(
            fetch_player(&f, &format!("https://h/{bad}.js")).is_none(),
            "{bad}"
        );
    }
    assert!(fetch_player(&RouteFetcher::offline(), "https://h/ok.js").is_none());
}

#[test]
fn test_tcl_player_uses_separate_cache_key_from_classic_build() {
    let (cache, dir) = temp_cache("tcl-cache-iso");
    let tcl_url = "https://www.youtube.com/s/player/b485e332/player_es6_tcl.vflset/en_US/base.js";
    let needs = collect_challenges(&[cipher_response(&sig_input())]);
    let f = RouteFetcher::new().get("player_es6_tcl.vflset", 200, real_player_js());
    let solved = solve(&f, &cache, tcl_url, None, &needs);
    assert!(solved.n.contains_key("6Qzc4YbjAkbUXXrn4"));
    assert!(dir
        .join(format!(
            "youtube/player/b485e332-tcl-ejs{}.json",
            telluride::js::SOLVER_VERSION
        ))
        .is_file());
    // Classic build of the same player id still sees a cold cache (no cross-family collision).
    assert!(needs_player_download(&cache, PLAYER_URL));
    assert!(!needs_player_download(&cache, tcl_url));
    let _ = std::fs::remove_dir_all(dir);
}
