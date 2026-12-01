#!/usr/bin/env python3
"""Assemble the files of one Telluride release from the CI artifact folders.

Input: a folder with one sub-folder per uploaded artifact (what `actions/download-artifact`
produces without `merge-multiple`). An asset `X` may come as `X/X` (unsigned, from the build jobs)
and as `signed-X/X` (from a signing job); the signed one wins. Output: every expected asset in the
output folder, SHA256SUMS.txt, and a `release-notes.md` that says which assets are signed.

  tools/assemble_release.py <artifacts-dir> <out-dir> [--require-signed NAME]...

Exit 1 when an expected asset is missing, or a --require-signed asset has no signed copy.
"""
import argparse
import hashlib
import shutil
import sys
from pathlib import Path

EXPECTED = [
    "telluride_linux.x86_64",
    "telluride_linux.arm64",
    "telluride_macos.arm64",
    "telluride_macos.x86_64",
    "telluride.exe",
    "libtelluride-android.zip",
]
# Assets that carry a signature when the signing jobs ran.
SIGNABLE = ["telluride_macos.arm64", "telluride_macos.x86_64", "telluride.exe"]


def pick(artifacts: Path, name: str):
    """(path, signed) of the best copy of `name`, or (None, False)."""
    signed = artifacts / f"signed-{name}" / name
    if signed.is_file():
        return signed, True
    plain = artifacts / name / name
    if plain.is_file():
        return plain, False
    return None, False


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def assemble(artifacts: Path, out: Path, require_signed):
    out.mkdir(parents=True, exist_ok=True)
    problems, state = [], {}
    for name in EXPECTED:
        src, signed = pick(artifacts, name)
        if src is None:
            problems.append(f"missing asset {name}")
            continue
        shutil.copy2(src, out / name)
        state[name] = signed
    for name in require_signed:
        if name in EXPECTED and not state.get(name, False):
            problems.append(f"{name} must be signed but only an unsigned copy exists")
    sums = [f"{sha256(out / n)}  {n}" for n in EXPECTED if n in state]
    (out / "SHA256SUMS.txt").write_text("\n".join(sums) + "\n")
    lines = ["Signing state of this draft:", ""]
    for name in SIGNABLE:
        if name in state:
            lines.append(f"- {name}: {'signed in CI' if state[name] else 'UNSIGNED (sign before publishing)'}")
    (out / "release-notes.md").write_text("\n".join(lines) + "\n")
    return problems


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("artifacts", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--require-signed", action="append", default=[], metavar="NAME")
    args = p.parse_args(argv)
    problems = assemble(args.artifacts, args.out, args.require_signed)
    for msg in problems:
        print(f"assemble_release: {msg}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
