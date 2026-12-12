---
schema_version: 1
name: rust-performance
description: Evidence-first performance and size review for telluride-rs. Telluride is a short-lived CLI (and an Android JNI library), so the costs that matter are startup time, peak memory, binary size, allocations on parse paths, and time spent waiting on the network. Adapted from MentisDB's rust-performance-reviewer and rust-criterion-benchmarking (Abseil Performance Hints).
tags: [rust, performance, binary-size, startup, criterion, telluride]
triggers: [performance, binary size, startup time, memory, criterion, benchmark, hot path, allocations]
---

# rust-performance (telluride-rs)

Principle (Knuth, full quote): forget small efficiencies 97% of the time, but do not pass up the critical 3%. **Measure first**; every claim cites a number and a command.

## telluride review checklist

Use cargo bench --locked --bench parsers for decoding and --bench download for the transfer path after checking fixture requirements. Separate CLI startup, JNI overhead and extraction. Record peak bytes on a long fragmented input and verify the output digest.

Record the smallest failing fixture, the command run, the observed result and any platform or feature left untested.

## What is hot in Telluride

Telluride runs once per query. Its wall time is: process start → TLS handshake → N sequential HTTP round trips → parse → (YouTube only) solve JS challenges → print JSON. So, in order of leverage:

1. **Round trips.** Fewer, parallel, and connection-reusing requests beat any micro-optimization. One shared `ureq::Agent` per process; fetch independent URLs on scoped threads; never fetch what the output does not need (`-p` is flat: do not resolve each entry).
2. **JS challenge solving.** Parsing a 2–3 MB YouTube player in QuickJS dominates a YouTube `-m`. Cache the solved result per `(player_id, challenge)` on disk, and reuse one QuickJS runtime per process. Set a memory limit and an execution-interrupt deadline on the runtime.
3. **Startup.** No unpacking, no lazy statics that compile big regex sets at start. Compile regexes on first use of the extractor that needs them (`OnceLock`), not at registry construction.
4. **Memory.** Peak RSS target: under 25 MB for `-m` on non-YouTube sites, under 80 MB with the solver. Stream downloads through a fixed buffer (64 KiB); never hold a whole media file or segment list payload in memory when a stream works.
5. **Binary size.** Target 5–8 MB stripped. Release profile: `opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true`. Check `cargo bloat --release --crates` before adding a dependency and record the delta in `docs/DEPENDENCIES.md`.

## Method

1. Estimate (round trips × RTT, bytes ÷ bandwidth) before touching code.
2. Measure: `hyperfine` or `/usr/bin/time -l` for the CLI against the Python Telluride on the same URLs (script: `tools/compare_python.sh`); `cargo bench` (Criterion) for parsers (`m3u8`, `mpd`, `html`, `json`); `samply`/`perf` for CPU; `dhat` for allocations.
3. Apply lenses in order: algorithm → fewer round trips → fewer allocations (`with_capacity`, `Cow`, borrow instead of clone, `write!` into a reused `String`) → representation (`Box<str>`, `Arc<str>`) → compiler help.
4. Record the before/after numbers in the commit message.

## Parser benches (Criterion)

`benches/parsers.rs` (`harness = false`): m3u8 master + media playlists, MPD with 1000 segments, a 500 KB HTML page for `og:`/JSON-LD scraping, a 200-format YouTube `streamingData`. Use `black_box`, `Throughput::Bytes`, and `cargo bench 2>&1 | tee` (a plain redirect swallows Criterion output). Compare absolute medians across runs, not only Criterion's "regressed" label.

## Review output

Findings as `[Critical|Important|Minor] title — file:line, evidence (number), mechanism, fix, how to validate`. Push back on micro-optimizations with no evidence on a path that runs once per process.

## Field targets (update with measured numbers)

| Metric | Python Telluride 48 (macOS arm64) | Rust target |
|---|---|---|
| warm `--help` | 0.12 s, 48 MB RSS | < 0.01 s, < 8 MB |
| binary | 17 MB (32 MB unpacked) | < 8 MB |
| first run after install | 1.5 s (macOS validation of unpacked bundle) | same as warm |
