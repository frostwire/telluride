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
