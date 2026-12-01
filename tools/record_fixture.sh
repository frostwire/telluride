#!/usr/bin/env bash
# Record a live response as a test fixture: record_fixture.sh URL OUT [extra curl args...]
# Use public content only. Review and trim the file before committing it (no cookies,
# tokens, or personal data), and keep fixtures small.
set -euo pipefail
url="$1"; out="$2"; shift 2
mkdir -p "$(dirname "$out")"
curl -sSL --compressed --max-time 60 \
  -A 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36' \
  "$@" "$url" -o "$out"
wc -c "$out"
