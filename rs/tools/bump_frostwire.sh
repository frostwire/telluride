#!/usr/bin/env bash
# Moves FrostWire's telluride submodule to a Telluride commit, rebuilds the desktop's binary and
# checks sample URLs with it, so a fix reaches `./gradlew run` the same minute.
#
#   rs/tools/bump_frostwire.sh [--ref REF] [--commit] [--trailer LINE]... [--build]
#                              [--check URL]... [--push]
#
#   --ref REF      Telluride commit to point at (default origin/master); it must already be on
#                  origin/master, so FrostWire never points at a commit nobody else has
#   --commit       commit the pointer; refuses unless the pointer is the only staged change
#   --trailer L    a line to end the commit message with (repeatable)
#   --build        ./gradlew buildTelluride in FrostWire's desktop/, then print the binary's build
#   --check URL    run the built binary's -m on URL and print the extractor and the formats
#   --push         push FrostWire's master (only after --commit, only from master)
#
# FrostWire's checkout: $FROSTWIRE_DIR, default ~/workspace/frostwire. Only `git add telluride` is
# ever run there: the user's untracked files are never staged.
set -euo pipefail

die() {
  echo "bump: $*" >&2
  exit 1
}

ref="origin/master"
commit=0
build=0
push=0
trailers=()
checks=()
while [ $# -gt 0 ]; do
  case "$1" in
    --ref) ref="${2:?--ref needs a value}"; shift ;;
    --commit) commit=1 ;;
    --trailer) trailers+=("${2:?--trailer needs a value}"); shift ;;
    --build) build=1 ;;
    --check) checks+=("${2:?--check needs a URL}"); shift ;;
    --push) push=1 ;;
    -h | --help) sed -n '2,19p' "$0"; exit 0 ;;
    *) die "unknown option $1" ;;
  esac
  shift
done

tl="$(cd "$(dirname "$0")/../.." && pwd)"
fw="${FROSTWIRE_DIR:-$HOME/workspace/frostwire}"
[ -d "$fw/.git" ] || [ -f "$fw/.git" ] || die "no FrostWire checkout at $fw (set FROSTWIRE_DIR)"

git -C "$tl" fetch -q origin
sha="$(git -C "$tl" rev-parse --verify "$ref^{commit}")" || die "no such Telluride ref: $ref"
git -C "$tl" merge-base --is-ancestor "$sha" origin/master || die "$ref ($sha) is not on origin/master: push Telluride first"

cd "$fw"
if [ "$commit" = 1 ] || [ "$push" = 1 ]; then
  [ "$(git rev-parse --abbrev-ref HEAD)" = master ] || die "FrostWire is not on master"
fi
git diff --cached --quiet || die "FrostWire already has staged changes: commit or unstage them first"

git submodule update --init -q telluride
git -C telluride fetch -q origin
git -C telluride checkout -q "$sha"
git add telluride
staged="$(git diff --cached --name-only)"
if [ -n "$staged" ] && [ "$staged" != "telluride" ]; then
  git reset -q
  die "more than the pointer is staged ($staged): nothing committed"
fi

if [ -z "$staged" ]; then
  echo "bump: FrostWire's telluride already points at ${sha:0:9}"
elif [ "$commit" = 1 ]; then
  subject="$(git -C telluride log -1 --format=%s "$sha")"
  message="[telluride] Bump the submodule: ${subject}"
  if [ ${#trailers[@]} -gt 0 ]; then
    message="$message"$'\n'
    for t in "${trailers[@]}"; do message="$message"$'\n'"$t"; done
  fi
  git commit -q -m "$message"
  echo "bump: committed $(git rev-parse --short HEAD) -> telluride ${sha:0:9}"
else
  echo "bump: staged telluride -> ${sha:0:9} (add --commit to commit it)"
fi

bin=""
if [ "$build" = 1 ] || [ ${#checks[@]} -gt 0 ]; then
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) bin="telluride/telluride_macos.arm64" ;;
    Darwin-x86_64) bin="telluride/telluride_macos.x86_64" ;;
    Linux-aarch64) bin="telluride/telluride_linux.arm64" ;;
    Linux-x86_64) bin="telluride/telluride_linux.x86_64" ;;
    *) bin="telluride/telluride.exe" ;;
  esac
fi
if [ "$build" = 1 ]; then
  (cd desktop && ./gradlew buildTelluride -q) || die "buildTelluride failed"
  banner="$("$bin" 2>&1 | grep -m1 'Build [0-9]*' || true)"
  [ -n "$banner" ] || die "$bin does not print a build banner"
  echo "bump: built $bin: $banner"
fi
for url in "${checks[@]+"${checks[@]}"}"; do
  "$bin" -m "$url" 2>&1 | python3 -c '
import json, sys
url = sys.argv[1]
text = sys.stdin.read()
at = text.find("{")
if at < 0:
    err = [l for l in text.splitlines() if l.startswith("ERROR")]
    print("  FAIL  %s: %s" % (url, err[-1] if err else "no JSON"))
else:
    d = json.loads(text[at:])
    protocols = sorted({f.get("protocol") or "?" for f in d.get("formats", [])})
    print("  ok    %s: %s, %d formats (%s)" % (url, d.get("extractor"), len(d.get("formats", [])), ", ".join(protocols)))
' "$url"
done

if [ "$push" = 1 ]; then
  [ "$commit" = 1 ] || [ -z "$staged" ] || die "--push needs --commit"
  git fetch -q origin
  behind="$(git rev-list --count HEAD..origin/master)"
  [ "$behind" = 0 ] || die "FrostWire's master is $behind commits behind origin: pull first"
  git push -q origin master
  echo "bump: pushed FrostWire master at $(git rev-parse --short HEAD)"
fi
