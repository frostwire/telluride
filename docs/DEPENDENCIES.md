# Dependencies

Every dependency costs binary size, build time, supply-chain surface and cross-compile risk.
Add one only if 100 lines of tested code cannot do the job, and add a row here with the reason
and the release-binary size delta (`cargo build --release`, stripped, before/after).

Baseline at the first commit: **2.0 MB** stripped on macOS arm64 (ureq+rustls, serde_json, regex).

| Crate | Why | Notes |
|---|---|---|
| `ureq` 3 (`rustls`, `gzip`) | HTTP client with connection reuse, redirects, gzip. No async runtime. | TLS via rustls + aws-lc-rs + bundled webpki roots (no OS dependency; works on Android). ureq 3.6 moved from ring to aws-lc-rs for post-quantum key exchange, and rustls deprecated ring; it costs about 0.5 MB, and some targets need CMake to build it. |
| `serde`, `serde_json` | The JSON contract with FrostWire and every site's JSON API. | |
| `regex` (no default features beyond std/perf/unicode-perl/unicode-case) | Page scraping, as in yt-dlp's `_search_regex`. | `fancy-regex` only if a port needs lookaround that cannot be restructured. |
| `quick-xml` | DASH MPD manifests. | Pull parser, only dependency is `memchr`. |
| `rquickjs` (feature `js`, default) | Runs yt-dlp's public-domain player challenge solver (yt-dlp-ejs) in-process. | Builds QuickJS C sources (needs a C compiler, which every CI target has). Disable with `--no-default-features` for a smaller build without the challenge solver. |

Dev only: `criterion` (benchmarks), `libfuzzer-sys` (in `fuzz/`, separate workspace).

Deliberately not used: the MP4, Matroska and MPEG-TS crates (`mp4`, `matroska`, `mpeg2ts`, `symphonia`, `ffmpeg-next`): merging and remuxing without re-encoding needs only box and element walking, which `src/container/` does in a few thousand lines with no new dependency (an FFI media library would add C and a licence to ship on Android); `clap` (four flags), `tokio`/`reqwest` (one request at a time is the common case; threads suffice for segments), `thiserror`/`anyhow` (one hand-written error enum), `url` (pulls the IDNA/ICU stack; `src/url.rs` is 250 lines and fuzzed), `chrono` (one date computation), `tempfile` in the library (tests only, if at all).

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

## aes 0.8 and cbc 0.1 (RustCrypto)

Why: HLS `EXT-X-KEY:METHOD=AES-128` encrypts every segment with AES-128-CBC
(RFC 8216); decrypting is the only way to play those streams, and yt-dlp does
it with pycryptodome. Hand-rolling AES is not an option (side channels, no
hardware acceleration); these are the maintained RustCrypto crates the
engineering skill already allows, `aes` picking the ARMv8 / AES-NI
instructions at run time. We use `cbc::Decryptor<Aes128>` block by block and
strip PKCS#7 padding ourselves, so the `block-padding` feature (and a direct
`cipher` dependency) is not needed. Tested against `openssl enc` output and
against segments encrypted by `ffmpeg -hls_key_info_file`.

Size: stripped release build (opt-level s, lto fat) with and without the two
crates: 2,476,336 vs 2,476,320 bytes on aarch64 macOS, a difference of 16
bytes. That is the measured number; x86_64 builds were not measured, and the
software fallback of `aes` is larger than the hardware path.

## src/container (no new crate)

Merging a video file and an audio file, rewrapping HLS (MPEG-TS) as MP4 and copying audio out of a
muxed file replaced the ffmpeg invocations (merge, remux and mp3 extraction) with `src/container/`: an MP4 reader and writer, a WebM/Matroska reader and writer
and an MPEG-TS demuxer, written against `std` only. No crate was added, no `Cargo.lock` line
changed and no native or C code was introduced (the Android library builds as before). The
crates considered and rejected are listed under "Deliberately not used" above.

Size: stripped release build (opt-level s, lto fat) on aarch64 macOS, before and after the
module: 4,604,448 vs 4,670,720 bytes, +66,272 bytes (about 65 KiB, 1.4%). The Android
`libtelluride_jni.so` (arm64-v8a, NDK 27.2, minSdk 24) is 5,337,840 bytes with it. Measured
with the full binaries, not per crate.
