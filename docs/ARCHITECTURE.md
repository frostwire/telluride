# Telluride architecture

This is the map of the codebase: what each module is for, how a URL becomes JSON, and the
rules that keep it testable. Names in `code font` are rustdoc items; the generated API docs
(`cargo doc --open`, or docs.rs once published) are the reference, this file is the tour.

Contents: [Shape](#shape-of-the-crate) / [Module map](#module-map) / [Data flow](#data-flow) /
[The Fetcher](#the-fetcher-abstraction-and-testing-strategy) /
[Extractor registry](#the-extractor-registry-buildrs) / [The probe](#the-probe) /
[Caching](#caching) / [FrostWire contract](#the-frostwire-contract-and-jni) /
[Fuzzing](#fuzzing) / [Gates](#gates)

## Shape of the crate

One Cargo package, `telluride-rs`, at the repository root:

| Artifact | Path | Role |
|----------|------|------|
| library `telluride` | `src/lib.rs` | everything below; no I/O except through `http::Fetcher` |
| binary `telluride` | `src/main.rs` | four lines: build a `UreqFetcher`, call `app::run`, exit |
| examples | `examples/*.rs` | runnable tutorials (`custom_fetcher` is the offline one) |
| benches | `benches/*.rs` | Criterion: parsers, downloader |
| tests | `tests/` | **all** tests; there are no `#[cfg(test)]` modules in `src/` |
| fuzz targets | `fuzz/` | cargo-fuzz package with its own `[workspace]` (nightly) |
| JNI library | `jni/` | separate crate (`libtelluride_jni.so`) that wraps `api` for Android |
| code generation | `build.rs` | generates the extractor registry |

Dependencies are deliberately few (`serde`, `serde_json`, `regex`, `quick-xml`, `ureq`,
`rquickjs` optional, `unicode-normalization`, `aes`, `cbc`); every new one is justified in
`docs/DEPENDENCIES.md`. There is no `clap`, no async runtime, no `url` crate.

## Module map

```
                       +-------------------------------+
   main.rs / jni  ---> |  app (run, extract_video, ...) | <--- api (JSON in-process)
                       +---------------+---------------+
                                       |
         cli (flags)        normalize   |   probe (dead-link check)
                                       v
                             extractor (registry, Extractor trait)
                              |   one module per site, generic last
                              v
        scrape  html  kvs  formats(m3u8, mpd, sort, codecs)  js (challenge solver)
                              |
                              v
                  model (Info, Format, Playlist)   error   util   url
                              |
                              v
                       http (Fetcher trait) ---> UreqFetcher (the only network code)
                              ^
                       download (selects, transfers, merges) uses Fetcher too
                              |
                              v
                       container (mp4, mkv, mpegts: merge, remux), no network
```

| Module | Role | Notes |
|--------|------|-------|
| `app` | the program: banner, `run`, `extract_video`, `extract_playlist`, `clean_entries` | the shared core of CLI and JNI |
| `api` | `query_video_json`, `query_video_answer`, `query_playlist_json`, `warm_up`, `version` | never panics; mirrors the old Python/Chaquopy contract |
| `cli` | `Args`, `parse`, `HELP` | hand-written; ignores unknown flags like `parse_known_args` |
| `error` | `Error` enum, `Result` | one variant per failure class; `Display` is the `ERROR:` text |
| `model` | `Info`, `Format`, `Entry`, `Playlist`, `Extracted` | serialize to FrostWire's JSON keys |
| `http` | `Fetcher`, `Request`, `Response`, `Stream`, `UreqFetcher`, `get_ok`, `std_headers` | the only door to the network |
| `url` | `Url`, percent encoding | tiny, panic-free; a fuzz target |
| `html` | meta tags, `<video>`/`<source>`, JSON-LD | regex scanners, linear time |
| `scrape` | JSON lookups, HLS/DASH expansion, `new_info`/`finish`, `delegate` | the helpers of every extractor |
| `kvs` | the "Kernel Video Sharing" player (many tube sites) | called first by `generic` |
| `util` | duration/date/count parsing, `html_unescape`, `par_map`, `truncate_for_log` | total functions over untrusted text |
| `normalize` | channel URL to its Videos tab; `TAB_IDS` | applied before playlist extraction |
| `probe` | the central dead-link check | see [The probe](#the-probe) |
| `formats` | `sort` (yt-dlp order), `codecs`, `m3u8`, `mpd` | pure parsers; fuzz targets |
| `extractor` | trait, `Context`, generated `REGISTRY`, `find`, `extract`, one module per site | see below |
| `download` | format choice, HTTP/HLS/DASH transfer, video+audio merge, HLS fix-up, progress lines; audio-only mode (stream saved as it is, or its audio track copied out) | speaks yt-dlp-shaped output |
| `container` | MP4 and WebM/Matroska readers and writers, an MPEG-TS demuxer, `merge`, `remux_ts` | pure Rust, no ffmpeg; fuzz targets `mp4_read`, `mkv_read`, `ts_demux` |
| `js` | QuickJS solver and on-disk cache (feature `js`) | player `n`/`sig` challenges |

## Data flow

```
page URL
  |  app::extract_video(&Context, url)
  v
extractor::extract
  |  Url::parse            -> Error::InvalidUrl
  |  extractor::find       -> first Extractor::suitable(url); else Error::Unsupported
  v
Extractor::extract(&Context, &Url)         every request: ctx.fetcher
  |  fetch pages / APIs, scrape, expand manifests (formats::m3u8 / mpd)
  |  scrape::finish: sort worst -> best, unique ids, default container
  v
Extracted::Video(Info) | Extracted::Playlist
  |  (a playlist is resolved to its first entry for -m)
  v
app::extract_video, after the extractor:
  |  default_referer         each format gets the page URL as Referer (one video website exempt)
  |  probe::check_info       drop dead links, unwrap playlists served as files
  |  expand_deferred         only if a plain file was found dead
  v
Info
  |  app::with_format_headers   every format carries std_headers + page + own headers
  v
JSON  (app::run prints it after the banner; api::* returns it as a String)
  or download::download(&Context, &Info, audio_only, out)
```

Two properties to keep in mind:

- **Formats are ordered worst to best.** The last one is the default. `scrape::finish` sorts
  with `formats::sort::sort_formats`; an extractor with a site-specific order uses
  `scrape::finish_ordered`.
- **An `Info` is built bottom-up.** `scrape::new_info` sets identity, the extractor adds formats
  and metadata, `finish` validates. An error in the middle is an `Error`, never a panic.

Errors: `Error::Network` (transport), `Error::Http {status, url}`, `Error::Parse`,
`Error::Unsupported`, `Error::Extractor {extractor, message}` (a site-specific reason, shown to
the user), plus `Io`, `Download`, `Postprocessing`, `Js`, `Usage`, `InvalidUrl`. Response bodies
are never put in an error message (they can carry tokens); use `util::truncate_for_log` for
anything untrusted.

## The Fetcher abstraction and testing strategy

`http::Fetcher` has two required methods, `fetch` (whole body in memory, for pages and
manifests) and `open` (a streaming `Stream`, for media and the probe), and two provided methods,
`fetch_page` (defaults to `fetch`) and `persist_cache`. The trait is `Sync` because the probe and
`util::par_map` call one fetcher from several threads. A non-2xx status is *data* (`Response::status`); only transport failures are
`Error::Network`. `http::get_ok` is the usual "require 2xx" wrapper and turns a Cloudflare bot
check into a readable `Error::Extractor`.

**Rule:** extractors, the probe and the downloader never build an HTTP client; they receive
`&dyn Fetcher`. This yields:

- *Offline tests.* `tests/common/mod.rs::MockFetcher` serves recorded fixtures from
  `tests/fixtures/<area>/` keyed by URL and records every request seen. Loopback servers
  (`tests/common/loopback.rs`) cover the downloader's real socket paths.
- *Portability.* The CLI builds a `UreqFetcher`; the Android library keeps one for the process;
  an application can plug in its own stack. See `examples/custom_fetcher.rs` for a
  self-contained tutorial.
- *One place for network policy.* `UreqFetcher` gives DNS and connect 15 s each. Buffered
  responses have a 60 s total limit and a 64 MiB cap. Only the generic extractor uses
  `fetch_page`. For 2xx `video/*` and `audio/*` responses it keeps the status, headers and
  final URL and skips the body. For successful `application/octet-stream` and
  `binary/octet-stream` responses it keeps at most 1 KiB unless the prefix identifies HTML,
  which it reads in full. The generic extractor checks the final URL, the
  `Content-Disposition` filename and then the bytes for a known media extension.
  Only the URL supplies the direct link's title and id. Manifest readers use `fetch` so even playlists served as
  `audio/mpegurl` are read in full. A stream has 60 s for
  the response headers, then no total limit: only 30 s for each network read. An explicit request timeout sets a total deadline for
  either operation. The same agent handles gzip, TLS and redirects.

Test conventions (details in `skills/rust-engineering/SKILL.md`):

- every test is an integration test in `tests/test_<topic>.rs`; if a helper needs testing it is
  made `pub`, never `pub(crate)`;
- every extractor has a `suitable` test, a fixture-driven extraction test asserting the fields
  FrostWire reads, and a failure-path test returning an `Error`;
- live-network tests are `#[ignore]` and run with `cargo test -- --ignored` as the pre-release
  smoke gate, never in CI;
- documentation examples are doc-tests: offline ones run, network ones are `no_run`.

## The extractor registry (build.rs)

`extractor::Extractor` has three methods: `key()` (yt-dlp's `extractor_key`, e.g. `Generic`),
`suitable(&Url) -> bool` (offline, cheap, no I/O) and `extract(&Context, &Url)`.

`build.rs` scans `src/extractor/`, declares every `<name>.rs` (or `<name>/mod.rs`) except
`generic` and `mod` as a module, and writes `registry.rs` into `OUT_DIR`, included by
`extractor/mod.rs`:

```rust
pub static REGISTRY: &[&dyn Extractor] = &[ &aaa::EXTRACTOR, /* ...alphabetical... */ &generic::Generic ];
```

So **adding a site is adding one file** that exports `pub static EXTRACTOR: <Type> = <Type>;`;
no shared list is edited and merge conflicts cannot happen there. Rules that keep it sound:

- `suitable` checks must be *disjoint* between specific extractors (`tests/test_registry.rs`,
  `tests/test_site_registry.rs` and the `SAMPLE_URLS` in `scrape` enforce that every sample is claimed by exactly the extractor it
  is listed for). The order is alphabetical and carries no meaning except that `Generic`, which
  accepts everything, is last.
- an extractor ported from yt-dlp is recorded in `docs/PORTED.tsv` with the yt-dlp commit it
  mirrors; `tools/extractor_sync.py` reports drift.
- an extractor that finds another site's embed hands the URL back with `scrape::delegate`
  (bounded to three hops).

`extractor::find(&Url)` returns the first suitable extractor; `extractor::extract(&Context, &str)`
parses, finds and runs it.

## The probe

`probe` is the *central* dead-link check (yt-dlp's `_check_formats`): extractors list links as
the page gives them and never validate them. After an extractor answers, `probe::check_info`
(called from `app::extract_video`, so the CLI and JNI both get it):

1. selects the direct links (`probe::is_direct`: http(s), not HLS or DASH) among the
   `MAX_PROBED` (12) best formats;
2. asks each, at the same time and for at most `PROBE_TIMEOUT` (3 s), for its first 256 bytes
   through `Fetcher::open` with `Range: bytes=0-255` and the format's own headers;
3. drops a link only on a definite client refusal (`is_refusal`: 4xx except 429) or when a 2xx
   answer is a web page (`classify` gives `Served::Page`: a login or error page);
4. replaces a link that really serves an HLS playlist or DASH manifest (KVS sites redirect
   `get_file/...mp4/` to one) by the streams it lists, listing links that lead to the same
   playlist once;
5. keeps everything on a 2xx media answer, a 429, a 5xx, a timeout or a dropped connection;
6. reports `Error::Download("Requested format is not available")` if nothing is left.

`probe::EXEMPT` (one video website) skips the check: that website validates its own links and
has dozens of formats. A page that *is* the file (a direct link the user gave) is not probed. An extractor
must not make its own HEAD/range requests to validate links and must not drop a link because a
CDN refuses non-browser clients. The downloader sniffs too (it refuses a web page body and runs
a playlist body as HLS), so a playlist is never saved as an `.mp4`.

## Caching

Telluride keeps no cache of extraction results; each run starts cold. Two small, optional,
on-disk caches exist, both written atomically (temp file plus rename), tolerant of corruption
(a bad entry is a miss) and silently disabled when no directory is available:

- **Player challenge cache** (`js::ChallengeCache`): solved `n`/`sig` answers and the
  preprocessed player, in the cache directory, one JSON file per key. Keys include the player id
  and `js::SOLVER_VERSION`, so a new solver bundle never reads old entries. A warm query skips
  the 2-3 MB player download and the ~2 s parse. `api::warm_up` fills it in the background.
- **Site public keys** (an API client id scraped from a site's own script): stored only when `Fetcher::persist_cache()`
  is true, i.e. only for the real network. Test doubles answer `false`, so no test ever writes
  to the user's cache or reads what another test left.

The directory is, in order: `js::set_cache_dir` (the Android layer calls it; there is no
`HOME`), `$TELLURIDE_CACHE_DIR`, then the platform default (`~/.cache/telluride`,
`~/Library/Caches/com.frostwire.Telluride`, `%LOCALAPPDATA%\Telluride\Cache`). Memory of the JS
engine is capped by `js::MEMORY_LIMIT` (256 MiB), changeable with `js::set_default_memory_limit` or
`TELLURIDE_JS_MEMORY_MB`.

## Containers: merging, remuxing and copying audio without ffmpeg

`download` needs three container operations and Telluride needs no ffmpeg at all, because all of them
only move compressed samples from one wrapper to another (nothing is decoded or re-encoded):

- **Merge** a video-only file and an audio-only file into one (`container::merge`, yt-dlp's
  `FFmpegMergerPP`). Inputs are sniffed, not trusted by extension: MP4-family files (progressive,
  or fragmented as DASH and large video websites serve them, any codec, sample entries copied
  verbatim) and WebM/Matroska files. The output container follows `select::merge_ext`: MP4 for
  MP4 inputs, WebM or Matroska when the codecs need it (H.264, H.265, AV1, VP9, AAC, Opus, MP3 are
  mapped; AV1 in an MP4 next to Opus in a WebM becomes a WebM). The MP4 output is progressive
  (`ftyp`, `mdat`, then `moov`; samples in one-second chunks, edit lists that keep B-frame delay,
  AAC priming and the offset between tracks); the Matroska output has a `SeekHead`, `Cues` and
  clusters of at most five seconds.
- **Remux HLS** (`container::remux_ts`, `FFmpegFixupM3u8PP`): a minimal MPEG-TS demuxer (PAT, PMT,
  PES with 33-bit timestamps) for H.264 and ADTS AAC, producing an MP4 with an `avcC` built from
  the stream's SPS/PPS and AAC stripped of its ADTS headers (what `aac_adtstoasc` does).
- **Copy audio out** (`container::extract_audio`, `-a` on a site that only has muxed files): the first
  audio track of an MP4-family file becomes an audio-only MP4 (`.m4a`), of a WebM/Matroska file a
  WebM (Opus, Vorbis) or Matroska (`.mka`). When the site has an audio-only stream, `-a` does not
  even do that: the stream is saved untouched under the extension that names it (`download::audio_ext`:
  an mp3 stays `.mp3`, MP4-family audio is `.m4a`, WebM `.webm`, `ogg`/`opus`/`flac`/`wav`/`aac` keep
  theirs). Both paths save WebM audio as `<title>-[<id>].audio.webm` so the video keeps
  `<title>-[<id>].webm`. FrostWire reads the final name from the
  `[download] Destination:` line, or from `[ExtractAudio] Destination:` when the file was copied out of a
  muxed download.

Layout of `src/container/`:

| File | Role |
|---|---|
| `mod.rs` | `Track`, `TrackMeta`, `Sample` (offset, size, times, sync flag), `MuxError`, sniffing, caps |
| `mp4_read.rs`, `mp4_write.rs` | ISO box reader (progressive and fragmented) and streaming writer |
| `mkv_read.rs`, `mkv_write.rs` | EBML reader (unknown sizes, block groups) and streaming writer |
| `ts.rs`, `avc.rs` | MPEG-TS demuxer and the H.264 helpers (Annex B, SPS, `avcC`) |
| `join.rs` | `merge`, `merge_files`, `remux_ts_file`, `extract_audio`, the interleaving and the timeline maths |

Readers produce sample *tables* that point into the source file; bytes are copied when a writer
asks, so memory is the table, not the media. Every length is checked against the data that is
there, tables are capped (`MAX_SAMPLES`, `MAX_BOX`, `MAX_SAMPLE_SIZE`, `MAX_TIME`) and the three
readers have fuzz targets (`mp4_read`, `mkv_read`, `ts_demux`) that also assert round trips.

What is refused (`MuxError::Unsupported`) is documented in `container`'s module docs: WebM or
Matroska inputs written as MP4, laced or encrypted Matroska, TS with HEVC, MPEG-2, MP3, AC-3 or
LATM. `download` then keeps the best single file (merge) or the downloaded stream with a warning
(HLS). **Telluride needs no ffmpeg at all**: it never looks for one and never starts a process
(`tests/test_no_process_spawn.rs` pins that).

## The FrostWire contract and JNI

FrostWire parses what Telluride prints, so this is API. It is pinned by
`tests/test_output_contract.rs`; changing any of it means changing FrostWire in the same series.

- **Banner:** stdout starts with `Telluride Cloud Video Downloader. Build N` (`app::BUILD`,
  equal to the crate's major version); the banner never contains `{`, because FrostWire starts
  the JSON at the first `{` of stdout.
- **`-m URL`:** one JSON object, a serialized `model::Info` (+ per-format `http_headers` from
  `app::with_format_headers`). Codecs that are unknown print as `null`, like yt-dlp.
- **`-p URL`:** a playlist object, `model::Playlist` with `"type": "playlist"`, at most
  `MAX_PLAYLIST_ENTRIES` (50) entries; tab pseudo-entries and empty rows removed (`clean_entries`).
- **Errors:** any stdout line containing `ERROR:`; exit status non-zero. The text is
  `Error`'s `Display`.
- **Download mode:** `[download] Destination: <file>` and yt-dlp-shaped progress lines
  (`[download]  45.3% of   12.30MiB at    1.20MiB/s ETA 00:10`).

On Android there is no process to spawn. `jni/` (a separate crate, `panic = "unwind"` so every
entry point can catch panics) exposes `com.frostwire.android.core.TellurideNative`
(`queryVideo`, `queryPlaylist`, `version`, `init`, `warmUp`) over `api`:
`query_video_json` returns the JSON or `None`, `query_playlist_json` returns JSON or
`{"type":"error","message":...}`, `query_video_answer` keeps the reason. `init` sets the cache
directory and JS memory limit from the app's memory class.

## Fuzzing

Every parser or decoder of untrusted input has a cargo-fuzz target in `fuzz/fuzz_targets/`
(nightly, own `[workspace]`): `url_parse`, `html_scrape`, `cli_parse`, `util_parsers`,
`m3u8_master`, `m3u8_media`, `mpd_parse`, `sort_formats`, `sniff_and_challenge`, `site_pages`
(arbitrary bodies through every extractor, using `scrape::SAMPLE_URLS`), `app_pipeline`,
`api_answer`, `js_solver_input`, the container readers `mp4_read`, `mkv_read` and `ts_demux`, and more. Targets assert invariants (round trips, typed
rejection, bounds), not just "no panic". CI builds every target on each push and runs them for
a fixed time on a schedule (`.github/workflows/rs-fuzz.yml`).

Every crash is minimized into a named regression test (`tests/test_fuzz_regressions.rs`) with
its input stored under `tests/fixtures/fuzz/<target>/`, and the input is added to the corpus.

## Gates

`make gates` (see `make` for every command) is what must pass before a commit is called done:

1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings` (the library, tests, examples, benches) and the
   same for `jni/`
3. `make doc` builds the API documentation with warnings treated as errors
4. `cargo test` (unit-less: integration tests, doc-tests, examples compile)
5. `cargo llvm-cov` with a line-coverage floor that is only ever raised

`make msrv` type-checks the crate and `jni/` with the oldest Rust that `Cargo.toml` promises
(`rust-version`), in its own CI job, so a dependency update can't raise it unnoticed.

Dependencies are policed by `make deny` (`deny.toml`: RustSec advisories, licenses, duplicate and
wildcard crates, allowed sources) for the crate and for the Android library, which has its own
lockfile in `jni/`. CI runs it on dependency changes and daily
(`.github/workflows/rs-audit.yml`); Dependabot opens weekly grouped pull requests for Cargo and the
actions (`.github/dependabot.yml`).

Documentation is part of the contract: `make doc` (`RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`) must be
clean, doc-tests must run offline (`no_run` for anything that touches the network), and every
public item carries `///` docs that say why it exists, not only what it does.
