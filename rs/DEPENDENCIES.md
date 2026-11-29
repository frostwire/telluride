# Dependencies

Every dependency costs binary size, build time, supply-chain surface and cross-compile risk.
Add one only if 100 lines of tested code cannot do the job, and add a row here with the reason
and the release-binary size delta (`cargo build --release`, stripped, before/after).

Baseline at the first commit: **2.0 MB** stripped on macOS arm64 (ureq+rustls, serde_json, regex).

| Crate | Why | Notes |
|---|---|---|
| `ureq` 3 (`rustls`, `gzip`) | HTTP client with connection reuse, redirects, gzip. No async runtime. | TLS via rustls + ring + bundled webpki roots (no OS dependency; works on Android). |
| `serde`, `serde_json` | The JSON contract with FrostWire and every site's JSON API. | |
| `regex` (no default features beyond std/perf/unicode-perl/unicode-case) | Page scraping, as in yt-dlp's `_search_regex`. | `fancy-regex` only if a port needs lookaround that cannot be restructured. |
| `quick-xml` | DASH MPD manifests. | Pull parser, only dependency is `memchr`. |
| `rquickjs` (feature `js`, default) | Runs yt-dlp's public-domain YouTube challenge solver (yt-dlp-ejs) in-process. | Builds QuickJS C sources (needs a C compiler, which every CI target has). Disable with `--no-default-features` for a smaller build without YouTube. |

Dev only: `criterion` (benchmarks), `libfuzzer-sys` (in `fuzz/`, separate workspace).

Deliberately not used: `clap` (four flags), `tokio`/`reqwest` (one request at a time is the common case; threads suffice for segments), `thiserror`/`anyhow` (one hand-written error enum), `url` (pulls the IDNA/ICU stack; `src/url.rs` is 250 lines and fuzzed), `chrono` (one date computation), `tempfile` in the library (tests only, if at all).
