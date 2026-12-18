---
schema_version: 3
name: telluride-release-pipeline
description: Release a new Telluride build (FrostWire's media extractor, Rust crate telluride-rs at the repo root) in ONE step from the maintainer's Mac - tools/release.sh N --go pushes the tag, waits for the CI build, downloads the binaries, signs and notarizes the macOS ones, signs the Windows one with the DigiCert USB token, creates the GitHub release with a blog post draft, publishes it and points frostwire.com at it. Phased and restartable. Use when asked to "release telluride build N", "one step release", "sign telluride", or to sync FrostWire's telluride submodule.
tags: [frostwire, telluride, rust, release, codesign, notarization, jsign, github-releases, crates-io]
triggers: [telluride release, release telluride, telluride build, one step release, sign telluride, sync telluride submodule, publish telluride-rs]
---

# telluride-release-pipeline

Same model as FrostWire's `./release`: **CI builds, the maintainer's Mac signs.** There are no signing secrets in GitHub; CI (`.github/workflows/rs-release.yml`) only builds and smoke-tests the binaries and uploads them as artifacts. Everything else is `tools/release.sh`, also reachable as `make release` (dry run), `make release GO=1`, `make release-status`, `make release-bump`, `make release-crates`.

## Before

1. Land the work; run `telluride-extractor-sync`, `tools/gates.sh`, `cargo test -- --ignored` (live smoke) on a few URLs.
2. `Cargo.toml` major version == build number N (pinned by a test); add the dated entry `build N - mon/dd/yyyy` to `changelog.txt`; write `release/summary.txt` as one line `build N: what changes for users` (plain words, no site names, lower case first word, no final period, short enough for the tweet: `tools/release_summary.py check N`); push master (HEAD must equal origin/master).
3. Plug in the DigiCert USB token (the Windows phase needs it; frostwire-tools reads its password, this repo never sees it).

## Run it

```
tools/release.sh N              # dry run: the plan and the state of each phase
tools/release.sh N --go         # everything: tag, build, download, sign, draft, verify, publish, website
```

Phases, recorded in `.release/N/done` (git-ignored, with the downloads, signed files and `blog-post.md`):

| phase | what |
|---|---|
| preflight | gh login, clean master == origin/master, version/changelog, `release/summary.txt` for this build, Developer ID identity, notary credentials, token, website checkout |
| tag | tag `telluride-build-N`, push it (that starts CI). An existing tag is reused while `src/`, `Cargo.*`, `build.rs`, `jni/` are unchanged since it; it is never moved |
| build | waits for the CI run; a failed or cancelled run has its failed jobs re-run |
| download | the unsigned artifacts of that run, and the `release-card` artifact (CI renders `card.png` and `tweet.txt` from `release/summary.txt`) into `.release/N/` |
| sign-macos | `codesign --options runtime --timestamp --entitlements Entitlements.plist` with the Developer ID, then `notarytool` (frostwire-tools `notarytool-auth.sh`, a keychain profile) and a signature check, both architectures |
| sign-windows | frostwire-tools `release.py --sign` (jsign + SafeNet PKCS#11), then `--is-signed` |
| assemble | `tools/assemble_release.py` (refuses unsigned macOS/Windows files) packs each signed program into its download, one archive per platform holding only plain `telluride` (`telluride.exe` on Windows): `telluride_linux.<arch>.tar.gz`, `telluride_macos.<arch>.zip`, `telluride_windows.x86_64.zip` (since build 54; CI artifacts are `telluride_<platform>/telluride`); SHA256SUMS, release notes and a blog post draft from the changelog entry |
| draft | creates or updates the DRAFT GitHub release |
| verify | checksums, codesign + hardened runtime, Authenticode, smoke test |
| checks | waits for `rs-ci.yml` and `rs-fuzz.yml` on the tagged commit (`tools/release_checks.py ci`); a failure stops the release before anything is public |
| publish | publishes the draft as latest |
| website | sets `$TELLURIDE_BUILD` in `frostwire-cloud` `com/frostwire/www/includes/config.php`, commits, pushes, fast-forwards the checkout on virginia1, checks `/downloads` |
| crates | `cargo publish --locked` of `telluride-rs` N.0.0 from the tagged commit, in a clean target dir, then waits until crates.io lists it |
| docs | starts frostwire-cloud's `docs.yml` for `telluride` and waits until docs.frostwire.com serves N.0.0 (`tools/release_checks.py docs`) |
| frostwire | starts FrostWire's `telluride-bump.yml` workflow and waits for it: in CI it moves the `telluride` submodule, sets the fw CLI's `telluride-rs` to N.0.0, writes the Desktop, Android and CLI changelog lines from the summary, runs the CLI gates, pushes to master and runs master's CI. Then `gubatron/master` is fast-forwarded; the local FrostWire checkout is never changed |

Recovering: a failure stops the run with the reason; fix it and run the same command again (done phases are skipped). `--from P` re-does P and everything after; `--only P` runs one phase; `tools/release.sh status N` shows the state. Publish, website, crates, docs and frostwire only run after verify and checks passed.

The one step goes all the way (maintainer's decision, 2026-12-10): after `website`, the `crates` phase publishes `telluride-rs` N.0.0 from the tagged commit (cargo's stored `cargo login`, or `$CARGO_REGISTRY_TOKEN`; it skips when crates.io already lists the version, and a re-publish needs a new version, never reuse N.0.0), the `docs` phase rebuilds docs.frostwire.com, and the `frostwire` phase hands FrostWire's update to its `telluride-bump.yml` workflow (skipped when FrostWire already points at the tag). A Desktop or Android changelog whose top version is already released stops that workflow before it pushes: start the next version, then run `tools/release.sh N --go` again. Still by hand: posting `.release/N/tweet.txt` with `.release/N/card.png` on X as @frostwire (check the signed-in account first), and the blog post on blog.frostwire.com from `.release/N/blog-post.md`. `tools/release.sh bump` and `tools/release.sh crates N --go` stay for doing either step alone.

## Machine setup (once)

`gh` logged in, `~/workspace/frostwire-tools` (override `$FROSTWIRE_TOOLS_DIR`) with `jsign` and the SafeNet Authentication Client, the Developer ID Application certificate in the login keychain, `$NOTARY_KEYCHAIN_PROFILE` stored (see notarytool-auth.sh), `~/workspace/frostwire-cloud` checkout (`$FROSTWIRE_CLOUD_DIR`) and ssh access to `ubuntu@virginia1`. `tools/release.sh preflight` reports what is missing.

## Verification detail

- macOS: `codesign -dvv` shows `Authority=Developer ID Application: FrostWire, LLC`, the `runtime` flag and a timestamp; notarytool status `Accepted` (`.release/N/notary-*.json`). A bare Mach-O cannot be stapled and `spctl` calls it "not an app": the notarytool log is the authority.
- Windows: `release.py --is-signed` (and `osslsigncode verify` where installed).
- Smoke test: `--help` prints `usage: telluride`, no arguments prints `Build N`, `-m <direct media url>` returns JSON.

## Rollback

A published release can go back to draft (`gh release edit telluride-build-N --draft=true`); the website falls back by setting `$TELLURIDE_BUILD` to the previous build in frostwire-cloud. Never move or delete a pushed tag without the maintainer's OK.

## House rules

- Release-note and commit lines never name adult sites; describe by kind.
- Changelog line for every fix; commit trailers per the session; push everything committed, but tags, publishes and force-pushes only on the maintainer's explicit go (`--go` is that go, crates.io and FrostWire included).
