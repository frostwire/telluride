#!/usr/bin/env python3
"""Waits of tools/release.sh that decide whether a release may go on.

    tools/release_checks.py ci SHA --workflow rs-ci.yml --workflow rs-fuzz.yml [--timeout 5400]
        every workflow listed has a successful run on commit SHA (waits while one is running;
        fails when one failed or never ran)
    tools/release_checks.py docs VERSION [--project telluride] [--timeout 2400]
        docs.frostwire.com serves VERSION of the project (its state.json says so)

The GitHub side goes through `gh` (already logged in on the release machine). The decisions are
plain functions (`ci_verdict`, `docs_version`) so they are tested without the network.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
import urllib.request

DOCS_STATE = "https://docs.frostwire.com/state.json"
USER_AGENT = "telluride-release (https://github.com/frostwire/telluride)"

PASSED, WAIT, FAILED = "passed", "wait", "failed"


def ci_verdict(runs_by_workflow: dict[str, list[dict]]) -> tuple[str, list[str]]:
    """The state of the required workflows from their runs on one commit.

    Each run is a dict with `status` and `conclusion` as `gh run list --json` gives them. A workflow
    passes when any of its runs succeeded (a commit may run once for master and once for the tag);
    otherwise it waits while a run is queued or in progress, and fails when every run ended badly or
    there is no run at all. Returns the overall state and one line per workflow that is not passed.
    """
    waiting, failed = [], []
    for workflow, runs in runs_by_workflow.items():
        if any(r.get("conclusion") == "success" for r in runs):
            continue
        if any(r.get("status") != "completed" for r in runs):
            waiting.append(f"{workflow}: still running")
        elif not runs:
            failed.append(f"{workflow}: no run on this commit")
        else:
            failed.append(f"{workflow}: {', '.join(sorted({r.get('conclusion') or 'unknown' for r in runs}))}")
    if failed:
        return FAILED, failed + waiting
    if waiting:
        return WAIT, waiting
    return PASSED, []


def docs_version(state: dict, project: str) -> str | None:
    """The version docs.frostwire.com serves for PROJECT, from its state.json."""
    projects = state.get("projects", state)
    entry = projects.get(project) if isinstance(projects, dict) else None
    return entry.get("version") if isinstance(entry, dict) else None


def gh_runs(repo: str, workflow: str, sha: str) -> list[dict]:
    out = subprocess.run(
        ["gh", "run", "list", "--repo", repo, "--workflow", workflow, "--commit", sha,
         "--limit", "20", "--json", "status,conclusion,databaseId"],
        check=True, capture_output=True, text=True,
    ).stdout
    return json.loads(out or "[]")


def fetch_docs_state() -> dict:
    request = urllib.request.Request(DOCS_STATE, headers={"User-Agent": USER_AGENT, "Cache-Control": "no-cache"})
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def wait_ci(repo: str, sha: str, workflows: list[str], timeout: int, interval: int = 30) -> int:
    # a run that never started is only a failure after a grace period: the tag push may be recent
    deadline, grace = time.monotonic() + timeout, time.monotonic() + 300
    while True:
        state, lines = ci_verdict({w: gh_runs(repo, w, sha) for w in workflows})
        never_ran = state == FAILED and all(line.endswith("no run on this commit") for line in lines)
        if state == PASSED:
            print(f"release: {', '.join(workflows)} passed on {sha[:9]}")
            return 0
        if state == FAILED and not (never_ran and time.monotonic() < grace):
            print("release: required checks failed on " + sha[:9] + ": " + "; ".join(lines), file=sys.stderr)
            return 1
        if time.monotonic() > deadline:
            print("release: gave up waiting: " + "; ".join(lines), file=sys.stderr)
            return 1
        time.sleep(interval)


def wait_docs(project: str, version: str, timeout: int, interval: int = 30) -> int:
    deadline, seen = time.monotonic() + timeout, None
    while True:
        try:
            seen = docs_version(fetch_docs_state(), project)
        except (OSError, ValueError) as e:  # a network hiccup or a half-written file: try again
            seen = f"unreadable ({e})"
        if seen == version:
            print(f"release: docs.frostwire.com serves {project} {version}")
            return 0
        if time.monotonic() > deadline:
            print(f"release: docs.frostwire.com still serves {project} {seen}, not {version}", file=sys.stderr)
            return 1
        time.sleep(interval)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    ci = sub.add_parser("ci", help="wait for the required workflows on a commit")
    ci.add_argument("sha")
    ci.add_argument("--workflow", action="append", required=True)
    ci.add_argument("--repo", default="frostwire/telluride")
    ci.add_argument("--timeout", type=int, default=5400)
    docs = sub.add_parser("docs", help="wait until docs.frostwire.com serves a version")
    docs.add_argument("version")
    docs.add_argument("--project", default="telluride")
    docs.add_argument("--timeout", type=int, default=2400)
    args = parser.parse_args(argv)
    if args.command == "ci":
        return wait_ci(args.repo, args.sha, args.workflow, args.timeout)
    return wait_docs(args.project, args.version, args.timeout)


if __name__ == "__main__":
    sys.exit(main())
