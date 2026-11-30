# telluride-rs

[Telluride](../README.md), FrostWire's native video and audio extractor and downloader, in Rust:
four modes, one small binary, no Python.

```
telluride URL            download the best video+audio into the current directory
telluride -a URL         keep only an .mp3 (needs ffmpeg)
telluride -m URL         print metadata and format list as JSON, download nothing
telluride -p URL         print up to 50 playlist/channel entries as JSON
```

FrostWire parses this output (`TellurideParser`, `TellurideJSONResult`), so the contract is pinned
by `tests/test_output_contract.rs`.

## Develop

```
cd rs
./tools/gates.sh        # fmt, clippy -D warnings, tests, coverage floor
cargo test -- --ignored # live network smoke tests
cargo +nightly fuzz list && cargo +nightly fuzz run url_parse -- -max_total_time=60
cargo bench 2>&1 | tee bench.txt
./tools/compare_python.sh URL   # Rust vs the last Python build (tag telluride-build-48): time, RSS, JSON keys
```

Read `AGENTS.md` for the rules and `../skills/` for the engineering and extractor-sync skills.

## Layout

See `AGENTS.md`. Highlights: `src/extractor/` one file per site (self-registering through
`build.rs`), `tests/` all tests (isolated from `src/`), `fuzz/` cargo-fuzz targets, `PORTED.tsv`
the ledger of which yt-dlp commit each extractor mirrors, `tools/extractor_sync.py` the drift report.

## Binaries

CI (`.github/workflows/rs-release.yml`) builds static binaries for linux x86_64/arm64, macOS
arm64/x86_64 and windows x86_64 on tag `telluride-build-N`.

## Extractor health check

`tools/health_check.py` answers "does a URL pasted into FrostWire work, today?" for every row of
`health/urls.tsv` (one or more sample URLs per extractor, videos, playlists and audio). For each
row it runs the release binary, applies the **same selection FrostWire applies to the JSON** (a
mirror of `TellurideSearchPerformer.getValidResults`, rules listed in the script header) and
checks that

- FrostWire would show a result of the right kind (a page that falls through to the Generic
  extractor, or whose formats FrostWire drops, fails here);
- every direct file it would save answers 200/206 to a one-byte ranged GET sent with the
  format's own headers (a dead CDN link fails here: the 403/410 users hit at download time);
- a page that only has HLS (downloaded by running telluride) has a master playlist that answers.

```bash
cargo build --release
python3 tools/health_check.py                      # every row, 6 in parallel
python3 tools/health_check.py --only Youporn,Eporner --json report.json --md report.md
python3 -m unittest discover -s tests/tools        # the script's own tests, no network
```

Verdicts: `PASS`, `FAIL` (exit status 1), `EXPECTED(login|blocked|geo)` for a row whose honest
answer is a failure (Instagram, Threads and Reddit posts today), `UNEXPECTED_PASS` when such a
row starts working (change its `expect` to `ok`). `expect=blocked-ci` marks a row that works from
a home connection but is blocked from CI's datacenter IPs; `ci=skip` keeps a row out of CI.

`.github/workflows/rs-health.yml` runs it daily and opens (or updates) one issue labelled
`extractor-health`, closing it when every row passes. A new extractor is not done until it has a
row; a fixed extractor keeps its row, so a regression comes back as a FAIL.

The mirror is a copy: when FrostWire's selection changes, change `select_results` and its tests.
