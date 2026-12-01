#!/usr/bin/env bash
# One entry point for a Telluride release. Nothing here runs without the maintainer's explicit
# --go: every command that changes something outside this checkout is a dry run until then.
#
#   tools/release.sh preflight
#   tools/release.sh start N [--go]        check build N is ready, then tag telluride-build-N and push
#                                          the tag (the push is what starts CI: all binaries, macOS
#                                          signing when its secrets exist, one DRAFT release)
#   tools/release.sh watch N               follow the CI run of the tag
#   tools/release.sh sign-windows N [--go] download telluride.exe from the draft, sign it with the
#                                          DigiCert token (plug it in), upload it back (--clobber)
#   tools/release.sh verify N              check every asset of the draft; exit 1 on any failure
#   tools/release.sh publish N [--go]      publish the draft (refuses unless verify passes)
#   tools/release.sh bump                  FrostWire submodule bump (tools/bump_frostwire.sh)
#   tools/release.sh crates N [--go]       cargo publish telluride-rs (needs CARGO_REGISTRY_TOKEN)
#
# Windows signing reuses frostwire-tools (jsign + the SafeNet PKCS#11 library through
# windows/clean-installer-jdk/release.py --sign). $FROSTWIRE_TOOLS_DIR, default
# ~/workspace/frostwire-tools. The token password never goes through this script: release.py
# reads it from its own place ($FW_TOKEN_PASSWORD or its password file).
set -euo pipefail

cd "$(dirname "$0")/.."
REPO="${TELLURIDE_REPO:-frostwire/telluride}"
TOOLS_DIR="${FROSTWIRE_TOOLS_DIR:-$HOME/workspace/frostwire-tools}"
SIGNER="$TOOLS_DIR/installer_builders/windows/clean-installer-jdk/release.py"
ASSETS=(telluride_linux.x86_64 telluride_linux.arm64 telluride_macos.arm64 telluride_macos.x86_64 telluride.exe libtelluride-android.zip SHA256SUMS.txt)

die() { echo "release: $*" >&2; exit 1; }
say() { echo "release: $*"; }

usage() { sed -n '2,20p' "$0"; }

parse() { # sets BUILD and GO from "N [--go]"
  BUILD=""; GO=0
  for a in "$@"; do
    case "$a" in
      --go) GO=1 ;;
      [0-9]*) BUILD="$a" ;;
      *) die "unknown argument $a" ;;
    esac
  done
}
need_build() { [[ "$BUILD" =~ ^[0-9]+$ ]] || die "pass the build number, e.g. $1 49"; TAG="telluride-build-$BUILD"; }
need() { command -v "$1" >/dev/null 2>&1 || die "$1 is not installed"; }

cargo_major() { sed -n 's/^version = "\([0-9]*\)\..*/\1/p' Cargo.toml | head -1; }

cmd_preflight() {
  need gh; need git; need python3
  gh auth status >/dev/null 2>&1 || die "gh is not logged in (gh auth login)"
  say "gh ok; crate major version is $(cargo_major)"
  [ -f "$SIGNER" ] && say "Windows signer found ($SIGNER)" || say "WARNING: $SIGNER missing: Windows signing impossible from this machine"
  if [ -f "$SIGNER" ] && command -v python3 >/dev/null; then
    python3 "$SIGNER" --check-token >/dev/null 2>&1 && say "DigiCert token reachable" || say "WARNING: token not reachable (plug it in, or no jsign/SafeNet client)"
  fi
  if [ "$(uname)" = Darwin ]; then
    security find-identity -v -p codesigning 2>/dev/null | grep -q KET68JTS3L \
      && say "Developer ID identity present locally (fallback macOS signing with ./sign.sh)" \
      || say "no local Developer ID identity: macOS signing must happen in CI (secrets)"
  fi
  say "repo secrets set: $(gh secret list --repo "$REPO" 2>/dev/null | awk '{print $1}' | tr '\n' ' ')"
  say "repo variables set: $(gh variable list --repo "$REPO" 2>/dev/null | awk '{print $1}' | tr '\n' ' ')"
}

cmd_start() {
  parse "$@"; need_build "start"
  [ "$(git rev-parse --abbrev-ref HEAD)" = master ] || die "not on master"
  [ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files have uncommitted changes"
  [ "$(cargo_major)" = "$BUILD" ] || die "Cargo.toml major version $(cargo_major) != build $BUILD"
  grep -q "^build $BUILD " changelog.txt || die "changelog.txt has no 'build $BUILD' entry"
  git fetch -q origin master
  [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/master)" ] || die "HEAD is not origin/master: push (or pull) first"
  git rev-parse -q --verify "refs/tags/$TAG" >/dev/null && die "tag $TAG already exists locally"
  git ls-remote --exit-code --tags origin "$TAG" >/dev/null 2>&1 && die "tag $TAG already exists on origin"
  say "ready: tag $TAG at $(git rev-parse --short HEAD); pushing it starts the CI build + draft release"
  [ "$GO" = 1 ] || { say "dry run (add --go with the maintainer's OK)"; return 0; }
  git tag -a "$TAG" -m "Telluride build $BUILD"
  git push origin "$TAG"
  say "tag pushed. Next: tools/release.sh watch $BUILD"
}

cmd_watch() {
  parse "$@"; need_build "watch"
  local id
  id="$(gh run list --repo "$REPO" --workflow rs-release.yml --branch "$TAG" --limit 1 --json databaseId --jq '.[0].databaseId')"
  [ -n "$id" ] || die "no run for $TAG yet"
  gh run watch "$id" --repo "$REPO" --exit-status
  say "CI finished. Draft: gh release view $TAG --repo $REPO"
}

draft_exists() { gh release view "$TAG" --repo "$REPO" --json isDraft --jq .isDraft 2>/dev/null; }

cmd_sign_windows() {
  parse "$@"; need_build "sign-windows"
  [ "$(draft_exists)" = true ] || die "no DRAFT release $TAG on $REPO"
  [ -f "$SIGNER" ] || die "$SIGNER not found (set FROSTWIRE_TOOLS_DIR)"
  local work; work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  gh release download "$TAG" --repo "$REPO" --pattern telluride.exe --dir "$work"
  if python3 "$SIGNER" --is-signed "$work/telluride.exe"; then say "telluride.exe is already signed"; return 0; fi
  say "HUMAN STEP: plug in the DigiCert token now (its PIN is read by frostwire-tools, not by this script)"
  [ "$GO" = 1 ] || { say "dry run (add --go once the token is plugged in)"; return 0; }
  python3 "$SIGNER" --sign "$work/telluride.exe"
  python3 "$SIGNER" --is-signed "$work/telluride.exe" || die "signature missing after signing"
  gh release upload "$TAG" "$work/telluride.exe" --repo "$REPO" --clobber
  # SHA256SUMS.txt must describe the signed file.
  gh release download "$TAG" --repo "$REPO" --pattern SHA256SUMS.txt --dir "$work"
  local sum; sum="$(shasum -a 256 "$work/telluride.exe" | awk '{print $1}')"
  grep -v ' telluride.exe$' "$work/SHA256SUMS.txt" > "$work/SUMS.new" || true
  echo "$sum  telluride.exe" >> "$work/SUMS.new"
  sort -k2 "$work/SUMS.new" > "$work/SHA256SUMS.txt"
  gh release upload "$TAG" "$work/SHA256SUMS.txt" --repo "$REPO" --clobber
  say "telluride.exe signed and uploaded; run: tools/release.sh verify $BUILD"
}

cmd_verify() {
  parse "$@"; need_build "verify"
  local work fail=0; work="$(mktemp -d)"
  trap 'rm -rf "$work"' RETURN
  gh release download "$TAG" --repo "$REPO" --dir "$work"
  for a in "${ASSETS[@]}"; do [ -s "$work/$a" ] || { say "FAIL missing $a"; fail=1; }; done
  (cd "$work" && grep -v 'SHA256SUMS' SHA256SUMS.txt | shasum -a 256 -c --quiet) || { say "FAIL checksums"; fail=1; }
  for arch in arm64 x86_64; do
    f="$work/telluride_macos.$arch"
    [ -f "$f" ] || continue
    if [ "$(uname)" = Darwin ]; then
      codesign --verify --strict --verbose=2 "$f" 2>&1 || { say "FAIL codesign $arch"; fail=1; }
      codesign -dvv "$f" 2>&1 | grep -q 'Authority=Developer ID Application: FrostWire, LLC' || { say "FAIL $arch not signed by the Developer ID"; fail=1; }
      codesign -dvv "$f" 2>&1 | grep -q 'flags=.*runtime' || { say "FAIL $arch lacks hardened runtime"; fail=1; }
      # A bare Mach-O cannot be stapled; notarization is checked from the CI log (notarytool status Accepted).
      spctl -a -vv -t exec "$f" 2>&1 | sed 's/^/spctl (informational for a bare binary): /' || true
    else
      say "skip codesign checks for $arch (not on macOS)"
    fi
  done
  if python3 "$SIGNER" --is-signed "$work/telluride.exe" 2>/dev/null; then
    say "telluride.exe has an Authenticode signature"
    command -v osslsigncode >/dev/null && { osslsigncode verify "$work/telluride.exe" >/dev/null 2>&1 && say "osslsigncode verify ok" || { say "FAIL osslsigncode verify"; fail=1; }; }
  else
    say "FAIL telluride.exe is not signed (or the signer tool is missing)"; fail=1
  fi
  if [ "$(uname)" = Darwin ] && [ "$(uname -m)" = arm64 ]; then
    chmod +x "$work/telluride_macos.arm64"
    "$work/telluride_macos.arm64" --help 2>&1 | grep -q 'usage: telluride' || { say "FAIL arm64 smoke test"; fail=1; }
  fi
  [ "$fail" = 0 ] && say "verify: all good" || die "verify: FAILED"
}

cmd_publish() {
  parse "$@"; need_build "publish"
  [ "$(draft_exists)" = true ] || die "no DRAFT release $TAG"
  cmd_verify "$BUILD"
  [ "$GO" = 1 ] || { say "dry run: verify passed; add --go with the maintainer's OK to publish"; return 0; }
  gh release edit "$TAG" --repo "$REPO" --draft=false --latest
  say "published. Next: tools/release.sh bump, then crates $BUILD"
}

cmd_bump() { exec tools/bump_frostwire.sh "$@"; }

cmd_crates() {
  parse "$@"; need_build "crates"
  [ "$(cargo_major)" = "$BUILD" ] || die "Cargo.toml major version != $BUILD"
  [ "$(draft_exists)" = false ] || die "release $TAG is not published yet"
  [ -n "${CARGO_REGISTRY_TOKEN:-}" ] || die "CARGO_REGISTRY_TOKEN is not set (the maintainer provides it)"
  [ "$GO" = 1 ] || { cargo publish --dry-run --locked; say "dry run (add --go with the maintainer's OK)"; return 0; }
  cargo publish --locked
}

sub="${1:-}"; shift || true
case "$sub" in
  preflight) cmd_preflight "$@" ;;
  start) cmd_start "$@" ;;
  watch) cmd_watch "$@" ;;
  sign-windows) cmd_sign_windows "$@" ;;
  verify) cmd_verify "$@" ;;
  publish) cmd_publish "$@" ;;
  bump) cmd_bump "$@" ;;
  crates) cmd_crates "$@" ;;
  -h|--help|help|"") usage ;;
  *) die "unknown command $sub (see --help)" ;;
esac
