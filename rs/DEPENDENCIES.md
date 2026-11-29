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

## Beyond the table above


## unicode-normalization 0.1 (no default features)

Why: yt-dlp's `sanitize_filename(restricted=True)` starts with
`unicodedata.normalize('NFKC', s)` and then keeps ASCII only, so
fullwidth letters, ligatures, `™`, `①`, `…` and combining sequences must be
folded exactly as Python folds them or output file names differ
(`Ａｂｃ ™` -> `Abc_TM`). std has no normalization. Hand-writing the NFKC tables
would be thousands of lines of generated data; this crate is pure Rust, has no
unsafe in the API we use and depends only on `tinyvec`. It also supplies the
`General_Category` answers (`Mark`, assigned/unassigned) that restricted mode
needs. Only `Cf` (21 ranges) is embedded in `download/filename.rs`.

Size: `cargo build --release` (opt-level s, lto fat, stripped) grows from
2,128,976 to 2,277,616 bytes: +148,640 bytes (about 145 KiB, 7%), almost all of
it the NFKC decomposition/composition tables. `cargo bloat` is not installed
here, so this is the measured before/after of the binary, not a per-crate figure.

Known drift: the crate follows a newer Unicode than CPython 3.14 (16.0), so
characters assigned after that are treated as assigned. The cross-check corpus
therefore avoids code points that are unassigned in Python's Unicode.

## aes / cbc (planned)

For HLS AES-128 segments once `formats::m3u8` lands; not added yet.
