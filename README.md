# Telluride

![Telluride Logo](logo/1024X1024-white-telluride-logo.png)

[![crates.io](https://img.shields.io/crates/v/telluride-rs.svg)](https://crates.io/crates/telluride-rs)
[![docs.rs](https://img.shields.io/docsrs/telluride-rs)](https://docs.rs/telluride-rs)
[![CI](https://github.com/frostwire/telluride/actions/workflows/rs-ci.yml/badge.svg)](https://github.com/frostwire/telluride/actions/workflows/rs-ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![API docs coverage](https://docs.frostwire.com/badges/telluride.svg)](https://docs.frostwire.com/telluride/)

### FrostWire's native media extractor and downloader. One small Rust binary, no Python, no yt-dlp at runtime.

Give Telluride the address of a page and it finds the video or audio on it, tells you about it as JSON, or downloads it. FrostWire Desktop runs it as a program, and FrostWire for Android loads it as a library through JNI.

Telluride started as a wrapper around [yt-dlp](https://github.com/yt-dlp/yt-dlp). From build 49 it is a rewrite in Rust with its own extractors and its own downloader. The extractors are ports of yt-dlp's, kept current with its fixes (see [Staying current with yt-dlp](#staying-current-with-yt-dlp)). The old Python implementation is tag [`telluride-build-48`](https://github.com/frostwire/telluride/tree/telluride-build-48).

**Telluride is a video backup tool. Use it for your own videos and for videos that are in the public domain, under a Creative Commons license, or otherwise legal for you to download. Please read the [Legal](#legal) section.**

|  | Python build 48 | Rust build 49 |
|---|---|---|
| Binary (macOS arm64) | about 17 MB | about 4 MB |
| Start-up | an interpreter unpacking itself | instant |
| Video metadata, warm | 1.3 to 1.6 s | 0.4 to 1.0 s |
| Runtime dependencies | Python, yt-dlp, PyInstaller bundle | none (a JavaScript engine, QuickJS, is built in) |

Measured on macOS arm64. The first request to a site that ships a new player version takes about 4 s while Telluride solves the player's challenge; the answer is cached on disk.

## Install

```bash
cargo install telluride-rs        # installs the `telluride` command
```

or download a binary for Linux, macOS or Windows from the [releases](https://github.com/frostwire/telluride/releases).

## Use it as a library

The package is `telluride-rs`; the library is imported as `telluride`.

```toml
[dependencies]
telluride-rs = "56"
```

```rust,no_run
use telluride::{api, http::UreqFetcher};

fn main() {
    let fetcher = UreqFetcher::new(false);
    match api::query_video_json(&fetcher, "https://video.example.com/watch?v=ID") {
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
cargo run --example extract_info -- https://video.example.com/watch?v=ID
```

Versions follow Telluride's build numbers (`56.0.0` is build 56): the command line output is a stable contract with FrostWire, the Rust API may change between builds. The minimum supported Rust version is 1.89. The `js` feature (on by default) embeds QuickJS to run the challenge solver some video websites need; `--no-default-features` builds without it.

## Usage

```
telluride URL            download the best video and audio into the current directory
telluride -a URL         keep only the audio, saved as it is (.mp3, .m4a, .webm; never re-encoded)
telluride -m URL         print metadata and the format list as JSON, download nothing
telluride -p URL         print up to 50 playlist or channel entries as JSON
```

Other flags: `-h`, and `--no-check-certificate` (insecure, only for use behind a TLS-inspecting proxy; certificates are verified by default).

**Telluride needs no ffmpeg at all.** It never looks for one and never starts another program. Everything is done in pure Rust, with no native media library (module `container`, see [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)):

- merging a separate video file and audio file into one (MP4, M4A, WebM or Matroska inputs, written as MP4, WebM or Matroska, depending on the codecs: H.264, H.265, AV1, VP9, AAC, Opus);
- turning an HLS download (MPEG-TS with H.264 and AAC) into a playable MP4;
- `-a` (audio only): the best audio stream is **saved as it is, never re-encoded**, so the extension names what the file holds and is *not always `.mp3`*: an mp3 is copied through untouched (`.mp3`), AAC in an MP4 container is `.m4a`, Opus or Vorbis in WebM is `.webm`, and `.ogg`, `.opus`, `.flac`, `.wav` and `.aac` keep their own. A site that only offers muxed video files gives up its audio track in pure Rust (an `.m4a` from an MP4, a `.webm` from a WebM). WebM audio gets the name `<title>-[<id>].audio.webm` so you can keep the video and audio in the same folder. The last name printed (`[download] Destination:`, or `[ExtractAudio] Destination:` for a track copied out of a muxed file) is the final file.

Samples are copied, never re-encoded. The rare inputs this code refuses are listed in the `container` module documentation (for example a WebM pair that would have to become MP4, or HLS with HEVC, MP3 or AC-3 audio); Telluride then keeps the best single file or the downloaded stream and says why.

The output is a contract with FrostWire (`TellurideParser`, `TellurideJSONResult`), pinned by `tests/test_output_contract.rs`: a banner line `Telluride Cloud Video Downloader. Build N`, JSON for `-m` and `-p`, `ERROR:` lines for failures, and yt-dlp-style progress lines while downloading.

## Supported sites

Telluride has dedicated extractors for many video websites, for audio and music websites, and for social media websites that happen to contain media (posts, reels, clips and live broadcast recordings), including a few adult video websites. The challenge solver some video websites need is built in. Any other page with a plain video or audio link, an `og:video` tag or a `<video>` element is handled by the generic extractor.

The target is the few hundred websites people actually paste into FrostWire, not all of yt-dlp's thousand. How they are chosen and what the limits are is in [`docs/SITES.md`](docs/SITES.md).

Honest limits:

- **Login-gated content** (private posts, protected tweets, age or region locks) fails with yt-dlp's wording; Telluride does not log in.
- **Some social media websites refuse logged-out clients** for their post pages; for those only the direct media links work.
- **Websites that work only with browser impersonation** are not supported: Telluride does not do that.
- **Dead links are dropped.** Some CDNs refuse plain MP4 links to anything but a browser; Telluride tests the direct links it finds and offers only the ones that answer.

## Building

You need [Rust](https://rustup.rs/) and a C compiler (QuickJS is built from source).

Everything goes through the `Makefile`; run `make` to list the commands.

```bash
make build         # target/release/telluride
make build-nojs    # without the JavaScript engine: smaller, without the challenge solver
make install       # into ~/.cargo/bin
make test          # all tests
make clippy        # strict lint: nothing is committed unless this is clean
make gates         # fmt, clippy, docs, tests, coverage floor: what CI runs
```

Release binaries for linux (x86_64, arm64), macOS (x86_64, arm64) and windows (x86_64) are built by `.github/workflows/rs-release.yml` when a `telluride-build-N` tag is pushed. The program is always named `telluride` (`telluride.exe` on Windows); each release download is an archive that holds only that file: `telluride_linux.<arch>.tar.gz`, `telluride_macos.<arch>.zip` and `telluride_windows.x86_64.zip`. macOS and Windows binaries from CI are unsigned; FrostWire signs and notarizes them before release.

### Android

`jni/` builds `libtelluride_jni.so`, the library FrostWire for Android loads. There is no Python runtime on Android any more, and no ffmpeg or other native media library (QuickJS is the only C code). It only extracts (`queryVideo`, `queryPlaylist`); the app downloads the media it lists. The pure-Rust `container` module that merges video and audio and remuxes HLS is compiled into the same library (it needs no JNI entry point until the app wants to call it). To use telluride-rs in your own Android app:

1. **Get the library.** Either download `libtelluride-android.zip` from a release (it holds `arm64-v8a/libtelluride_jni.so` and `x86_64/libtelluride_jni.so`, built with NDK 27.2 and `minSdk 24`), or build it yourself:

   ```bash
   rustup target add aarch64-linux-android x86_64-linux-android
   cargo install cargo-ndk
   export ANDROID_NDK_HOME=$HOME/Android/Sdk/ndk/27.2.12479018   # NDK 27.2: newer NDKs break the bindgen step
   make jni-android                    # writes jni/jniLibs/<abi>/libtelluride_jni.so
   ```

2. **Put the `.so` files in your app**, in `app/src/main/jniLibs/<abi>/libtelluride_jni.so` (Gradle packages that folder automatically). Add `ndk { abiFilters "arm64-v8a", "x86_64" }` to `defaultConfig` if you want to ship only these two. Each library is about 6 to 7 MB.

3. **Declare the class the library expects.** The native method names are fixed by the Java package and class, so it must be exactly this (you can only change it by changing the names in `jni/src/lib.rs` and rebuilding):

   ```java
   package com.frostwire.android.core;

   public final class TellurideNative {
       static { System.loadLibrary("telluride_jni"); }
       public static native String queryVideo(String pageUrl);     // JSON, an error object, or null
       public static native String queryPlaylist(String pageUrl);  // JSON, or an error object
       public static native String version();                      // "telluride-rs 56.0.0 (build 56)"
       public static native void init(String cacheDir, long jsMemoryLimitMb);
       public static native String warmUp();                       // player id, or null
   }
   ```

4. **Call it.** Every call blocks until the answer is ready: use a background thread, never the main thread. Call `init` once first; an app has no `HOME`, so give it a cache directory.

   ```java
   TellurideNative.init(context.getCacheDir().getAbsolutePath(), 0);   // 0 = default 256 MB JavaScript heap
   executor.execute(TellurideNative::warmUp);                           // optional: makes the first link fast

   String json = TellurideNative.queryVideo("https://video.example.com/watch?v=...");
   // {"type":"error","message":"..."} when it failed, the reason in words; null only if the library itself failed
   ```

   The JSON is the same one the command line prints with `-m` (title, thumbnail, duration and every format, worst to best). Parse it with `org.json` or any JSON library. `-p` playlists come from `queryPlaylist`.

5. **Network and permissions.** Add `<uses-permission android:name="android.permission.INTERNET"/>`. Telluride checks TLS certificates against the bundled roots, so no extra setup is needed. Keep R8/ProGuard from renaming the class: `-keep class com.frostwire.android.core.TellurideNative { native <methods>; }`.

The unit test that exercises these exact entry points in a real JVM is `tests/jni/JniSmokeTest.java` (`make jni-test`).

### Use from Java (desktop and server)

On a desktop or server JVM we recommend integrating with the **command-line program** instead of a JNI library: run `telluride -m URL` (or `-p URL`) with `ProcessBuilder`, read the JSON from standard output and treat any line containing `ERROR:` as a failure. That is how FrostWire Desktop uses it. It is a 4 MB program with no runtime dependencies, a crash in it cannot take your JVM down, and every release publishes it for Linux, macOS and Windows.

The same JNI crate also builds for a regular JVM, so you can load it with `System.loadLibrary` exactly like on Android (the same `TellurideNative` class above, on the library path). We **do not build or publish** those libraries with releases, but the targets exist:

```bash
make jni                                  # this machine: libtelluride_jni.dylib / .so / telluride_jni.dll in jni/target/release
make jni TARGET=aarch64-apple-darwin      # another Rust target (installed with rustup target add)
```

To get all five (Linux x86_64 and arm64, macOS arm64 and x86_64, Windows x86_64) run the **telluride-rs JNI library for desktop JVMs (manual)** workflow from the Actions tab (`.github/workflows/rs-jni-desktop.yml`); the libraries come out as workflow artifacts. Run them with `java -Djava.library.path=<dir> ...`.

## Development

All tests live in `tests/`, separate from `src/`.

```bash
make clippy                      # strict lint (-D warnings); must be clean before every commit
make gates                       # fmt, clippy, docs, tests, coverage floor
make tools-test                  # the Python tooling's tests
make live                        # live network smoke tests
make fuzz-list                   # the fuzz targets; make fuzz TARGET=<name> runs one
make health                      # extractor health check on this machine
make update                      # newest compatible dependencies (make outdated: what is still behind)
```

Releases are one command on the maintainer's Mac:

```bash
make release-preflight           # tools, DigiCert token and signing identity are there
make release                     # dry run for the build number in Cargo.toml
make release GO=1                # tag, CI build, sign, notarize, publish, point frostwire.com at it
make release-status              # which phases are done (a failed run restarts where it stopped: FROM=<phase>)
make release-bump                # FrostWire's telluride submodule to the new release
make release-crates GO=1         # publish the crate to crates.io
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

Telluride is not affiliated with the yt-dlp project. Its extractors are ports of yt-dlp's work, and its challenge solver for video websites is yt-dlp's public-domain [yt-dlp-ejs](https://github.com/yt-dlp/ejs). Thank you to everyone who maintains them.

## Legal

**What Telluride is for.** Telluride is a backup tool for video and audio. It lets you keep a copy of *your own* videos, of works in the **public domain**, of works released under a **Creative Commons** (or similar open) license, and of any other content you have the right to download. That matters well beyond convenience: independent journalists, educators, archivists and ordinary people have seen videos disappear when a platform, a government or an account owner took them down. A tool that lets anyone keep a copy of what they are allowed to keep is one of the ways to push back against censorship and the loss of the public record.

**What it is not for.** Do not use Telluride to download or share content you do not have the right to copy. Downloading Telluride, running it, or reading its code is not a permission or a license to obtain or distribute unauthorized files, and it is illegal in most countries to copy or distribute copyrighted works without the permission of their owners. The people who write and release Telluride condemn copyright infringement, in the same way FrostWire does in its [terms and legal notices](https://www.frostwire.com/legal).

**You are responsible for what you download.** What you download, where you keep it and what you do with it is your decision and your responsibility. Check the license of a work and the terms of the site you take it from, and follow the laws that apply to you. Telluride does not decide for you whether a download is lawful, and nothing here is legal advice.

**What Telluride does not do.**

- It does not decrypt DRM. When a site only offers protected media, Telluride says so instead of working around it.
- It does not log in, buy or subscribe on your behalf, and it does not host, index or distribute any media. It reads the same public pages and files a browser would, and downloads what the site offers to anyone who asks.
- It carries no media of its own. The videos you fetch come from the sites you point it at, not from us.

**Third-party names.** Site and company names that appear in this repository (for example in the list of supported sites, in tests and in documentation) belong to their owners and are used only to say what works with what. Telluride is not affiliated with, endorsed by or sponsored by any of them, nor by the yt-dlp project.

**No warranty.** Telluride is provided under the [MIT License](LICENSE) "as is", without warranties of any kind, and its authors are not liable for how it is used. Sites change and so do laws: check that what you are about to download is yours to download.

Legal content to try it on: works released under a Creative Commons license, public domain films and recordings, and your own videos.

## License

[MIT](LICENSE). Copyright (c) 2020-2026 FrostWire LLC.

Telluride is MIT licensed. MIT is permissive and compatible with the GPL, so Telluride can be bundled with FrostWire (GPL 3.0) and used from projects under permissive licenses; all its dependencies are under MIT, Apache 2.0, ISC, BSD, Zlib or similar permissive licenses. The extractors are ports of [yt-dlp](https://github.com/yt-dlp/yt-dlp)'s work, which is in the public domain (Unlicense).

## Donations

If you find this software useful, please support or donate to this project what you can at [https://www.frostwire.com/give](https://www.frostwire.com/give)
