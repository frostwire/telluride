#!/usr/bin/env bash
# Refresh the embedded YouTube challenge solver (yt-dlp-ejs) in src/js/.
# Run when yt-dlp bumps its yt-dlp-ejs requirement (see yt-dlp's pyproject.toml).
# Usage: update_ejs.sh [VERSION]    (default: the latest on PyPI)
set -euo pipefail
cd "$(dirname "$0")/.."
version="${1:-}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
python3 -m pip download "yt-dlp-ejs${version:+==$version}" --no-deps -d "$work" >/dev/null
unzip -q -o "$work"/yt_dlp_ejs-*.whl -d "$work/whl"
mkdir -p src/js
cp "$work/whl/yt_dlp_ejs/yt/solver/lib.min.js"  src/js/lib.min.js
cp "$work/whl/yt_dlp_ejs/yt/solver/core.min.js" src/js/core.min.js
ver="$(sed -n 's/.*version *= *"\(.*\)".*/\1/p' "$work/whl/yt_dlp_ejs/_version.py" | head -1)"
echo "$ver" > src/js/EJS_VERSION
sha256sum src/js/*.min.js 2>/dev/null || shasum -a 256 src/js/*.min.js
echo "yt-dlp-ejs ${ver} embedded. Run make gates, then the #[ignore] live YouTube tests (make live)."
