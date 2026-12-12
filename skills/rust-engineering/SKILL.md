---
schema_version: 1
name: rust-engineering
description: House Rust standards for telluride-rs (the Rust rewrite of Telluride, FrostWire's video/audio extractor CLI). Use whenever Rust code in rs/ is written, reviewed or refactored — types-first design, typed errors, no inline test modules, integration tests under tests/, coverage and fuzz gates, minimal dependencies. Adapted from the MentisDB skill rust-backend-engineer.
tags: [rust, telluride, testing, coverage, fuzzing, minimal-dependencies]
triggers: [rust, telluride-rs, cargo, clippy, extractor, src/]
---

# rust-engineering (telluride-rs)

Adapted from MentisDB's `rust-backend-engineer`. Pair with `rust-performance` and, when adding or fixing a site extractor, `telluride-extractor-sync`.

## telluride review checklist

Reproduce the extractor against a saved fixture and compare normalized formats, subtitle tracks and errors with the pinned reference in docs/PORTED.tsv. Keep missing tracks distinct from empty responses. Test cancellation during fragment assembly and clean up partial output.

Record the smallest failing fixture, the command run, the observed result and any platform or feature left untested.

## The product contract comes first

`telluride` is called by FrostWire (desktop through `TellurideLauncher`, Android in-process). What FrostWire parses is the contract; do not change it without changing FrostWire in the same series:

- stdout starts with a banner whose first line contains `Build N`. The banner must not contain `{`.
- `-m URL` prints one JSON object (the first `{` on stdout starts it). `-p URL` prints a playlist object. Both keys are pinned by `tests/test_output_contract.rs`.
- Any stdout line containing `ERROR:` is an error; exit status is non-zero.
- Download mode prints `[download] Destination: <file>` and yt-dlp-shaped progress lines (`[download]  45.3% of   12.30MiB at    1.20MiB/s ETA 00:10`), matched by `TellurideParser`.

## Dependencies: the fewer the better

Every dependency costs binary size, build time, supply-chain surface and cross-compile risk. Before adding a crate: can 100 lines of tested code do it? Allowed by default: `serde`, `serde_json`, `ureq` (rustls/ring), `regex`, `quick-xml`, `rquickjs`, RustCrypto `aes`/`cbc`/`md-5`/`sha2`/`hmac` when an extractor needs them. Anything else needs a line in `docs/DEPENDENCIES.md` saying why. No `clap`, no `tokio`, no `thiserror`/`anyhow` (hand-written error enum), no `url` (own `url` module).

## Types first

- No stringly-typed control values: enums with `FromStr`/`Display` for anything with a closed set (protocol, codec kind, extractor key).
- Immutable by default; `mut` only in the smallest scope. Return new values.
- Small functions (aim under 30 lines), one job each.
- Public items have `///` docs with the why. Examples in docs are doc-tests.
- Errors: one `telluride::Error` enum with variants per failure class (`Network`, `Http(status)`, `Parse`, `Unsupported`, `Extractor`). Never `Box<dyn Error>` in the library. `unwrap()`/`expect()` only on proven invariants, with a message. The library must not panic on any input: network bytes are untrusted.
- Never embed raw response bodies in error strings (tokens leak); use `util::truncate_for_log`.

## Tests: isolated, in `tests/`

- **No `#[cfg(test)]` modules in `src/`.** Every test is an integration test in `tests/test_<topic>.rs`, importing the crate like a user would. If a helper must be tested, make it `pub` (not `pub(crate)`).
- Fixtures live in `tests/fixtures/<extractor>/` (recorded pages and API responses, trimmed). Shared helpers in `tests/common/mod.rs` (`MockFetcher` keyed by URL).
- Every extractor ships with at least: a `suitable` test for matching and non-matching URLs, a fixture-driven extraction test asserting the fields FrostWire reads, and a failure-path test (missing field, HTTP 404, geo-block text) that returns an `Error`, not a panic.
- Live-network tests are `#[ignore]` and run with `cargo test -- --ignored`; they are the smoke gate before a release, never part of CI's default run.
- Descriptive names: `test_youtube_watch_page_without_player_response_is_an_error`.
- Parsers (url, m3u8, mpd, json-ish, html) also get a fuzz target in `fuzz/fuzz_targets/` and every crash found becomes a named regression test plus a corpus entry.

## Gates (all must pass before a commit is called done)

From the repository root:

```
make clippy      # fmt + clippy --all-targets -D warnings + the jni crate; NEVER commit unless this is clean
make gates       # fmt --check, clippy, cargo test, llvm-cov floor (COVERAGE_FLOOR in the Makefile: raise it as coverage rises, never lower it)
```

Fuzz targets are built (`make fuzz-build`) in CI on every push and run for a fixed time on a schedule (`.github/workflows/fuzz.yml`).

## Workflow

1. Understand the output FrostWire needs (see the contract above).
2. Design types, then logic, then tests, then docs.
3. Run the gates. Report real numbers (coverage %, test count), not "should pass".
4. Granular commits: one concern per commit, subject `[telluride-rs] <area>: <change>`, body says why. Spotless does not apply here; `cargo fmt` does.

## Commit trailers

End every commit message with the attribution lines given by the session (Co-Authored-By and Claude-Session).

- **Commit titles and changelog lines never name adult sites** (maintainer rule, 2026-11-30): describe the kind or the mechanism ("a site that shares another's media endpoints", "video sites built on common player engines"). Names stay fine in code, tests, ledgers and file names; mainstream sites (YouTube, Instagram, X...) may be named. Check the title and every changelog line before committing; rewriting a pushed title needs the maintainer's OK for the force-push.
