---
schema_version: 1
name: rust-engineering
description: House Rust standards for telluride-rs (the Rust rewrite of Telluride, FrostWire's video/audio extractor CLI). Use whenever Rust code is written, reviewed or refactored — types-first design, typed errors, no inline test modules, integration tests under tests/, coverage and fuzz gates, minimal dependencies. Adapted from the MentisDB skill rust-backend-engineer.
tags: [rust, telluride, testing, coverage, fuzzing, minimal-dependencies]
triggers: [rust, telluride-rs, cargo, clippy, extractor, src/]
---

# rust-engineering (telluride-rs)

Adapted from MentisDB's `rust-backend-engineer`. Pair with `rust-performance` and, when adding or fixing a site extractor, `telluride-extractor-sync`.

## The product contract comes first

`telluride` is called by FrostWire (desktop through `TellurideLauncher`, Android in-process). What FrostWire parses is the contract; do not change it without changing FrostWire in the same series:

- stdout starts with a banner whose first line contains `Build N`. The banner must not contain `{`.
- `-m URL` prints one JSON object (the first `{` on stdout starts it). `-p URL` prints a playlist object. Both keys are pinned by `tests/test_output_contract.rs`.
- Any stdout line containing `ERROR:` is an error; exit status is non-zero.
- Download mode prints `[download] Destination: <file>` and yt-dlp-shaped progress lines (`[download]  45.3% of   12.30MiB at    1.20MiB/s ETA 00:10`), matched by `TellurideParser`.

## Dependencies: the fewer the better

Every dependency costs binary size, build time, supply-chain surface and cross-compile risk. Before adding a crate: can 100 lines of tested code do it? Allowed by default: `serde`, `serde_json`, `ureq` (rustls/aws-lc-rs), `regex`, `quick-xml`, `rquickjs`, RustCrypto `aes`/`cbc`/`md-5`/`sha2`/`hmac` when an extractor needs them. Anything else needs a line in `docs/DEPENDENCIES.md` saying why. No `clap`, no `tokio`, no `thiserror`/`anyhow` (hand-written error enum), no `url` (own `url` module).

<!-- shared: how-we-write-rust -->
## How we write Rust

> Beautiful code can be seen to be right. It says each thing once, where a reader looks for it first, and nothing in it can be taken away.

Correct comes first, then clear, then said once, then short. Fast matters where a measurement says so.

**Say it once.** Repetition is the mistake that most others grow from.

- Search the crate, the workspace and `std` before writing a helper.
- Two short copies are tolerable. At the third, extract, unless they only look alike. Reach for a function first, then a generic, and a macro last.
- What must agree has one source from the start: a `const`, a type, a table, one serde struct for a wire format. Where that is impossible (docs, another language, a script), a test compares the copies.
- Code that looks alike but changes for different reasons stays apart.
- Fix the shape, not the site: look for the same mistake in the siblings, and fix them together.

**Keep it simple.** If one sentence cannot explain it, it is over-engineered.

- No trait, generic, option, feature flag or builder for a need that nobody has today.
- Delete what a change makes unused. A refactor that removes lines is the good kind.

**Compose. Never imitate inheritance.**

- A struct holds the parts it needs and calls them. Behavior that varies is passed in: a closure, an `impl Trait` argument, a field.
- A closed set of kinds is an `enum` with a `match`, not a trait with one type per kind.
- A trait earns its place with two real implementations, or with a boundary that a test has to replace. Keep it small.
- No `Deref` on a type that is not a pointer, no "base" struct embedded to share methods, no trait whose default methods act as a base class, no ladders of supertraits.

**Smallest scope.** Prefer a local, then private, then `pub(crate)`, then `pub`.

- Ask for the least that works: `&str`, `&[T]`, `impl Iterator`, or the one field instead of the whole struct.
- Test through the public behavior first. Only where the repo keeps every test outside `src/` may a helper become `pub`, and documented, for its test.
- Keep borrows, guards and handles short-lived. State has one owner. A `static` or a global `OnceLock` needs a reason that an argument cannot meet.

**Inputs in, result out.** Decisions are functions of their arguments. The clock, randomness, files, network and environment stay at the edge and are passed in.

**Easy to test is the design check.** The best test is an input and an expected output. When a test needs a sleep, a long setup or a look inside, split the code instead of working around it in the test.

**Let it be discovered.** Someone who knows the problem finds the way without a guide.

- Modules and types carry the words of the problem. Conversions are `From`, `TryFrom` and `FromStr`, and defaults are `Default`, where a Rust reader expects them.
- Types and signatures show the right use and refuse the wrong one. If calls have an order that matters, let the types enforce it where that stays simple.
- No magic strings, no registration that a reader cannot find. A generated list is fine when the docs say where it comes from.
- A name tells the whole effect: that it blocks, writes, or can fail.

**Leave good code alone.** Write in the style of the code around you. Reshape only what the change needs, in its own commit, with tests that hold the behavior still. In a review, name the cost (a second place to edit, a state that can be wrong, a test that cannot be written) and not the taste.
<!-- /shared: how-we-write-rust -->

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
make gates       # fmt --check, clippy, make doc, cargo test, llvm-cov floor (COVERAGE_FLOOR in the Makefile: raise it as coverage rises, never lower it)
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
