# Working on Telluride

Read first: `skills/rust-engineering/SKILL.md`, `skills/rust-performance/SKILL.md`,
and, when touching a site, `skills/telluride-extractor-sync/SKILL.md`.

## Layout

```
src/            lib: cli, url, http (Fetcher trait), html, model, util, normalize, app, download
src/extractor/  one file (or dir with mod.rs) per site; build.rs registers them
tests/          ALL tests (integration only), fixtures in tests/fixtures/<area>/
fuzz/           cargo-fuzz targets (nightly); crash inputs -> tests/fixtures/fuzz/<target>/
benches/        Criterion
tools/          (the Makefile is the entry point: `make`), gates.sh, extractor_sync.py, compare_python.sh
docs/PORTED.tsv      ledger: our module <-> yt-dlp file and the yt-dlp commit it mirrors
```

## Rules that bite

1. No `#[cfg(test)]` in `src/`. Tests live in `tests/test_<topic>.rs`.
2. Library code never panics on input. No `unwrap()` on anything derived from the network.
3. Every network access goes through `http::Fetcher`. Tests use `tests/common::MockFetcher`
   with recorded fixtures; live tests are `#[ignore]`.
4. Extractors register themselves: export `pub static EXTRACTOR: <Type> = <Type>;` in
   `src/extractor/<name>.rs`. Never edit a shared list. `suitable()` must be offline, cheap,
   and disjoint from the other extractors' (see `tests/test_site_registry.rs`).
5. New dependency => justify it in `docs/DEPENDENCIES.md` with the size delta (`cargo bloat`).
6. Parsers of untrusted bytes get a fuzz target and every crash a replayed regression test.
7. Output contract (`tests/test_output_contract.rs`) is FrostWire's API. Do not change it.
8. Gates before every commit: `make clippy` must be clean before any commit, and `make gates` (fmt, clippy -D warnings, docs, tests, coverage floor) before it is called done.
9. Commit granularly: `[telluride-rs] <area>: <what>`; body explains why; end with the
   Co-Authored-By and Claude-Session trailers the session was given.
10. Record each ported extractor in `docs/PORTED.tsv` (module, yt-dlp file, the yt-dlp commit hash
    you read it at, date).

## Dead links: extractors do not probe, the core does

`src/probe.rs` (`check_info`, called from `app::extract_video`, so the CLI and the JNI library both get it) asks every direct http/https link of a video for its first 256 bytes and sniffs the answer: the core sniffs what a direct link serves. A 4xx (except 429) or a web page served with a 2xx (a login or error page) drops the link; a link that serves an HLS playlist or a DASH manifest (KVS sites redirect `get_file/...mp4/` links to one) is replaced by the streams it lists, and links that lead to the same playlist list it once. The downloader sniffs too: it refuses a body that is a web page and runs a playlist body as HLS, so a playlist is never saved as an .mp4. It probes at most the 12 best formats, all at once, each limited to 3 s, and turns an all-dead result into yt-dlp's "Requested format is not available". One video website that validates its own links is exempt (`probe::EXEMPT`). An extractor lists the links as the page gives them; it must not make its own HEAD/range requests to validate them, and must not drop a link because a CDN refuses non-browser clients. Site tests that go through `extractor::extract` are unaffected; tests through `app::extract_video` or `api::query_video_json` must route the media URLs (206).

## Landing a branch and moving FrostWire

Two scripts do the steps that used to be typed by hand every time:

- `tools/land.sh BRANCH [--union] [--push]`: fetch, rebase onto master (in the branch's worktree),
  refuse duplicate rows in `docs/PORTED.tsv`, run the gates on the rebased code, fast-forward master.
  `--union` resolves conflicts only in the files whose changes are additive (the ledger, SITES.md,
  the sample URL lists); a conflict anywhere else aborts the rebase and stops. Nothing is pushed
  without `--push`.
- `tools/bump_frostwire.sh [--commit] [--trailer LINE] [--build] [--check URL] [--push]`: points
  FrostWire's `telluride` submodule at an origin/master commit (only that pointer is ever staged,
  so the user's untracked files in FrostWire are safe), rebuilds the desktop binary with
  `./gradlew buildTelluride`, and runs `-m` on the URLs given. A fix reaches `./gradlew run` only
  after this step.

Both are tested against throwaway repositories in `tests/tools/test_land_scripts.py`.

## Commit titles and changelog lines

Never name an adult site in a commit title (the first line) or in a changelog entry: describe the mechanism or the kind of site ("a site that shares another's media endpoints", "video sites built on common players"). Names belong in code, tests, ledgers and file names.
