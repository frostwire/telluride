#!/usr/bin/env bash
# One-step release of Telluride, run on the maintainer's Mac (the same model as FrostWire's ./release):
# CI builds, this machine signs, one GitHub release is published, frostwire.com points to it.
#
#   tools/release.sh N                 show the plan and the state of every phase (changes nothing)
#   tools/release.sh N --go            run every phase that is not done yet, in order: everything, through crates.io and FrostWire
#   tools/release.sh N --go --from P   run again from phase P (its state and the later ones are forgotten)
#   tools/release.sh N --go --only P   run just phase P
#   tools/release.sh status N          the state of every phase
#   tools/release.sh preflight         check this machine (gh, signing identity, token, notary profile, website checkout)
#   tools/release.sh bump [...]        move FrostWire's telluride submodule (tools/bump_frostwire.sh)
#   tools/release.sh crates N [--go]   only the crates.io publish, by hand (the crates phase of --go does the same)
#
# Phases, in order (each one is idempotent and recorded in .release/N/done, so a failure or Ctrl-C
# is recovered by running the same command again; --from re-does a phase):
#   preflight     the machine and the repository are ready
#   tag           tag telluride-build-N at HEAD and push it (pushing the tag starts the CI build)
#   build         wait for the CI run (a failed or cancelled run is re-run with `gh run rerun --failed`)
#   download      download the unsigned binaries of that run into .release/N/artifacts
#   sign-macos    codesign (Developer ID, hardened runtime, timestamp) + notarize both macOS binaries
#   sign-windows  sign telluride.exe with the DigiCert token through frostwire-tools (plug the token in)
#   assemble      checksums, release notes and a blog post draft (.release/N/blog-post.md)
#   draft         create (or update) the DRAFT GitHub release with the signed files
#   verify        checksums, codesign, Authenticode, smoke test of the draft's files
#   checks        CI (rs-ci.yml) and fuzzing (rs-fuzz.yml) passed on the tagged commit (waits while they run):
#                 nothing is published before the tests of that exact commit are green
#   publish       publish the draft as the latest release
#   website       point frostwire.com at the build ($TELLURIDE_BUILD in frostwire-cloud), push, deploy to virginia1
#   crates        publish telluride-rs N.0.0 to crates.io from the tagged commit (cargo's stored login, or
#                 $CARGO_REGISTRY_TOKEN), then wait until crates.io lists it
#   docs          rebuild docs.frostwire.com/telluride (frostwire-cloud's docs.yml) and wait until it serves N.0.0
#   frostwire     run FrostWire's Telluride bump workflow (frostwire/frostwire .github/workflows/telluride-bump.yml):
#                 in CI it moves the telluride submodule (Desktop, Android), sets the fw CLI's telluride-rs to
#                 N.0.0, writes the Desktop, Android and CLI changelog lines from release/summary.txt, runs the
#                 CLI gates, pushes to master and runs master's CI; then gubatron/master is fast-forwarded.
#                 $FROSTWIRE_DIR (default ~/workspace/frostwire) is only read and used for that push.
#
# release/summary.txt holds the one sentence for users (`build N: what changes`, no site names), written
# before tagging: the tweet, the announcement card (built by CI next to the binaries), the release notes'
# first line and FrostWire's changelog lines are all made from it (tools/release_summary.py).
#
# Nothing outside this checkout changes without --go. The signing secrets never touch this repository or GitHub:
# macOS uses the Developer ID in the login keychain and the notarytool credentials of frostwire-tools
# (notarytool-auth.sh); Windows uses frostwire-tools' release.py (jsign + the SafeNet token, whose
# password it reads itself). $FROSTWIRE_TOOLS_DIR, default ~/workspace/frostwire-tools.
# $FROSTWIRE_CLOUD_DIR (default ~/workspace/frostwire-cloud) is the website checkout, $WEBSITE_HOST
# (default ubuntu@virginia1) the server.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"
REPO="${TELLURIDE_REPO:-frostwire/telluride}"
TOOLS_DIR="${FROSTWIRE_TOOLS_DIR:-$HOME/workspace/frostwire-tools}"
SIGNER="$TOOLS_DIR/installer_builders/windows/clean-installer-jdk/release.py"
NOTARY_AUTH="$TOOLS_DIR/installer_builders/macosx/frostwire-dmg-jre/notarytool-auth.sh"
CLOUD_DIR="${FROSTWIRE_CLOUD_DIR:-$HOME/workspace/frostwire-cloud}"
WEBSITE_HOST="${WEBSITE_HOST:-ubuntu@virginia1}"
WEBSITE_CHECKOUT="${WEBSITE_CHECKOUT:-/mnt/ebs/frostwire-files/frostwire-cloud}"
IDENTITY="${APP_SIGN_IDENTITY:-Developer ID Application: FrostWire, LLC (KET68JTS3L)}"
# The executable is plain `telluride` (`telluride.exe` on Windows) everywhere; the platform is only in
# the CI artifact name (telluride_<platform>) and in the release archive that holds it.
PLATFORMS=(linux.x86_64 linux.arm64 macos.arm64 macos.x86_64 windows.x86_64)
ASSETS=(telluride_linux.x86_64.tar.gz telluride_linux.arm64.tar.gz telluride_macos.arm64.zip telluride_macos.x86_64.zip telluride_windows.x86_64.zip libtelluride-android.zip SHA256SUMS.txt)
PHASES=(preflight tag build download sign-macos sign-windows assemble draft verify checks publish website crates docs frostwire)
CRATE=telluride-rs
FW_DIR="${FROSTWIRE_DIR:-$HOME/workspace/frostwire}"
FW_REPO="${FROSTWIRE_REPO:-frostwire/frostwire}"
DOCS_REPO="${FROSTWIRE_DOCS_REPO:-frostwire/frostwire-cloud}"

die() { echo "release: $*" >&2; exit 1; }
say() { echo "release: $*"; }
usage() { sed -n '2,/^set -euo pipefail$/p' "$0" | sed '$d'; }
need() { command -v "$1" >/dev/null 2>&1 || die "$1 is not installed"; }
cargo_major() { sed -n 's/^version = "\([0-9]*\)\..*/\1/p' Cargo.toml | head -1; }

parse() { # sets BUILD GO FROM ONLY from "N [--go] [--from P] [--only P]"
  BUILD=""; GO=0; FROM=""; ONLY=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --go) GO=1 ;;
      --from) FROM="${2:-}"; shift ;;
      --only) ONLY="${2:-}"; shift ;;
      [0-9]*) BUILD="$1" ;;
      *) die "unknown argument $1" ;;
    esac
    shift
  done
}
need_build() { [[ "$BUILD" =~ ^[0-9]+$ ]] || die "pass the build number, e.g. $1 49"; TAG="telluride-build-$BUILD"; W="$ROOT/.release/$BUILD"; mkdir -p "$W"; touch "$W/done"; }
valid_phase() { local p; for p in "${PHASES[@]}"; do [ "$p" = "$1" ] && return 0; done; return 1; }

is_done() { grep -qx "$1" "$W/done"; }
mark_done() { is_done "$1" || echo "$1" >> "$W/done"; }
forget_from() { # forget phase $1 and everything after it
  local p seen=0 keep=()
  for p in "${PHASES[@]}"; do [ "$p" = "$1" ] && seen=1; [ "$seen" = 0 ] && keep+=("$p"); done
  : > "$W/done.new"
  for p in ${keep[@]+"${keep[@]}"}; do is_done "$p" && echo "$p" >> "$W/done.new"; done
  mv "$W/done.new" "$W/done"
}

# ---------------------------------------------------------------- helpers

run_id() { gh run list --repo "$REPO" --workflow rs-release.yml --branch "$TAG" --limit 1 --json databaseId --jq '.[0].databaseId'; }
release_state() { gh release view "$TAG" --repo "$REPO" --json isDraft --jq 'if .isDraft then "draft" else "published" end' 2>/dev/null || echo none; }
signer_ok() { [ -f "$SIGNER" ] || die "$SIGNER not found (set FROSTWIRE_TOOLS_DIR)"; }

# The changelog entry of build N: its bullets without the "update:/fix:" prefixes.
changelog_bullets() {
  python3 - "$BUILD" <<'PY'
import re, sys
build = sys.argv[1]
out, on = [], False
for line in open("changelog.txt", encoding="utf-8"):
    if re.match(rf"^build {build} - ", line):
        on = True
        continue
    if on and (not line.strip() or line.startswith("build ")):
        break
    if on:
        text = re.sub(r"^\s*-\s*", "", line.rstrip())
        text = re.sub(r"^(update|fix|new)\s*:\s*", "", text)
        out.append("- " + text[:1].upper() + text[1:])
print("\n".join(out))
PY
}

# ---------------------------------------------------------------- phases

phase_preflight() {
  need gh; need git; need python3; need curl; need ssh
  gh auth status >/dev/null 2>&1 || die "gh is not logged in (gh auth login)"
  [ "$(git rev-parse --abbrev-ref HEAD)" = master ] || die "not on master"
  [ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files have uncommitted changes"
  [ "$(cargo_major)" = "$BUILD" ] || die "Cargo.toml major version $(cargo_major) != build $BUILD"
  grep -q "^build $BUILD - [a-z]*/[0-9]*/[0-9]*" changelog.txt || die "changelog.txt has no dated 'build $BUILD - mon/dd/yyyy' entry"
  python3 tools/release_summary.py check "$BUILD" >/dev/null || die "release/summary.txt is not ready for build $BUILD (see above)"
  git fetch -q origin master
  [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/master)" ] || die "HEAD is not origin/master: push (or pull) first"
  [ "$(uname)" = Darwin ] || die "signing needs a Mac"
  grep -q "$IDENTITY" <<<"$(security find-identity -v -p codesigning 2>/dev/null)" || die "Developer ID identity not in the keychain: $IDENTITY"
  [ -f "$NOTARY_AUTH" ] || die "$NOTARY_AUTH not found (frostwire-tools): macOS notarization has no credentials"
  signer_ok
  if python3 "$SIGNER" --check-token >/dev/null 2>&1; then say "DigiCert token reachable"; else say "WARNING: the DigiCert token is not reachable: plug it in before the sign-windows phase"; fi
  [ -d "$CLOUD_DIR/.git" ] || die "website checkout $CLOUD_DIR missing (FROSTWIRE_CLOUD_DIR)"
  [ -z "$(git -C "$CLOUD_DIR" status --porcelain --untracked-files=no)" ] || die "tracked files in $CLOUD_DIR have uncommitted changes"
  crates_credentials_ok || die "no crates.io credentials: run \`cargo login\` once (or set CARGO_REGISTRY_TOKEN)"
  [ -d "$FW_DIR/.git" ] || die "FrostWire checkout $FW_DIR missing (FROSTWIRE_DIR)"
  [ "$(git -C "$FW_DIR" rev-parse --abbrev-ref HEAD)" = master ] || die "$FW_DIR is not on master"
  say "preflight ok: build $BUILD at $(git rev-parse --short HEAD)"
}

phase_tag() {
  if git ls-remote --exit-code --tags origin "$TAG" >/dev/null 2>&1; then
    git fetch -q origin "refs/tags/$TAG:refs/tags/$TAG" 2>/dev/null || true
    # A tag from an earlier attempt is fine while nothing the binaries are built from has changed since.
    git diff --quiet "$TAG" HEAD -- src Cargo.toml Cargo.lock build.rs jni/src jni/Cargo.toml jni/Cargo.lock \
      || die "tag $TAG exists and the sources changed since it: it must not be moved (new build number, or ask the maintainer)"
    say "tag $TAG already on origin, sources unchanged since it: reusing it"
    return 0
  fi
  git rev-parse -q --verify "refs/tags/$TAG" >/dev/null && git tag -d "$TAG" >/dev/null
  git tag -a "$TAG" -m "Telluride build $BUILD"
  git push origin "$TAG"
  say "tag $TAG pushed: CI is building"
  sleep 15
}

# Jobs that build the binaries. A run of an older tag may still carry jobs this script replaced (CI used to
# sign and draft the release): their result is irrelevant, only a failed build job counts.
failed_build_jobs() {
  gh run view "$1" --repo "$REPO" --json jobs --jq '.jobs[] | select(.conclusion != null and .conclusion != "success" and .conclusion != "skipped") | .name' \
    | grep -v -i -E 'draft release|sign ' || true
}

phase_build() {
  local id="" status failed
  for _ in 1 2 3 4 5 6; do id="$(run_id)"; [ -n "$id" ] && break; sleep 10; done
  [ -n "$id" ] || die "no CI run for $TAG (gh workflow run rs-release.yml --ref $TAG)"
  gh run watch "$id" --repo "$REPO" --interval 20 >/dev/null 2>&1 || true
  failed="$(failed_build_jobs "$id")"
  if [ -n "$failed" ]; then
    say "build jobs failed: $(echo "$failed" | tr '\n' ';') re-running them"
    gh run rerun "$id" --repo "$REPO" --failed
    sleep 10
    gh run watch "$id" --repo "$REPO" --interval 20 >/dev/null 2>&1 || true
    failed="$(failed_build_jobs "$id")"
    [ -z "$failed" ] || die "build jobs failed again ($failed): gh run view $id --repo $REPO --log-failed ; fix, then run this command again"
  fi
  status="$(gh run view "$id" --repo "$REPO" --json status --jq .status)"
  [ "$status" = completed ] || die "CI run $id is $status"
  say "CI run $id: every build job succeeded"
}

phase_download() {
  rm -rf "$W/artifacts"
  gh run download "$(run_id)" --repo "$REPO" --dir "$W/artifacts"
  local p exe
  for p in "${PLATFORMS[@]}"; do
    exe=telluride; [ "$p" = windows.x86_64 ] && exe=telluride.exe
    [ -s "$W/artifacts/telluride_$p/$exe" ] || die "artifact telluride_$p ($exe) is missing from the CI run"
  done
  # the Android artifact is named libtelluride-android and holds the zip
  mkdir -p "$W/artifacts/libtelluride-android.zip"
  cp "$W/artifacts/libtelluride-android/libtelluride-android.zip" "$W/artifacts/libtelluride-android.zip/libtelluride-android.zip"
  # the announcement, made by CI from release/summary.txt; not a release asset
  [ -s "$W/artifacts/release-card/card.png" ] || die "the release-card artifact (card.png) is missing from the CI run"
  cp "$W/artifacts/release-card/card.png" "$W/card.png"
  cp "$W/artifacts/release-card/tweet.txt" "$W/tweet.txt"
  rm -rf "$W/artifacts/release-card"
  say "downloaded the artifacts of run $(run_id)"
}

mac_signed() { # output captured first: grep -q closing the pipe early would SIGPIPE codesign under pipefail
  local info; info="$(codesign -dvv "$1" 2>&1)" || return 1
  grep -q "Authority=Developer ID Application: FrostWire, LLC" <<<"$info" && codesign --verify --strict "$1" 2>/dev/null
}

phase_sign_macos() {
  # shellcheck disable=SC1090
  source "$NOTARY_AUTH"   # defines NOTARY_AUTH_ARGS (a keychain profile); prints nothing
  local arch f out name
  for arch in arm64 x86_64; do
    name="telluride_macos.$arch"
    out="$W/artifacts/signed-$name"
    f="$out/telluride"
    if [ -f "$f" ] && mac_signed "$f"; then say "$name already signed"; continue; fi
    mkdir -p "$out"; cp "$W/artifacts/$name/telluride" "$f"; chmod +x "$f"
    codesign --force --timestamp --options runtime --entitlements Entitlements.plist -s "$IDENTITY" "$f"
    ditto -c -k --keepParent "$f" "$W/notarize-$arch.zip"
    say "notarizing the $arch telluride (a few minutes)"
    xcrun notarytool submit "$W/notarize-$arch.zip" "${NOTARY_AUTH_ARGS[@]}" --wait --output-format json > "$W/notary-$arch.json"
    python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["status"]=="Accepted", d' "$W/notary-$arch.json" \
      || die "notarization of the $arch telluride was not accepted (see $W/notary-$arch.json; xcrun notarytool log <id>)"
    mac_signed "$f" || die "$f: signature check failed after signing"
    say "the $arch telluride is signed and notarized"
  done
}

phase_sign_windows() {
  signer_ok
  local f="$W/artifacts/signed-telluride_windows.x86_64/telluride.exe"
  if [ -f "$f" ] && python3 "$SIGNER" --is-signed "$f" >/dev/null 2>&1; then say "telluride.exe already signed"; return 0; fi
  mkdir -p "$(dirname "$f")"; cp "$W/artifacts/telluride_windows.x86_64/telluride.exe" "$f"
  say "HUMAN STEP: the DigiCert token must be plugged in; frostwire-tools asks for or reads its password"
  python3 "$SIGNER" --sign "$f"
  python3 "$SIGNER" --is-signed "$f" || die "telluride.exe has no signature after signing"
  say "telluride.exe signed"
}

phase_assemble() {
  rm -rf "$W/dist"
  python3 tools/assemble_release.py "$W/artifacts" "$W/dist" --require-signed telluride_macos.arm64.zip --require-signed telluride_macos.x86_64.zip --require-signed telluride_windows.x86_64.zip
  {
    echo "Telluride build $BUILD is out: $(python3 tools/release_summary.py sentence "$BUILD")."
    echo
    echo "Telluride is FrostWire's media extractor and downloader, as one small native program."
    echo
    changelog_bullets
    echo
    echo "### Downloads"
    echo
    echo "Each download holds one file, the \`telluride\` program (\`telluride.exe\` on Windows):"
    echo
    echo "- macOS: telluride_macos.arm64.zip (Apple Silicon) and telluride_macos.x86_64.zip (Intel), signed and notarized"
    echo "- Windows: telluride_windows.x86_64.zip, signed"
    echo "- Linux: telluride_linux.x86_64.tar.gz and telluride_linux.arm64.tar.gz"
    echo "- Android: libtelluride-android.zip (libtelluride_jni.so for arm64-v8a and x86_64)"
    echo "- SHA256SUMS.txt lists the checksum of every file"
    echo
    echo "As a Rust library: \`cargo add telluride-rs\` (https://crates.io/crates/telluride-rs). Source: https://github.com/$REPO"
  } > "$W/blog-post.md"
  say "assembled $W/dist; blog post draft: $W/blog-post.md"
}

phase_draft() {
  local state f files=(); state="$(release_state)"
  [ "$state" != published ] || die "release $TAG is already published"
  for f in "${ASSETS[@]}"; do files+=("$W/dist/$f"); done
  if [ "$state" = none ]; then
    gh release create "$TAG" "${files[@]}" --repo "$REPO" --draft --title "Telluride (Rust) build $BUILD" --notes-file "$W/blog-post.md"
  else
    gh release upload "$TAG" "${files[@]}" --repo "$REPO" --clobber
    gh release edit "$TAG" --repo "$REPO" --title "Telluride (Rust) build $BUILD" --notes-file "$W/blog-post.md"
  fi
  say "draft release ready: $(gh release view "$TAG" --repo "$REPO" --json url --jq .url)"
}

phase_verify() {
  local work fail=0 a f arch info; work="$(mktemp -d)"
  gh release download "$TAG" --repo "$REPO" --dir "$work"
  for a in "${ASSETS[@]}"; do [ -s "$work/$a" ] || { say "FAIL missing $a"; fail=1; }; done
  (cd "$work" && grep -v 'SHA256SUMS' SHA256SUMS.txt | shasum -a 256 -c --quiet) || { say "FAIL checksums"; fail=1; }
  for arch in arm64 x86_64; do
    [ -f "$work/telluride_macos.$arch.zip" ] || continue
    mkdir -p "$work/macos.$arch"; ditto -x -k "$work/telluride_macos.$arch.zip" "$work/macos.$arch"
    f="$work/macos.$arch/telluride"
    [ "$(zipinfo -1 "$work/telluride_macos.$arch.zip")" = telluride ] || { say "FAIL telluride_macos.$arch.zip must hold only telluride"; fail=1; }
    mac_signed "$f" || { say "FAIL $arch is not signed by the Developer ID"; fail=1; }
    info="$(codesign -dvv "$f" 2>&1)"
    grep -q 'flags=.*runtime' <<<"$info" || { say "FAIL $arch lacks hardened runtime"; fail=1; }
  done
  mkdir -p "$work/windows"; unzip -q "$work/telluride_windows.x86_64.zip" -d "$work/windows" 2>/dev/null || true
  python3 "$SIGNER" --is-signed "$work/windows/telluride.exe" >/dev/null 2>&1 || { say "FAIL telluride.exe in telluride_windows.x86_64.zip is not signed"; fail=1; }
  for a in linux.x86_64 linux.arm64; do
    [ "$(tar -tzf "$work/telluride_$a.tar.gz" 2>/dev/null)" = telluride ] || { say "FAIL telluride_$a.tar.gz must hold only telluride"; fail=1; }
  done
  if [ "$(uname -m)" = arm64 ] && [ -x "$work/macos.arm64/telluride" ]; then
    grep -q 'usage: telluride' <<<"$("$work/macos.arm64/telluride" --help 2>&1)" || { say "FAIL arm64 smoke test"; fail=1; }
  fi
  rm -rf "$work"
  [ "$fail" = 0 ] || die "verify FAILED: nothing was published"
  say "verify: all good"
}

phase_checks() {
  local tagged; tagged="$(git rev-parse "$TAG^{commit}")"
  python3 tools/release_checks.py ci "$tagged" --repo "$REPO" --workflow rs-ci.yml --workflow rs-fuzz.yml \
    || die "CI or fuzzing is not green on $TAG ($tagged): nothing was published; fix, then run this command again"
}

phase_publish() {
  case "$(release_state)" in
    published) say "already published"; return 0 ;;
    draft) ;;
    *) die "no draft release $TAG" ;;
  esac
  gh release edit "$TAG" --repo "$REPO" --draft=false --latest
  say "published: https://github.com/$REPO/releases/tag/$TAG"
}

phase_website() {
  local cfg="com/frostwire/www/includes/config.php" cur ok=0
  git -C "$CLOUD_DIR" fetch -q origin
  git -C "$CLOUD_DIR" merge --ff-only -q origin/master
  cur="$(sed -n "s/^\$TELLURIDE_BUILD = '\([0-9]*\)';.*/\1/p" "$CLOUD_DIR/$cfg")"
  [ -n "$cur" ] || die "could not find \$TELLURIDE_BUILD in $cfg"
  if [ "$cur" != "$BUILD" ]; then
    sed -i.bak "s/^\\\$TELLURIDE_BUILD = '[0-9]*';/\$TELLURIDE_BUILD = '$BUILD';/" "$CLOUD_DIR/$cfg" && rm -f "$CLOUD_DIR/$cfg.bak"
    git -C "$CLOUD_DIR" add "$cfg"
    git -C "$CLOUD_DIR" commit -q -m "[www] Serve Telluride build $BUILD downloads

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
    git -C "$CLOUD_DIR" push -q origin HEAD
    say "frostwire-cloud: \$TELLURIDE_BUILD $cur -> $BUILD pushed"
  else
    say "frostwire-cloud already serves build $BUILD"
  fi
  ssh "$WEBSITE_HOST" "cd $WEBSITE_CHECKOUT && git fetch -q origin && git merge --ff-only origin/master | tail -1"
  for _ in 1 2 3; do
    # to a file first: grep -q closing the pipe early makes curl fail under pipefail
    curl -fsS https://www.frostwire.com/downloads -o "$W/downloads.html" \
      && python3 tools/release_checks.py website "$BUILD" "$W/downloads.html" && { ok=1; break; }
    sleep 3
  done
  [ "$ok" = 1 ] || die "frostwire.com/downloads does not show build $BUILD yet: check the server checkout"
  say "frostwire.com/downloads serves Telluride build $BUILD"
}

# ---------------------------------------------------------------- driver

crates_credentials_ok() {
  local home="${CARGO_HOME:-$HOME/.cargo}"
  [ -n "${CARGO_REGISTRY_TOKEN:-}" ] || [ -s "$home/credentials.toml" ] || [ -s "$home/credentials" ]
}

crate_listed() { # crates.io has $CRATE $BUILD.0.0
  curl -fsS -A "telluride-release (https://github.com/$REPO)" \
    "https://crates.io/api/v1/crates/$CRATE/$BUILD.0.0" -o /dev/null 2>/dev/null
}

phase_crates() {
  if crate_listed; then say "crates.io already has $CRATE $BUILD.0.0"; return 0; fi
  [ "$(release_state)" = published ] || die "release $TAG is not published: the crate follows the release"
  local tagged t
  tagged="$(git rev-parse "$TAG^{commit}")"
  [ "$(git rev-parse HEAD)" = "$tagged" ] \
    || die "HEAD is not $TAG: the crate is published from the tagged commit (git checkout $TAG, then run again)"
  [ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files have uncommitted changes"
  crates_credentials_ok || die "no crates.io credentials: run \`cargo login\` once (or set CARGO_REGISTRY_TOKEN)"
  # a clean target dir: stale build caches can break the verification build of the package
  t="$(mktemp -d)"
  CARGO_TARGET_DIR="$t" cargo publish --locked || { rm -rf "$t"; die "cargo publish failed"; }
  rm -rf "$t"
  for _ in 1 2 3 4 5 6 7 8 9 10; do crate_listed && break; sleep 6; done
  crate_listed || die "crates.io does not list $CRATE $BUILD.0.0 yet: check https://crates.io/crates/$CRATE"
  say "crates.io: $CRATE $BUILD.0.0 published"
}

phase_docs() {
  gh workflow run docs.yml --repo "$DOCS_REPO" --ref master -f project=telluride
  python3 tools/release_checks.py docs "$BUILD.0.0" --project telluride \
    || die "docs.frostwire.com does not serve telluride $BUILD.0.0: gh run list --repo $DOCS_REPO --workflow docs.yml"
}

fw_pointer() { git -C "$FW_DIR" fetch -q origin && git -C "$FW_DIR" ls-tree origin/master telluride | awk '{print $3}'; }

phase_frostwire() {
  local tagged sentence start id=""
  tagged="$(git rev-parse "$TAG^{commit}")"
  if [ "$(fw_pointer)" = "$tagged" ]; then
    say "FrostWire already points at $TAG"
  else
    sentence="$(python3 tools/release_summary.py sentence "$BUILD")" || die "release/summary.txt is not ready for build $BUILD"
    start="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    gh workflow run telluride-bump.yml --repo "$FW_REPO" --ref master -f build="$BUILD" -f summary="$sentence"
    for _ in $(seq 1 30); do
      id="$(gh run list --repo "$FW_REPO" --workflow telluride-bump.yml --event workflow_dispatch --limit 5 \
        --json databaseId,createdAt --jq "[.[] | select(.createdAt >= \"$start\")] | last | .databaseId // empty")"
      [ -n "$id" ] && break
      sleep 10
    done
    [ -n "$id" ] || die "FrostWire's Telluride bump workflow did not start: gh run list --repo $FW_REPO --workflow telluride-bump.yml"
    say "FrostWire's Telluride bump is running: https://github.com/$FW_REPO/actions/runs/$id"
    gh run watch "$id" --repo "$FW_REPO" --interval 30 --exit-status >/dev/null \
      || die "FrostWire's Telluride bump failed: gh run view $id --repo $FW_REPO --log-failed"
    [ "$(fw_pointer)" = "$tagged" ] || die "FrostWire's master does not point at $TAG after the bump workflow"
  fi
  # the maintainer's mirror follows origin; the local checkout is not touched (other sessions work in it)
  if grep -qx gubatron <<<"$(git -C "$FW_DIR" remote)"; then
    git -C "$FW_DIR" push -q gubatron refs/remotes/origin/master:refs/heads/master \
      || say "WARNING: gubatron/master did not fast-forward to origin/master: push it by hand"
  fi
  say "FrostWire uses $TAG: submodule, fw CLI and changelogs, with master's CI green"
}

show_state() {
  local p mark
  say "build $BUILD ($TAG), state in $W/done"
  for p in "${PHASES[@]}"; do if is_done "$p"; then mark="done"; else mark="todo"; fi; printf '  %-13s %s\n' "$p" "$mark"; done
}

cmd_run() {
  parse "$@"; need_build "<build>"
  [ -z "$FROM" ] || valid_phase "$FROM" || die "unknown phase $FROM"
  [ -z "$ONLY" ] || valid_phase "$ONLY" || die "unknown phase $ONLY"
  if [ "$GO" = 0 ]; then
    show_state
    say "dry run: add --go to run the todo phases (it publishes the release once CI is green, updates frostwire.com, publishes the crate, rebuilds the docs and moves FrostWire)"
    return 0
  fi
  [ -z "$FROM" ] || forget_from "$FROM"
  [ -z "$ONLY" ] || forget_from "$ONLY"
  local p fn
  for p in "${PHASES[@]}"; do
    [ -z "$ONLY" ] || [ "$p" = "$ONLY" ] || continue
    # preflight is cheap: it is re-checked on every full run (not recorded as done)
    if [ "$p" != preflight ] && is_done "$p"; then say "skip $p (done)"; continue; fi
    say "=== $p"
    fn="phase_${p//-/_}"
    "$fn"
    [ "$p" = preflight ] || mark_done "$p"
  done
  say "all requested phases done for build $BUILD"
  say "left by hand: post .release/$BUILD/tweet.txt with .release/$BUILD/card.png on X as @frostwire, and the blog post from .release/$BUILD/blog-post.md"
}

cmd_status() { parse "$@"; need_build status; show_state; }

cmd_preflight() { BUILD="$(cargo_major)"; TAG="telluride-build-$BUILD"; W="$ROOT/.release/$BUILD"; mkdir -p "$W"; phase_preflight; }

cmd_crates() {
  parse "$@"; need_build crates
  [ "$(cargo_major)" = "$BUILD" ] || die "Cargo.toml major version != $BUILD"
  [ "$(release_state)" = published ] || die "release $TAG is not published yet"
  crates_credentials_ok || die "no crates.io credentials: run \`cargo login\` once (or set CARGO_REGISTRY_TOKEN)"
  [ "$GO" = 1 ] || { cargo publish --dry-run --locked; say "dry run (add --go with the maintainer's OK)"; return 0; }
  cargo publish --locked
}

sub="${1:-}"
case "$sub" in
  preflight) shift; cmd_preflight ;;
  status) shift; cmd_status "$@" ;;
  bump) shift; exec tools/bump_frostwire.sh "$@" ;;
  crates) shift; cmd_crates "$@" ;;
  -h|--help|help|"") usage ;;
  [0-9]*) cmd_run "$@" ;;
  *) die "unknown command $sub (see --help)" ;;
esac
