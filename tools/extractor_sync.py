#!/usr/bin/env python3
"""Report which yt-dlp extractor changes telluride-rs has not ported yet.

The ledger `docs/PORTED.tsv` records, per Rust extractor, the yt-dlp file it
mirrors and the yt-dlp commit it was last synced at. This tool compares that
commit with yt-dlp's current master and lists the commits in between, so a
human or an agent can port them (see skills/telluride-extractor-sync).

Standard library only. Needs `git` and a yt-dlp clone (blobless is enough:
`git clone --filter=blob:none https://github.com/yt-dlp/yt-dlp`).

  extractor_sync.py --ytdlp DIR                 # markdown drift report
  extractor_sync.py --ytdlp DIR --format json
  extractor_sync.py --ytdlp DIR --new           # extractors added since docs/YTDLP_BASELINE
  extractor_sync.py --ytdlp DIR --advance MODULE [COMMIT]   # mark MODULE synced (default: master)
  extractor_sync.py --ytdlp DIR --fail-if-drift # exit 1 when anything drifted (CI)
"""
import argparse
import datetime
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
LEDGER = os.environ.get("TELLURIDE_LEDGER", os.path.join(HERE, "..", "docs", "PORTED.tsv"))
BASELINE = os.environ.get("TELLURIDE_BASELINE", os.path.join(HERE, "..", "docs", "YTDLP_BASELINE"))
SHARED = ["yt_dlp/extractor/common.py", "yt_dlp/utils/_utils.py", "yt_dlp/utils/traversal.py"]
# Subjects that usually do not change behaviour: reported, but marked low priority.
LOW_PRIORITY_MARKERS = ("[cleanup]", "[rm]", "[test]", "[ci]", "[docs]", "[build]", "[misc]")


def git(ytdlp, *args):
    out = subprocess.run(["git", "-C", ytdlp, *args], capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit(f"git {' '.join(args)} failed: {out.stderr.strip()}")
    return out.stdout


def read_ledger(path=LEDGER):
    rows = []
    with open(path, encoding="utf-8") as f:
        header = f.readline().rstrip("\n").split("\t")
        for line in f:
            line = line.rstrip("\n")
            if not line.strip() or line.startswith("#"):
                continue
            cells = line.split("\t")
            cells += [""] * (len(header) - len(cells))
            rows.append(dict(zip(header, cells)))
    return header, rows


def write_ledger(header, rows, path=LEDGER):
    with open(path, "w", encoding="utf-8") as f:
        f.write("\t".join(header) + "\n")
        for r in rows:
            f.write("\t".join(r.get(h, "") for h in header) + "\n")


def commits_since(ytdlp, base, paths, head="origin/master"):
    """Commits touching `paths` after `base`, oldest first."""
    fmt = "%H%x09%ad%x09%s"
    out = git(ytdlp, "log", "--reverse", f"--format={fmt}", "--date=short", f"{base}..{head}", "--", *paths)
    result = []
    for line in out.splitlines():
        h, date, subject = line.split("\t", 2)
        low = subject.lower().startswith(LOW_PRIORITY_MARKERS)
        result.append({"commit": h, "date": date, "subject": subject, "low_priority": low})
    return result


YTDLP_FILE_RE = re.compile(r"yt_dlp/[A-Za-z0-9_/]+\.py")


def drift(ytdlp):
    _, rows = read_ledger()
    report = []
    for r in rows:
        base = r.get("yt_dlp_commit", "").strip()
        path = r.get("yt_dlp_file", "").strip()
        if not base or not path:
            continue
        # the column may describe the code ("_utils.py (sanitize_filename) + YoutubeDL.py"): only the
        # file paths matter; a row with none (an extractor yt-dlp does not have) has nothing to compare
        files = YTDLP_FILE_RE.findall(path)
        if not files:
            continue
        try:
            changes = commits_since(ytdlp, base, files)
            missing = False
        except SystemExit as e:
            changes, missing = [], str(e)
        exists = bool(git(ytdlp, "ls-tree", "origin/master", "--name-only", "--", *files).strip())
        report.append({
            "module": r["rust_module"], "files": files, "synced_at": base[:9],
            "changes": changes, "deleted_upstream": not exists, "error": missing,
        })
    shared = {}
    # helpers are reviewed against the baseline (the last commit fully reviewed); without one, the
    # oldest ledger row stands in
    start = open(BASELINE, encoding="utf-8").read().strip() if os.path.exists(BASELINE) else ""
    if not start:
        bases = [r["yt_dlp_commit"] for r in rows if r.get("yt_dlp_commit")]
        start = min(bases, key=lambda c: git(ytdlp, "log", "-1", "--format=%ct", c).strip()) if bases else ""
    if start:
        shared = commits_since(ytdlp, start, SHARED)
    return report, shared


def new_extractors(ytdlp):
    base = open(BASELINE, encoding="utf-8").read().strip() if os.path.exists(BASELINE) else ""
    if not base:
        raise SystemExit("docs/YTDLP_BASELINE is missing or empty (put the yt-dlp commit last fully reviewed in it)")
    out = git(ytdlp, "diff", "--name-status", "--diff-filter=A", f"{base}..origin/master", "--", "yt_dlp/extractor/")
    return [l.split("\t")[1] for l in out.splitlines() if l.endswith(".py") and "__init__" not in l and "/extractor/youtube/" not in l]


def render_markdown(report, shared):
    today = datetime.date.today().isoformat()
    drifted = [r for r in report if r["changes"] or r["deleted_upstream"] or r["error"]]
    lines = [f"# yt-dlp drift report ({today})", "",
             f"{len(drifted)} of {len(report)} ported extractors have upstream changes.", ""]
    for r in drifted:
        lines.append(f"## {r['module']}  (`{', '.join(r['files'])}`, synced at `{r['synced_at']}`)")
        if r["deleted_upstream"]:
            lines.append("- **file no longer exists upstream** (renamed or removed): find it with `git log --follow`")
        if r["error"]:
            lines.append(f"- error: {r['error']}")
        for c in r["changes"]:
            mark = " _(low priority)_" if c["low_priority"] else ""
            lines.append(f"- `{c['commit'][:9]}` {c['date']} {c['subject']}{mark}")
        lines.append("")
    if shared:
        lines += ["## Shared helpers changed upstream (port into src/scrape.rs / util.rs if the change is behavioural)", ""]
        lines += [f"- `{c['commit'][:9]}` {c['date']} {c['subject']}" for c in shared]
    return "\n".join(lines) + "\n"


def advance(ytdlp, module, commit):
    header, rows = read_ledger()
    target = commit or git(ytdlp, "rev-parse", "origin/master").strip()
    target = git(ytdlp, "rev-parse", target).strip()
    hit = False
    for r in rows:
        if r["rust_module"] == module:
            r["yt_dlp_commit"] = target
            r["ported_on"] = datetime.date.today().isoformat()
            hit = True
    if not hit:
        raise SystemExit(f"module {module!r} is not in the ledger")
    write_ledger(header, rows)
    print(f"{module} marked as synced at {target[:9]}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ytdlp", default=os.environ.get("YTDLP_DIR"), help="path to a yt-dlp git clone")
    ap.add_argument("--format", choices=["md", "json"], default="md")
    ap.add_argument("--new", action="store_true", help="list extractors added upstream since docs/YTDLP_BASELINE")
    ap.add_argument("--advance", metavar="MODULE", help="mark MODULE as synced")
    ap.add_argument("commit", nargs="?", help="with --advance: the commit (default origin/master)")
    ap.add_argument("--no-fetch", action="store_true")
    ap.add_argument("--fail-if-drift", action="store_true")
    a = ap.parse_args()
    if not a.ytdlp:
        raise SystemExit("pass --ytdlp DIR or set YTDLP_DIR")
    if not a.no_fetch:
        git(a.ytdlp, "fetch", "--quiet", "origin")
    if a.advance:
        return advance(a.ytdlp, a.advance, a.commit)
    if a.new:
        for p in new_extractors(a.ytdlp):
            print(p)
        return
    report, shared = drift(a.ytdlp)
    if a.format == "json":
        json.dump({"extractors": report, "shared": shared}, sys.stdout, indent=2)
        print()
    else:
        sys.stdout.write(render_markdown(report, shared))
    if a.fail_if_drift and any(r["changes"] or r["deleted_upstream"] for r in report):
        sys.exit(1)


if __name__ == "__main__":
    main()
