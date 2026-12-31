---
schema_version: 1
name: telluride-extractor-sync
description: Keep telluride-rs's site extractors current with yt-dlp. Sites change weekly; yt-dlp's maintainers fix their extractors within days. This skill is the loop that mirrors those fixes into our Rust ports: run the drift report, triage each upstream commit, port it test-first with a freshly recorded fixture, advance the ledger, and gate it. Also covers adding a brand new site and bumping the embedded YouTube challenge solver (yt-dlp-ejs). Use when asked to "sync extractors", "port yt-dlp fixes", "check yt-dlp drift", "add a site to telluride", or when a drift issue is open.
tags: [telluride, telluride-rs, yt-dlp, extractors, sync, maintenance]
triggers: [yt-dlp drift, sync extractors, port yt-dlp, extractor broke, add site, update ejs, extractor-sync]
---
## First: run the health check, fix FAIL rows first

Before porting anything, `cd rs && cargo build --release && python3 tools/health_check.py` (or
read the issue labelled `extractor-health` that the daily `rs-health.yml` run keeps up to date).
It runs a sample URL per extractor through the same selection FrostWire applies and probes what
would be downloaded, so it finds the breakage users report ("zero results", 403/410 at download)
before they do. Fix the FAIL rows first, then use the drift report for the rest. A new extractor
needs a row in `health/urls.tsv`; a row that fails for a good reason (login, geo, a block) is
marked `expect=` there instead of being left red. Use `expect=blocked-ci` for recognizable refusals on CI runners.
Reserve `expect=walled-ci` for sites that serve CI a page indistinguishable from a broken
extraction, since it accepts any failure in CI. Both must work locally.

## Last read from yt-dlp (update this every sync)

| Field | Value |
|---|---|
| yt-dlp release | `2026.12.12` (+ 16 commits) |
| yt-dlp commit | `525b8ebc637f3b8c85172755d6a606bd741b4080` (2026-12-22) |
| Read on | 2026-12-23 |
| Ported extractors | listed per module, with the upstream commit each was mirrored from, in `docs/PORTED.tsv` |
| Machine-readable baseline | `docs/YTDLP_BASELINE` (same commit) |

When an extractor breaks (its recorded-fixture tests still pass, its `live` test fails), diff yt-dlp from the commit above for that site's file to see how they fixed it, port the fix test-first, then advance the ledger. **After every sync, edit the table above, `docs/YTDLP_BASELINE` and the `PORTED.tsv` rows in the same commit.** Every extractor has its own `tests/test_site_<name>.rs`; a new port without one is not done.


# telluride-extractor-sync

yt-dlp is public domain (Unlicense): porting its logic is allowed. We keep attribution anyway: every ported extractor has a row in `docs/PORTED.tsv` and a header comment `Ported from yt-dlp <file>@<short hash>`.

**Cadence:** weekly, ahead of the Thursday release. The workflow `.github/workflows/rs-extractor-drift.yml` opens or updates an issue labelled `extractor-sync` every Monday with the drift report. Close the issue when the report is empty or every remaining commit is consciously skipped (note why in the issue).

## 0. Setup (once per machine)

```
git clone --filter=blob:none https://github.com/yt-dlp/yt-dlp ~/src/yt-dlp
export YTDLP_DIR=~/src/yt-dlp
cd telluride/rs
```

## 1. Find the drift

```
python3 tools/extractor_sync.py --ytdlp $YTDLP_DIR              # per-extractor commits since our sync point
python3 tools/extractor_sync.py --ytdlp $YTDLP_DIR --new        # extractors added upstream since docs/YTDLP_BASELINE
```

The report lists, for each ported extractor, the yt-dlp commits that touched its file after the commit we last mirrored, plus changes to shared helpers (`common.py`, `utils`). Commits tagged `[cleanup]`, `[test]`, `[ci]`, `[docs]` etc. are marked low priority.

## 2. Triage each commit (read the diff, not just the subject)

`git -C $YTDLP_DIR show <hash> -- <file>`. Classify:

| Class | Action |
|---|---|
| **Site changed/broke** (new endpoint, renamed JSON key, new token dance, client removed) | Port now. These are why this loop exists. |
| **New format/field support** | Port if it changes the formats FrostWire shows (urls, ext, codecs, height, filesize). |
| **Metadata only** (chapters, subtitles, comments, tags) | Skip; note in the ledger `notes` column. |
| **Refactor / cleanup** | Skip unless it changed behaviour. |
| **Helper change in `common.py`/`utils`** | Port into `src/scrape.rs` or `util.rs` only if one of our extractors depends on the changed behaviour. |

## 3. Port test-first

1. Record a fresh fixture of the live response with `tools/record_fixture.sh URL tests/fixtures/sites/<site>/<name>`. Public content only; trim; no cookies, tokens or personal data.
2. Compare with Python on the same URL: `tools/compare_python.sh URL` (or `python3 ../telluride.py -m URL`). The Python yt-dlp is ground truth for format ids, codecs, heights, sizes.
3. Write the failing test in `tests/test_site_<site>.rs` (fixture through `MockFetcher`, exact assertions on url/ext/height/id). Run it, see it fail for the right reason.
4. Port the change. Keep the Rust close to the Python structure so the next diff is easy to read.
5. `./tools/gates.sh` green. Run the site's `#[ignore]` live test: `cargo test --test test_site_<site> -- --ignored`.
6. Advance the ledger: `python3 tools/extractor_sync.py --ytdlp $YTDLP_DIR --advance <rust_module> <commit>` (use the upstream commit you actually mirrored, not necessarily master).
7. Commit: `[telluride-rs] site: <name>: sync yt-dlp <hash7> (<upstream subject>)`; body says what broke and how you confirmed the fix (live result).

Extractors do not probe links, the core does (`src/probe.rs`, see AGENTS.md): when porting, list the formats as yt-dlp does and do not copy its `_check_formats` calls; a link that answers 403 or 410 to non-browsers is dropped centrally, and an all-dead page reports "Requested format is not available".

If a site now needs a login, PO token, DRM or payment, say so in the extractor error (yt-dlp's wording) and in the ledger notes; do not work around it.

## 4. A brand new site

Pick from `docs/SITES.md` (ranked list) or from `--new`. Copy `src/extractor/example_site.rs`, port from yt-dlp's file, add `suitable()` from its `_VALID_URL`, fixtures, tests (suitable matrix, extraction, failure paths, live), a ledger row, and a sample URL in `test_registry.rs`'s disjointness list. `build.rs` registers it.

## 5. YouTube

YouTube breaks most often. Two moving parts:

- **Challenge solver** (`src/js/`): when yt-dlp bumps `yt-dlp-ejs` (see its `pyproject.toml`), run `tools/update_ejs.sh [version]`, then `./tools/gates.sh` and the `#[ignore]` live YouTube tests.
- **Clients / extraction** (`src/extractor/youtube/`): watch yt-dlp commits on `yt_dlp/extractor/youtube/` (`_video.py`, `_base.py`, `_tab.py`). Typical fixes: a client removed from the defaults, a new `clientVersion`, a changed `player` response field. Re-record the innertube fixtures for the affected client.

## 6. Before the release

- `cargo test -- --ignored` (live smoke for every site with a live test) and compare a handful of URLs with `tools/compare_python.sh`.
- Sites that fail live and have no upstream fix yet: list them in the release notes as known broken; do not ship a silent regression.
- Bump `BUILD` (= the crate's major version in `Cargo.toml`) and tag `telluride-build-N`; CI builds the five binaries (`rs-release.yml`); the maintainer signs/notarizes and publishes.

## Guardrails

- One upstream commit (or one logical group) per commit of ours; never a bulk "sync everything" commit.
- Never weaken a test to make a port pass; if yt-dlp and a fixture disagree, re-record the fixture and find out why.
- Never copy a live response containing tokens, cookies, signed URLs with long lifetimes, or personal data into the repo.
- Keep the output contract (`tests/test_output_contract.rs`) intact: FrostWire parses it.

## Threads and Instagram: when the page stops carrying the media

Both extractors read the post from the page's `data-sjs` JSON; there is no GraphQL document id to refresh. They depend on `Request::page` (yt-dlp's standard headers: `Accept: text/html...`, `Accept-Language`, `Sec-Fetch-Mode`): with a bare `Accept: */*` request Threads answers 200 with the same markup but no post data, which looks like a login wall. If `-m` on a public post says "No video could be found" or "empty media response":
1. Fetch the page with the standard headers (`curl --compressed -A "$UA" -H 'Accept: text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8' -H 'Accept-Language: en-us,en;q=0.5' -H 'Sec-Fetch-Mode: navigate' URL`) and count `video_versions`. Present: the structure moved, update `video_post` / `media_formats` test-first with a fresh trimmed fixture (keep the `<meta>` tags and the one `data-sjs` script that carries the post, redact `oh=`/`_nc_ohc=`/`efg=` and tokens).
2. Absent even with the headers: Meta moved the data behind a login or a GraphQL call. Stop and ask the maintainer; do not add impersonation, rotating headers or fake device parameters.

## KVS tube sites

Hundreds of tube sites run the same player (KVS, `kt_player`). `src/kvs.rs` ports yt-dlp's `GenericIE._extract_kvs`; when a KVS site stops working, diff `_extract_kvs`, `_kvs_get_real_url` and `_kvs_get_license_token` in yt-dlp's `extractor/generic.py` first. Decoder cross-check: `from yt_dlp.extractor.generic import GenericIE` and call the two classmethods on the vectors in `tests/test_kvs.rs`.
