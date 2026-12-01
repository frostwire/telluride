//! Solving the `n` and `sig` challenges: answers from the disk cache when we
//! have them, otherwise the JS solver over the player (itself cached in its
//! preprocessed form, which turns a 2.3 s cold solve into 0.2 s).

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
pub fn player_url_for_id(id: &str) -> String {
    format!("https://www.youtube.com/s/player/{id}/player_es6.vflset/en_US/base.js")
}

/// The id of the current player according to `iframe_api` (a 1 KB script): the
/// same lookup yt-dlp falls back to when it has no watch page.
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

/// True when solving would have to download the player script of `id`.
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
/// calls.
pub fn needs_player_download(cache: &Cache, player_url: &str) -> bool {
    #[cfg(feature = "js")]
    {
        match super::ids::player_id(player_url) {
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

#[cfg(feature = "js")]
fn preprocessed_key(player_id: &str) -> String {
    format!("{player_id}-ejs{}", crate::js::SOLVER_VERSION)
}

/// The player URLs to try, best first: the one the page named, then the
/// `es6` and TV builds of the same player (the classic `player_ias` build
/// does not run in the sandbox).
pub fn player_candidates(player_url: &str) -> Vec<String> {
    let mut out = vec![player_url.to_string()];
    if let Some(id) = super::ids::player_id(player_url) {
        for variant in [
            "player_es6.vflset/en_US/base.js",
            "tv-player-ias.vflset/tv-player-ias.js",
            "tv-player-es6.vflset/tv-player-es6.js",
            "player_ias.vflset/en_US/base.js",
        ] {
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
/// `prefetched` is the already downloaded text of `player_url`, if any.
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

/// Downloads a player script; `None` unless it is a plausible player.
pub fn fetch_player(fetcher: &dyn crate::http::Fetcher, url: &str) -> Option<String> {
    let resp = crate::http::get_ok(fetcher, &super::page::web_request(url)).ok()?;
    let text = resp.text();
    (text.len() > 1000 && text.contains("_yt_player")).then_some(text)
}

#[cfg(feature = "js")]
fn sig_challenge(len: usize) -> Option<String> {
    (len > 0 && len <= 4096).then(|| (0..len as u32).filter_map(char::from_u32).collect())
}

#[cfg(feature = "js")]
fn js_solve(
    fetcher: &dyn crate::http::Fetcher,
    cache: &Cache,
    player_url: &str,
    prefetched: Option<String>,
    needs: &Challenges,
) -> Solved {
    use crate::js::{ChallengeKind, ChallengeRequest, PlayerInput, Solver};
    let Some(pid) = super::ids::player_id(player_url) else {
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

#[cfg(feature = "js")]
fn answers_all(solved: &Solved, needs: &Challenges) -> bool {
    needs.n.iter().all(|n| solved.n.contains_key(n))
        && needs.sig_lens.iter().all(|l| solved.sig.contains_key(l))
}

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
