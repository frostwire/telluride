#!/usr/bin/env bash
# Lands a finished branch on master: fetch, rebase onto master, check the ledger, gates, fast-forward.
#
#   rs/tools/land.sh BRANCH [--union] [--push]
#
# BRANCH may be checked out in a worktree (the usual case for a worker's trs-* branch): the rebase
# and the gates then run there. Nothing is merged unless the gates pass on the rebased code, and
# nothing is pushed without --push.
#
#   --union  resolve rebase conflicts in the files whose changes are additive by nature (the
#            ledger, SITES.md, the sample URL lists) by keeping both sides; lockfiles take master's;
#            any other conflicting file stops the run with the rebase aborted
#   --push   push master after the fast-forward
#
# Environment: LAND_GATES overrides the gates command (default tools/gates.sh, run in rs/).
set -euo pipefail

die() {
  echo "land: $*" >&2
  exit 1
}

branch=""
union=0
push=0
for arg in "$@"; do
  case "$arg" in
    --union) union=1 ;;
    --push) push=1 ;;
    -h | --help)
      sed -n '2,16p' "$0"
      exit 0
      ;;
    -*) die "unknown option $arg" ;;
    *) [ -z "$branch" ] || die "one branch at a time"; branch="$arg" ;;
  esac
done
[ -n "$branch" ] || die "usage: land.sh BRANCH [--union] [--push]"

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked changes in $root: commit or stash them"
git rev-parse --verify --quiet "refs/heads/$branch" >/dev/null || die "no local branch $branch"
[ "$branch" != master ] || die "master is where branches land"

git fetch -q origin
git checkout -q master
git pull -q --ff-only

# where the branch is checked out: its worktree, or here
work="$(git worktree list --porcelain | awk -v b="refs/heads/$branch" '/^worktree /{p=$2} $1=="branch" && $2==b {print p}')"
if [ -z "$work" ]; then
  git checkout -q "$branch"
  work="$root"
fi

additive='^rs/(PORTED\.tsv|SITES\.md|src/scrape\.rs|tests/test_site_registry\.rs)$'
union_file() {
  python3 - "$1" <<'PY'
import re, sys
path = sys.argv[1]
keep = [l for l in open(path).read().split("\n") if not re.match(r"^(<<<<<<<|=======|>>>>>>>)( |$)", l)]
open(path, "w").write("\n".join(keep))
PY
}

echo "land: rebasing $branch onto master in $work"
if ! git -C "$work" rebase master >/dev/null 2>&1; then
  [ "$union" = 1 ] || { git -C "$work" rebase --abort || true; die "rebase conflicts (rerun with --union for additive files)"; }
  for _ in $(seq 1 30); do
    conflicted="$(git -C "$work" diff --name-only --diff-filter=U)"
    [ -n "$conflicted" ] || break
    for f in $conflicted; do
      if [[ "$f" =~ $additive ]]; then
        union_file "$work/$f"
      elif [[ "$f" == */Cargo.lock ]]; then
        git -C "$work" checkout --ours -- "$f"
      else
        git -C "$work" rebase --abort || true
        die "conflict in $f is not additive: resolve it by hand (rebase aborted)"
      fi
      git -C "$work" add "$f"
    done
    GIT_EDITOR=true git -C "$work" rebase --continue >/dev/null 2>&1 || true
  done
  [ -z "$(git -C "$work" diff --name-only --diff-filter=U)" ] || die "conflicts left after resolving"
  git -C "$work" rebase --show-current-patch >/dev/null 2>&1 && die "rebase did not finish in $work"
fi

if [ -f "$work/rs/PORTED.tsv" ]; then
  dup="$(cut -f1 "$work/rs/PORTED.tsv" | sort | uniq -d)"
  [ -z "$dup" ] || die "duplicate ledger rows after the rebase: $(echo $dup): fix rs/PORTED.tsv in $work"
fi

if [ -f "$work/rs/tools/fix_fuzz_manifest.py" ]; then
  python3 "$work/rs/tools/fix_fuzz_manifest.py" >/dev/null 2>&1 || true
  if [ -n "$(git -C "$work" status --porcelain --untracked-files=no)" ]; then
    git -C "$work" add rs/fuzz/Cargo.toml rs/fuzz/Cargo.lock 2>/dev/null || true
    git -C "$work" commit -q -m "[telluride-rs] fuzz: normalize the manifest after the rebase" || true
  fi
fi

echo "land: gates on $branch"
( cd "$work/rs" && ${LAND_GATES:-tools/gates.sh} ) || die "gates failed on the rebased $branch: not merged (fix in $work)"

cd "$root"
git checkout -q master
git merge --ff-only "$branch" >/dev/null
head="$(git rev-parse --short HEAD)"
if [ "$push" = 1 ]; then
  git push -q origin master
  echo "land: $branch is on master at $head and pushed"
else
  echo "land: $branch is on master at $head (not pushed: add --push)"
fi
echo "land: next: rs/tools/bump_frostwire.sh --commit --build"
