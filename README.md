# Telluride

![Telluride Logo](logo/1024X1024-white-telluride-logo.png)

[![crates.io](https://img.shields.io/crates/v/telluride-rs.svg)](https://crates.io/crates/telluride-rs)
[![docs.rs](https://img.shields.io/docsrs/telluride-rs)](https://docs.rs/telluride-rs)
[![CI](https://github.com/frostwire/telluride/actions/workflows/rs-ci.yml/badge.svg)](https://github.com/frostwire/telluride/actions/workflows/rs-ci.yml)
[![License](https://img.shields.io/crates/l/telluride-rs.svg)](LICENSE)

### FrostWire's native media extractor and downloader. One small Rust binary, no Python, no yt-dlp at runtime.

Give Telluride the address of a page and it finds the video or audio on it, tells you about it as JSON, or downloads it. FrostWire Desktop runs it as a program, and FrostWire for Android loads it as a library through JNI.

Telluride started as a wrapper around [yt-dlp](https://github.com/yt-dlp/yt-dlp). From build 49 it is a rewrite in Rust with its own extractors and its own downloader. The extractors are ports of yt-dlp's, kept current with its fixes (see [Staying current with yt-dlp](#staying-current-with-yt-dlp)). The old Python implementation is tag [`telluride-build-48`](https://github.com/frostwire/telluride/tree/telluride-build-48).

|  | Python build 48 | Rust build 49 |
|---|---|---|
| Binary (macOS arm64) | about 17 MB | about 4 MB |
| Start-up | an interpreter unpacking itself | instant |
| YouTube metadata, warm | 1.3 to 1.6 s | 0.4 to 1.0 s |
| Runtime dependencies | Python, yt-dlp, PyInstaller bundle | none (a JavaScript engine, QuickJS, is built in) |

Measured on macOS arm64. The first YouTube request for a new player version takes about 4 s while it solves the player; the answer is cached on disk.

## Install

```bash
cargo install telluride-rs        # installs the `telluride` command
```

or download a binary for Linux, macOS or Windows from the [releases](https://github.com/frostwire/telluride/releases).

## Use it as a library

The package is `telluride-rs`; the library is imported as `telluride`.

```toml
[dependencies]
telluride-rs = "49"
```

```rust,no_run
use telluride::{api, http::UreqFetcher};

fn main() {
    let fetcher = UreqFetcher::new(false);
    match api::query_video_json(&fetcher, "https://www.youtube.com/watch?v=aqz-KE-bpKQ") {
        Some(json) => println!("{json}"),
        None => eprintln!("nothing found"),
    }
}
```

For typed results call `telluride::app::extract_video` and read `Info` (title, thumbnail, duration and every format, worst to best). Every byte of network traffic goes through one trait, `http::Fetcher`, so you can run the whole pipeline over canned pages in your own tests.

The full manual is on [docs.rs/telluride-rs](https://docs.rs/telluride-rs); [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) explains how the pieces fit. Runnable examples live in [`examples/`](examples):

| Example | Shows | Network |
|---|---|---|
| `custom_fetcher` | the whole pipeline over an in-memory `Fetcher` (a tutorial) | no |
| `pick_format` | sorting and choosing formats yt-dlp style | no |
| `parse_url` | the `url` module and which extractor claims a URL | no |
| `extract_info` | extract any URL to typed `Info` | yes |
| `list_playlist` | list up to 50 entries of a playlist or channel | yes |

```bash
cargo run --example custom_fetcher
cargo run --example extract_info -- https://vimeo.com/76979871
```

Versions follow Telluride's build numbers (`49.0.0` is build 49): the command line output is a stable contract with FrostWire, the Rust API may change between builds. The minimum supported Rust version is 1.85. The `js` feature (on by default) embeds QuickJS to run YouTube's challenge solver; `--no-default-features` builds without it.

## Usage

```
telluride URL            download the best video and audio into the current directory
telluride -a URL         keep only an .mp3 (needs ffmpeg)
telluride -m URL         print metadata and the format list as JSON, download nothing
telluride -p URL         print up to 50 playlist or channel entries as JSON
```

Other flags: `-h`, and `--no-check-certificate` (insecure, only for use behind a TLS-inspecting proxy; certificates are verified by default).

Merging video and audio, extracting mp3 and fixing up HLS need [ffmpeg](https://ffmpeg.org/) next to the binary or on the `PATH`. Without it, Telluride says so and stops.

The output is a contract with FrostWire (`TellurideParser`, `TellurideJSONResult`), pinned by `tests/test_output_contract.rs`: a banner line `Telluride Cloud Video Downloader. Build N`, JSON for `-m` and `-p`, `ERROR:` lines for failures, and yt-dlp-style progress lines while downloading.

## Supported sites

YouTube (with the challenge solver built in), Facebook, Instagram, Threads, X (Twitter), TikTok, Reddit (`v.redd.it` only, see below), Vimeo, Twitch (clips and VODs), SoundCloud, Bandcamp, Mixcloud, Bluesky, Pinterest, Flickr, Imgur, Rumble, BitChute, Rutube, OK.ru, Streamable, Coub, TED, PeerTube, Internet Archive, Wikimedia Commons, Jamendo, Audius, BandLab, Audioboom, Spreaker, Simplecast, Vocaroo, Vidyard, Vidlii, Medal, XVideos, XNXX, xHamster, Pornhub, RedTube, YouPorn and Eporner. Any other page with a plain video or audio link, an `og:video` tag or a `<video>` element is handled by the generic extractor.

The target is the few hundred sites people actually paste into FrostWire, not all of yt-dlp's thousand. The ranked list and what is still to do is in [`docs/SITES.md`](docs/SITES.md).

Honest limits:

- **Login-gated content** (private posts, protected tweets, age or region locks) fails with yt-dlp's wording; Telluride does not log in.
- **Reddit post pages** are refused to logged-out clients by Reddit itself; only `v.redd.it` links work.
- **Dailymotion and Bilibili** are not supported: they work only with browser impersonation, which Telluride does not do.
- **Dead links are dropped.** Some CDNs refuse plain MP4 links to anything but a browser; Telluride tests the direct links it finds and offers only the ones that answer.

## Building

You need [Rust](https://rustup.rs/) and a C compiler (QuickJS is built from source).

```bash
cargo build --release        # target/release/telluride
cargo build --release --no-default-features   # without the JavaScript engine: smaller, no YouTube
```

Release binaries for linux (x86_64, arm64), macOS (x86_64, arm64) and windows (x86_64) are built by `.github/workflows/rs-release.yml` when a `telluride-build-N` tag is pushed. The artifacts are named `telluride_linux.<arch>`, `telluride_macos.<arch>` and `telluride.exe`. macOS and Windows binaries from CI are unsigned; FrostWire signs and notarizes them before release.

### Android

`jni` builds `libtelluride_jni.so`, which FrostWire for Android loads as `com.frostwire.android.core.TellurideNative`. The Android build runs `cargo ndk` for arm64-v8a and x86_64 (NDK 27.2). There is no Python runtime on Android any more.

## Development

All tests live in `tests/`, separate from `src/`.

```bash
./tools/gates.sh                 # fmt, clippy -D warnings, tests, coverage floor (90%)
cargo test -- --ignored          # live network smoke tests
cargo +nightly fuzz list         # 16 fuzz targets
```

CI runs the gates on every push, a short fuzz run on every push and a longer one nightly, and a weekly drift report against yt-dlp. Read [`AGENTS.md`](AGENTS.md) before changing anything, and [`docs/DEPENDENCIES.md`](docs/DEPENDENCIES.md) before adding a dependency: every one has to earn its place.

The daily extractor health check is described in [`docs/HEALTH.md`](docs/HEALTH.md).

New sites start from `src/extractor/example_site.rs` and the tutorial in the `extractor` module docs; each extractor is one file that registers itself through `build.rs`.

## Staying current with yt-dlp

Sites change every week, and yt-dlp's maintainers fix their extractors within days. Telluride mirrors those fixes instead of rediscovering them:

- [`docs/PORTED.tsv`](docs/PORTED.tsv) records, for every extractor, the yt-dlp file and commit it was ported from.
- [`docs/YTDLP_BASELINE`](docs/YTDLP_BASELINE) is the last yt-dlp commit that was read in full.
- `tools/extractor_sync.py` reports what changed upstream since then, and the weekly workflow `rs-extractor-drift.yml` files it.
- The skill [`skills/telluride-extractor-sync`](skills/telluride-extractor-sync/SKILL.md) is the procedure: triage each upstream commit, port the fix test-first against a freshly recorded page, advance the ledger. Its first section holds the version last synced.

Telluride is not affiliated with the yt-dlp project. Its extractors are ports of yt-dlp's work, and its YouTube challenge solver is yt-dlp's public-domain [yt-dlp-ejs](https://github.com/yt-dlp/ejs). Thank you to everyone who maintains them.

## License

```
Copyright 2020-2026 FrostWire LLC.

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    https://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.
```

## Donations

If you find this software useful, please support or donate to this project what you can at [https://www.frostwire.com/give](https://www.frostwire.com/give)
