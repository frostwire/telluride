//! Solving the `n` and `sig` challenges of the video website stream URLs.
//!
//! # What is being solved
//!
//! * The **`n` parameter** of a stream URL is a throttling challenge: googlevideo serves a
//!   URL whose `n` was not transformed by the player's own JavaScript at a crawl or answers
//!   403. The transformation lives in the obfuscated player script (`base.js`).
//! * A **`signatureCipher`** stream has no URL, only a scrambled signature `s`; the player
//!   script holds the permutation that unscrambles it. All signatures of one length share one
//!   permutation, so the solver is asked once per length and the result is kept as an index
//!   list ([`Solved::sig`]).
//!
//! # How
//!
//! [`solve`] first answers from the disk cache ([`Cache`]): solved `n` values and signature
//! permutations are keyed by player id, so a repeat run needs no player at all. Whatever is
//! still missing goes to the embedded QuickJS solver ([`crate::js`]):
//!
//! 1. with the **preprocessed player** of an earlier run (the solver's own digest of
//!    `base.js`, keyed by player id and solver version): no parse, about 0.2 s;
//! 2. otherwise with the **raw player**, downloaded ([`fetch_player`]) from the URL the page
//!    named, then the `es6` and TV variants of the same player ([`player_candidates`], as the
//!    classic `player_ias` build does not run in the sandbox). A cold solve takes about
//!    2.3 s, after which the preprocessed form is cached and only the last three are kept.
//!
//! The solver never fails the extraction: unsolved challenges stay absent from the result and
//! the caller drops their formats. Failures of the solver itself (memory limit, deadline) are
//! contained in [`crate::js`] and read here as "no answer". Answers that the player marks
//! with its own failure prefix (`enhanced_except_`) are discarded rather than cached.
//!
//! Without the `js` feature there is no solver and no cache: [`Cache`] is a stub that stores
//! nothing and [`solve`] returns an empty [`Solved`].
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::youtube::challenges::{player_candidates, player_url_for_id};
//!
//! let url = player_url_for_id("b485e332");
//! assert_eq!(url, "https://www.youtube.com/s/player/b485e332/player_es6.vflset/en_US/base.js");
//!
//! // The page's own URL comes first, then the other builds of the same player.
//! let candidates = player_candidates(&url);
//! assert_eq!(candidates[0], url);
//! assert!(candidates.len() > 1);
//! ```

use super::formats::{Challenges, Solved};

#[cfg(feature = "js")]
pub use crate::js::ChallengeCache as Cache;

/// Without the `js` feature there is no solver and no cache.
#[cfg(not(feature = "js"))]
#[derive(Debug, Clone, Default)]
pub struct Cache;

#[cfg(not(feature = "js"))]
impl Cache {
    /// A cache that stores nothing.
    pub fn disabled() -> Self {
        Cache
    }
    /// A cache that stores nothing.
    pub fn system() -> Self {
        Cache
    }
    /// A cache that stores nothing.
    pub fn at(_dir: impl Into<std::path::PathBuf>) -> Self {
        Cache
    }
}

/// Stub methods so the session cache compiles without the solver.
#[cfg(not(feature = "js"))]
impl Cache {
    /// Always a miss without the solver.
    pub fn load(&self, _ns: &str, _key: &str) -> Option<serde_json::Value> {
        None
    }
    /// Stores nothing without the solver.
    pub fn store(&self, _ns: &str, _key: &str, _value: &serde_json::Value) {}
}

/// The `es6` build URL of player `id`: the build that runs in the solver.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::challenges::player_url_for_id;
///
/// assert!(player_url_for_id("abcd1234").ends_with("/s/player/abcd1234/player_es6.vflset/en_US/base.js"));
/// ```
pub fn player_url_for_id(id: &str) -> String {
    format!("https://www.youtube.com/s/player/{id}/player_es6.vflset/en_US/base.js")
}

/// The `es6` build URL of player `id` matching the STS family of `sts`:
/// eight-digit STS values use the `tcl` build, five-digit values use the classic build.
///
/// # Examples
///
/// ```
/// use telluride::extractor::youtube::challenges::player_url_for_sts;
///
/// assert!(player_url_for_sts("1ba5f3ca", 20801001).ends_with("/player_es6_tcl.vflset/en_US/base.js"));
/// assert!(player_url_for_sts("b485e332", 20779).ends_with("/player_es6.vflset/en_US/base.js"));
/// ```
pub fn player_url_for_sts(id: &str, sts: u64) -> String {
    if sts >= 100_000 {
        format!("https://www.youtube.com/s/player/{id}/player_es6_tcl.vflset/en_US/base.js")
    } else {
        player_url_for_id(id)
    }
}

/// The id of the current player according to `iframe_api` (a 1 KB script): the
/// same lookup yt-dlp falls back to when it has no watch page. It is known about 0.2 s after
/// the request, long before the 1.4 MB watch page arrives, so the player download can start early.
/// `None` on any failure (this is an optimisation, never required).
pub fn fetch_iframe_player_id(fetcher: &dyn crate::http::Fetcher) -> Option<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"player\\?/([0-9a-fA-F]{8})\\?/").expect("valid regex")
    });
    let resp = crate::http::get_ok(
        fetcher,
        &super::page::web_request("https://www.youtube.com/iframe_api"),
    )
    .ok()?;
    re.captures(&resp.text()).map(|c| c[1].to_string())
}

/// True when solving would have to download the player script of `id` (its preprocessed form
/// is not cached). Always false without the `js` feature, which never downloads it.
pub fn needs_download_for_id(cache: &Cache, id: &str) -> bool {
    #[cfg(feature = "js")]
    {
        !cache.contains("player", &preprocessed_key(id))
    }
    #[cfg(not(feature = "js"))]
    {
        let _ = (cache, id);
        false
    }
}

/// True when solving would have to download the player script: nothing in the
/// cache can answer without it. Used to prefetch it in parallel with the API
/// calls. Always false without the `js` feature or for a URL with no player id.
pub fn needs_player_download(cache: &Cache, player_url: &str) -> bool {
    #[cfg(feature = "js")]
    {
        match cache_id(player_url) {
            Some(id) => !cache.contains("player", &preprocessed_key(&id)),
            None => false,
        }
    }
    #[cfg(not(feature = "js"))]
    {
        let _ = (cache, player_url);
        false
    }
}

/// Cache key prefix for `player_url`: separates eight-digit-STS `tcl` builds
/// from classic builds of the same player id so solved challenges and
/// preprocessed players never collide across STS families.
#[cfg(feature = "js")]
fn cache_id(player_url: &str) -> Option<String> {
    let id = super::ids::player_id(player_url)?;
    if super::ids::is_tcl_player(player_url) {
        Some(format!("{id}-tcl"))
    } else {
        Some(id)
    }
}

/// Cache key of the preprocessed player: tied to the solver version, since only that bundle
/// can read it.
#[cfg(feature = "js")]
fn preprocessed_key(player_id: &str) -> String {
    format!("{player_id}-ejs{}", crate::js::SOLVER_VERSION)
}

/// The player URLs to try, best first: the one the page named, then the
/// `es6` and TV builds of the same player (the classic `player_ias` build
/// does not run in the sandbox, so it is tried last). The siblings are of the page player's
/// signature-timestamp family: the `tcl` builds (eight-digit STS) only offer `tcl` siblings, every
/// other build only the classic ones (five-digit STS), so a sibling always matches the STS sent.
/// Without a player id only the given URL is returned.
pub fn player_candidates(player_url: &str) -> Vec<String> {
    let mut out = vec![player_url.to_string()];
    if let Some(id) = super::ids::player_id(player_url) {
        let variants: [&str; 4] = if super::ids::is_tcl_player(player_url) {
            [
                "player_es6_tcl.vflset/en_US/base.js",
                "tv-player-ias-tcl.vflset/tv-player-ias-tcl.js",
                "tv-player-es6-tcl.vflset/tv-player-es6-tcl.js",
                "player_ias_tcl.vflset/en_US/base.js",
            ]
        } else {
            [
                "player_es6.vflset/en_US/base.js",
                "tv-player-ias.vflset/tv-player-ias.js",
                "tv-player-es6.vflset/tv-player-es6.js",
                "player_ias.vflset/en_US/base.js",
            ]
        };
        for variant in variants {
            let u = format!("https://www.youtube.com/s/player/{id}/{variant}");
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

/// Solves what it can. Never fails: unsolved challenges simply stay absent
/// from the result and their formats are dropped by the caller.
///
/// `prefetched` is the already downloaded text of `player_url`, if any. `needs` is what
/// [`collect_challenges`](super::formats::collect_challenges) found in the responses.
pub fn solve(
    fetcher: &dyn crate::http::Fetcher,
    cache: &Cache,
    player_url: &str,
    prefetched: Option<String>,
    needs: &Challenges,
) -> Solved {
    #[cfg(feature = "js")]
    {
        js_solve(fetcher, cache, player_url, prefetched, needs)
    }
    #[cfg(not(feature = "js"))]
    {
        let _ = (fetcher, cache, player_url, prefetched, needs);
        Solved::default()
    }
}

/// Downloads a player script; `None` unless it is a plausible player (over 1000 bytes and
/// mentioning `_yt_player`), so an error page is never fed to the solver.
pub fn fetch_player(fetcher: &dyn crate::http::Fetcher, url: &str) -> Option<String> {
    let resp = crate::http::get_ok(fetcher, &super::page::web_request(url)).ok()?;
    let text = resp.text();
    (text.len() > 1000 && text.contains("_yt_player")).then_some(text)
}

/// The probe string for a signature of `len` characters: code points `0..len`, so the solver's
/// answer reveals the permutation. Lengths beyond 4096 are refused.
#[cfg(feature = "js")]
fn sig_challenge(len: usize) -> Option<String> {
    (len > 0 && len <= 4096).then(|| (0..len as u32).filter_map(char::from_u32).collect())
}

/// The solver pipeline described in the module docs: cache, then preprocessed player, then raw
/// player candidates.
#[cfg(feature = "js")]
fn js_solve(
    fetcher: &dyn crate::http::Fetcher,
    cache: &Cache,
    player_url: &str,
    prefetched: Option<String>,
    needs: &Challenges,
) -> Solved {
    use crate::js::{ChallengeKind, ChallengeRequest, PlayerInput, Solver};
    let Some(pid) = cache_id(player_url) else {
        return Solved::default();
    };
    let mut solved = Solved::default();
    let mut missing = Challenges::default();
    for n in &needs.n {
        match cache.load("n", &format!("{pid}-{n}")).and_then(|v| v.as_str().map(str::to_string)) {
            Some(a) => {
                solved.n.insert(n.clone(), a);
            }
            None => {
                missing.n.insert(n.clone());
            }
        }
    }
    for &len in &needs.sig_lens {
        match cache.load("sigfuncs", &format!("{pid}-{len}")).and_then(|v| spec_from_json(&v)) {
            Some(spec) => {
                solved.sig.insert(len, spec);
            }
            None => {
                missing.sig_lens.insert(len);
            }
        }
    }
    if missing.is_empty() {
        return solved;
    }
    let mut requests = Vec::new();
    if !missing.n.is_empty() {
        requests.push(ChallengeRequest {
            kind: ChallengeKind::N,
            challenges: missing.n.iter().cloned().collect(),
        });
    }
    let sig_lens: Vec<usize> = missing
        .sig_lens
        .iter()
        .copied()
        .filter(|l| sig_challenge(*l).is_some())
        .collect();
    if !sig_lens.is_empty() {
        requests.push(ChallengeRequest {
            kind: ChallengeKind::Sig,
            challenges: sig_lens.iter().filter_map(|l| sig_challenge(*l)).collect(),
        });
    }
    let solver = Solver::new();
    let key = preprocessed_key(&pid);
    // 1. The preprocessed player of an earlier run: no parse, ~0.2 s.
    if let Some(pre) = cache.load_text("player", &key) {
        if let Ok(sol) = solver.solve_player(&PlayerInput::Preprocessed(&pre), false, &requests) {
            absorb(&mut solved, cache, &pid, &requests, &sol.responses);
            if answers_all(&solved, needs) {
                return solved;
            }
        }
    }
    // 2. The real player: ~2.3 s once, then cached preprocessed.
    let mut prefetched = prefetched;
    for (i, url) in player_candidates(player_url).iter().enumerate() {
        let text = match (i, prefetched.take()) {
            (0, Some(t)) => Some(t),
            _ => fetch_player(fetcher, url),
        };
        let Some(text) = text else { continue };
        let Ok(sol) = solver.solve_player(&PlayerInput::Raw(&text), true, &requests) else {
            continue;
        };
        absorb(&mut solved, cache, &pid, &requests, &sol.responses);
        if let Some(pre) = &sol.preprocessed_player {
            cache.store_text("player", &key, pre);
            cache.prune("player", 3);
        }
        if answers_all(&solved, needs) {
            break;
        }
    }
    solved
}

/// Whether every requested challenge has an answer.
#[cfg(feature = "js")]
fn answers_all(solved: &Solved, needs: &Challenges) -> bool {
    needs.n.iter().all(|n| solved.n.contains_key(n))
        && needs.sig_lens.iter().all(|l| solved.sig.contains_key(l))
}

/// Reads a cached signature permutation back; any malformed entry is a miss.
#[cfg(feature = "js")]
fn spec_from_json(v: &serde_json::Value) -> Option<Vec<usize>> {
    v.as_array()?
        .iter()
        .map(|x| x.as_u64().and_then(|n| usize::try_from(n).ok()))
        .collect()
}

/// Records the solver's answers in `solved` and in the disk cache.
#[cfg(feature = "js")]
fn absorb(
    solved: &mut Solved,
    cache: &Cache,
    pid: &str,
    requests: &[crate::js::ChallengeRequest],
    responses: &[crate::js::ChallengeResponse],
) {
    use crate::js::ChallengeKind;
    for (req, resp) in requests.iter().zip(responses) {
        let Ok(map) = resp else { continue };
        match req.kind {
            ChallengeKind::N => {
                for (challenge, answer) in map {
                    // The player's own failure marker, not an answer.
                    if answer.starts_with("enhanced_except_") {
                        continue;
                    }
                    solved.n.insert(challenge.clone(), answer.clone());
                    cache.store("n", &format!("{pid}-{challenge}"), &serde_json::json!(answer));
                }
            }
            ChallengeKind::Sig => {
                for (challenge, answer) in map {
                    let len = challenge.chars().count();
                    let spec: Vec<usize> = answer.chars().map(|c| c as usize).collect();
                    cache.store("sigfuncs", &format!("{pid}-{len}"), &serde_json::json!(spec));
                    solved.sig.insert(len, spec);
                }
            }
        }
    }
}
