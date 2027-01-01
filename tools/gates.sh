#!/usr/bin/env bash
# The gates every commit on telluride-rs must pass: `make gates` (fmt, clippy -D warnings, docs,
# tests, coverage floor). Kept so scripts that call tools/gates.sh (land.sh) keep working.
set -euo pipefail
cd "$(dirname "$0")/.."
exec make gates
