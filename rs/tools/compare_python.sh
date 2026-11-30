#!/usr/bin/env bash
# Compare the Rust build with the Python Telluride on the same URLs:
# wall time, peak RSS, and whether the JSON keys FrostWire reads agree.
# Usage: compare_python.sh URL [URL...]   (needs hyperfine-free: uses /usr/bin/time)
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
rust="${RUST_BIN:-$here/target/release/telluride}"
if [ -z "${PY_TELLURIDE:-}" ]; then
  # the Python implementation lives only in the telluride-build-48 tag now
  git -C "$here" show telluride-build-48:telluride.py > /tmp/telluride_py48.py
  PY_TELLURIDE="python3 /tmp/telluride_py48.py"
fi
py="$PY_TELLURIDE"
for url in "$@"; do
  echo "== $url"
  for impl in "rust:$rust" "python:$py"; do
    name="${impl%%:*}"; cmd="${impl#*:}"
    /usr/bin/time -l $cmd -m "$url" >"/tmp/cmp_$name.out" 2>"/tmp/cmp_$name.time" || true
    secs=$(awk '/ real /{print $1}' "/tmp/cmp_$name.time" | head -1)
    rss=$(awk '/maximum resident/{printf "%.1f MB", $1/1048576}' "/tmp/cmp_$name.time")
    echo "  $name: ${secs:-?}s  $rss"
  done
  python3 - "$url" <<'PY'
import json, sys
def load(p):
    t = open(p, errors="replace").read()
    i = t.find("{")
    return json.loads(t[i:]) if i >= 0 else {}
a, b = load("/tmp/cmp_rust.out"), load("/tmp/cmp_python.out")
keys = ["id", "title", "ext", "extractor", "webpage_url", "upload_date", "thumbnail"]
for k in keys:
    ra, pb = a.get(k), b.get(k)
    print(f"  {'OK ' if ra == pb else 'DIFF'} {k}: rust={str(ra)[:50]!r} python={str(pb)[:50]!r}")
fa = {f.get("format_id") for f in a.get("formats", [])}
fb = {f.get("format_id") for f in b.get("formats", [])}
print(f"  formats: rust={len(fa)} python={len(fb)} only-rust={sorted(fa - fb)[:6]} only-python={sorted(fb - fa)[:6]}")
PY
done
