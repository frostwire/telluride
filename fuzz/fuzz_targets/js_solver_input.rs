#![no_main]
//! Arbitrary player text and challenges into the QuickJS solver, with a short
//! deadline and a small heap: it must come back (Ok or Err) and never abort.
use libfuzzer_sys::fuzz_target;
use std::time::Duration;
use telluride::js::{parse_output, ChallengeKind, ChallengeRequest, Solver};

fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else { return };
    let (player, challenge) = s.split_once('\u{0}').unwrap_or((s, "abc"));
    let _ = parse_output(player, 1);
    let requests = [
        ChallengeRequest { kind: ChallengeKind::N, challenges: vec![challenge.to_string()] },
        ChallengeRequest { kind: ChallengeKind::Sig, challenges: vec![challenge.to_string()] },
    ];
    let _ = Solver::new()
        .with_deadline(Duration::from_millis(300))
        .with_memory_limit(48 * 1024 * 1024)
        .solve(player, &requests);
});
