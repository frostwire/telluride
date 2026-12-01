---
schema_version: 2
name: telluride-release-pipeline
description: Release a new Telluride build (FrostWire's media extractor, Rust crate telluride-rs at the repo root) in one step - CI builds all binaries (linux x86_64/arm64, macOS arm64/x86_64, windows x86_64, Android JNI zip), signs and notarizes the macOS ones, the Windows one is signed with the DigiCert USB token, everything lands in ONE draft GitHub release, signatures are verified, and only on the maintainer's go the release is published, FrostWire's submodule is bumped and the crate goes to crates.io. Use when asked to "release telluride build N", "one step release", "sign telluride", or to sync FrostWire's telluride submodule.
tags: [frostwire, telluride, rust, release, codesign, notarization, signtool, jsign, github-releases, crates-io]
triggers: [telluride release, release telluride, telluride build, one step release, sign telluride, sync telluride submodule, publish telluride-rs]
---

# telluride-release-pipeline

Entry points: `.github/workflows/rs-release.yml` (remote CI) and `tools/release.sh` (the thin local driver). The workflow never publishes; everything that touches the outside world needs the maintainer's explicit go (`--go`).

## How FrostWire does it today (the model this copies)

Researched read-only in frostwire-tools (`installer_builders/CI.md`, `macosx/frostwire-dmg-jre/*`, `windows/clean-installer-jdk/{release.py,TOKEN_README.md}`) and the FrostWire workflows:

- GitHub-hosted runners build UNSIGNED installers. There is no self-hosted runner and no signing in CI for the desktop installers.
- macOS signing + notarization run on the maintainer's Mac: Developer ID certificates (team KET68JTS3L) in the login keychain, `notarytool` credentials through `notarytool-auth.sh` in frostwire-tools (keychain profile).
- Windows signing also runs on the Mac: `release.py --sign` drives **jsign** through the **SafeNet Authentication Client for macOS** PKCS#11 library against the DigiCert USB token (a SafeNet eToken); it waits until the token is plugged in; the token password comes from `$FW_TOKEN_PASSWORD` or frostwire-tools' password file. On a Windows PC the same token signs with `signtool sign /sm /s MY /n "FrostWire LLC" ... /tr http://timestamp.digicert.com` (see `sign.bat`), after the certificate is exported into the Local Computer "Personal" store (TOKEN_README.md).
- Only Android's keystore is signed in CI, from repository secrets of frostwire-tools.

A USB token cannot be reached from a GitHub-hosted runner. So the realistic design is hybrid:

## Design

```
tools/release.sh start N --go ──push tag telluride-build-N──▶ rs-release.yml (CI, remote)
   check-build-number   tag N == Cargo.toml major N
   build x5 + android   unsigned/ad-hoc binaries, each smoke-tested
   sign-macos (x2)      hosted macos-15: Developer ID codesign + notarytool, verify, smoke   [secrets-gated]
   sign-windows         SELF-HOSTED Windows runner + token, environment approval            [optional]
   draft-release        tools/assemble_release.py: signed copies win, SHA256SUMS.txt, ONE DRAFT release
tools/release.sh sign-windows N --go   DEFAULT Windows path: the Mac with the token signs telluride.exe, re-uploads
tools/release.sh verify N              checksums, codesign, Authenticode, smoke test
tools/release.sh publish N --go        publish the draft (verify must pass)
tools/release.sh bump                  FrostWire submodule (tools/bump_frostwire.sh)
tools/release.sh crates N --go         cargo publish telluride-rs
```

macOS signing happens in CI when `vars.TELLURIDE_MACOS_SIGNING == 'true'` (secrets below), otherwise locally with `./sign.sh`-style `codesign` on the Mac that holds the identity. Windows signing happens on the token machine either by the optional self-hosted job (`vars.TELLURIDE_WINDOWS_SIGNER == 'true'`) or, by default, by `tools/release.sh sign-windows` run on the maintainer's Mac exactly like FrostWire's `./release`. With neither configured the workflow still runs and the draft's notes say which assets are UNSIGNED; `publish` refuses an unsigned Windows binary.

## What needs the human

1. The go for the tag (`start N --go`), the go for publish, the go for `bump --push`, the go for `cargo publish`.
2. **Plug in the DigiCert USB token** and type/provide its PIN: `sign-windows` (jsign path) or the approval of the `telluride-windows-signing` environment plus the SafeNet PIN prompt (self-hosted path). The token password is never stored in this repo or in GitHub.
3. A crates.io API token (`CARGO_REGISTRY_TOKEN`, exported by the maintainer for the one command).
4. Changelog line for the build and the real-site smoke checks (below).

## Prerequisites checklist

Repository (frostwire/telluride) secrets, names only, values are the maintainer's:
- `MACOS_CERT_P12_BASE64`, `MACOS_CERT_PASSWORD`: the Developer ID Application certificate and key, exported from the Mac's keychain (from the private frostwire-tools certs).
- `APPLE_NOTARY_KEY_P8_BASE64`, `APPLE_NOTARY_KEY_ID`, `APPLE_NOTARY_ISSUER_ID`: an App Store Connect API key for notarytool (the keychain profile and app-specific password of frostwire-tools cannot be used headless on a runner).
- Variables: `TELLURIDE_MACOS_SIGNING=true` once the secrets exist; `TELLURIDE_WINDOWS_SIGNER=true` only when the self-hosted runner exists.

Optional self-hosted Windows signer: a Windows PC with the token and SafeNet client, the certificate installed in "Local Computer / Personal", the Windows SDK `signtool.exe` (path as in `sign.bat`), the GitHub Actions runner registered with labels `self-hosted, windows, telluride-signer`, and the environment `telluride-windows-signing` created with the maintainer as required reviewer.

Maintainer's Mac (default Windows path and fallback macOS path): `gh` logged in, `jsign` (`brew install jsign`), SafeNet Authentication Client for macOS, `~/workspace/frostwire-tools` (override `$FROSTWIRE_TOOLS_DIR`), optionally `osslsigncode`; `tools/release.sh preflight` reports every item and never signs.

## Run it

1. Land the work, run `telluride-extractor-sync`, `tools/gates.sh`, `cargo test -- --ignored` (live smoke) and `tools/compare_python.sh` on a few URLs. Never build Rust on a machine another agent is using.
2. `Cargo.toml` major version == build number N (pinned by a test); add `build N - mon/dd/yyyy` to `changelog.txt`; push master.
3. `tools/release.sh preflight`; `tools/release.sh start N` (dry run), then with the maintainer's go `start N --go`.
4. `tools/release.sh watch N` until CI is green; the draft `telluride-build-N` has every asset.
5. If Windows was not signed in CI: plug in the token, `tools/release.sh sign-windows N --go`. Same for macOS if CI signing is off (sign locally, `gh release upload telluride-build-N <file> --clobber`, refresh SHA256SUMS.txt).
6. `tools/release.sh verify N`, then with the go `publish N --go`.
7. `tools/release.sh bump` (see `tools/bump_frostwire.sh --help`: `--commit`, `--build`, `--check`, `--push`) and FrostWire's desktop changelog line `update:Telluride build N ...`; run FrostWire's Telluride tests.
8. crates.io, only after an explicit go: `export CARGO_REGISTRY_TOKEN=...; tools/release.sh crates N` (dry run) then `crates N --go`. Crate `telluride-rs`; its major version equals the build number, so a re-publish needs a new version, never reuse N.0.0.

Assets FrostWire expects: `telluride_macos.<arm64|x86_64>`, `telluride_linux.<arm64|x86_64>`, `telluride.exe`, plus `libtelluride-android.zip` and `SHA256SUMS.txt`.

## Verification

- macOS (CI does it, `verify` repeats it): `codesign --verify --strict`, `codesign -dvv` shows `Authority=Developer ID Application: FrostWire, LLC`, hardened runtime flag and a timestamp; notarytool status `Accepted`. A bare Mach-O cannot be stapled and `spctl` calls it "not an app": use the notarytool log (`notarizationLog.sh <id>`) as the authority.
- Windows: `signtool verify /pa /v telluride.exe` on Windows, `release.py --is-signed` (+ `osslsigncode verify` when installed) on the Mac; signed for FrostWire LLC with a DigiCert timestamp.
- Smoke test every binary: `--help` prints `usage: telluride`, no arguments prints `Build N`, `-m <direct media url>` returns JSON. CI does this per binary (also after signing); the Android zip holds `arm64-v8a` and `x86_64` `.so` files.
- SHA256SUMS.txt describes the final (signed) files; `sign-windows` refreshes it.

## Rollback

Before publish: delete the draft (`gh release delete telluride-build-N --yes`) and, only with the maintainer's OK, the tag; re-run. After publish: do not move the tag; ship build N+1 and point FrostWire's submodule back with `tools/bump_frostwire.sh --ref <previous>`. A published crate version cannot be deleted, only `cargo yank`ed (maintainer's go).

## Secrets hygiene

Never copy certificates, `.p12`/`.p8` files, token passwords, the notarytool profile or the crates.io token into this repo, logs or release notes. Reference them by the names above. The workflow decodes keys into `$RUNNER_TEMP`, deletes them after use and uses a throwaway keychain.

## Legacy build 48 (Python/PyInstaller)

Builds up to 48 came from `telluride.py` with PyInstaller on physical machines (`build.sh`, `docker_build_binaries.sh`, `sign.sh <arch>` with the `--onedir` bundle embedded in `macos_launcher.sh`'s launcher). That flow is retired from build 49; see git history of this file before the Rust migration if a Python build is ever needed. The macOS Rust binary is a single Mach-O: no bundle, no launcher.
