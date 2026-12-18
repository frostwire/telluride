#!/usr/bin/env python3
"""Assemble the files of one Telluride release from the CI artifact folders.

Input: a folder with one sub-folder per uploaded artifact (what `actions/download-artifact`
produces without `merge-multiple`). The executable of platform `P` is always named `telluride`
(`telluride.exe` on Windows); it may come as `telluride_P/telluride` (unsigned, from the build
jobs) and as `signed-telluride_P/telluride` (from a signing step); the signed one wins.

Output, in the output folder: one archive per platform holding only that executable
(`telluride_linux.<arch>.tar.gz`, `telluride_macos.<arch>.zip`, `telluride_windows.x86_64.zip`),
`libtelluride-android.zip`, SHA256SUMS.txt, and a `release-notes.md` that says which archives
hold a signed executable. Archives are reproducible: fixed timestamps, mode 0755.

  tools/assemble_release.py <artifacts-dir> <out-dir> [--require-signed ASSET]...

Exit 1 when an expected file is missing, or a --require-signed archive has no signed executable.
"""
import argparse
import gzip
import hashlib
import io
import shutil
import sys
import tarfile
import zipfile
from pathlib import Path

# platform -> executable name inside its archive
PLATFORMS = {
    "linux.x86_64": "telluride",
    "linux.arm64": "telluride",
    "macos.arm64": "telluride",
    "macos.x86_64": "telluride",
    "windows.x86_64": "telluride.exe",
}
ANDROID = "libtelluride-android.zip"
# 1980-01-01, the earliest time a zip entry can carry: archives do not change between runs.
EPOCH = (1980, 1, 1, 0, 0, 0)
EPOCH_SECONDS = 315532800


def archive_name(platform: str) -> str:
    """The release asset of `platform`: a .tar.gz on Linux (keeps the exec bit), a .zip elsewhere."""
    return f"telluride_{platform}.{'tar.gz' if platform.startswith('linux.') else 'zip'}"


EXPECTED = [archive_name(p) for p in PLATFORMS] + [ANDROID]
# Archives whose executable carries a signature when the signing steps ran.
SIGNABLE = [archive_name(p) for p in PLATFORMS if not p.startswith("linux.")]


def pick(artifacts: Path, platform: str):
    """(path, signed) of the best copy of the executable of `platform`, or (None, False)."""
    exe = PLATFORMS[platform]
    signed = artifacts / f"signed-telluride_{platform}" / exe
    if signed.is_file():
        return signed, True
    plain = artifacts / f"telluride_{platform}" / exe
    if plain.is_file():
        return plain, False
    return None, False


def pack(exe: Path, name: str, dest: Path):
    """Write `dest`, an archive holding only `exe` under `name`, executable, with fixed metadata."""
    data = exe.read_bytes()
    if dest.name.endswith(".tar.gz"):
        info = tarfile.TarInfo(name)
        info.size, info.mode, info.mtime = len(data), 0o755, EPOCH_SECONDS
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        with dest.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz:
            with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
                tar.addfile(info, io.BytesIO(data))
    else:
        info = zipfile.ZipInfo(name, date_time=EPOCH)
        info.external_attr = 0o100755 << 16
        info.create_system = 3  # unix, so unzip and Archive Utility restore the exec bit
        info.compress_type = zipfile.ZIP_DEFLATED
        with zipfile.ZipFile(dest, "w") as z:
            z.writestr(info, data)


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def assemble(artifacts: Path, out: Path, require_signed):
    out.mkdir(parents=True, exist_ok=True)
    problems, state = [], {}
    for platform, exe in PLATFORMS.items():
        asset = archive_name(platform)
        src, signed = pick(artifacts, platform)
        if src is None:
            problems.append(f"missing {exe} of {platform} (artifact telluride_{platform})")
            continue
        pack(src, exe, out / asset)
        state[asset] = signed
    android = artifacts / ANDROID / ANDROID
    if android.is_file():
        shutil.copy2(android, out / ANDROID)
        state[ANDROID] = False
    else:
        problems.append(f"missing asset {ANDROID}")
    for name in require_signed:
        if name not in SIGNABLE:
            problems.append(f"{name} is not a signable release asset (one of {', '.join(SIGNABLE)})")
        elif name in state and not state[name]:
            problems.append(f"{name} must be signed but only an unsigned copy exists")
    sums = [f"{sha256(out / n)}  {n}" for n in EXPECTED if n in state]
    (out / "SHA256SUMS.txt").write_text("\n".join(sums) + "\n")
    lines = ["Signing state of this draft:", ""]
    for name in SIGNABLE:
        if name in state:
            lines.append(f"- {name}: {'signed' if state[name] else 'UNSIGNED (sign before publishing)'}")
    (out / "release-notes.md").write_text("\n".join(lines) + "\n")
    return problems


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("artifacts", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--require-signed", action="append", default=[], metavar="ASSET")
    args = p.parse_args(argv)
    problems = assemble(args.artifacts, args.out, args.require_signed)
    for msg in problems:
        print(f"assemble_release: {msg}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
