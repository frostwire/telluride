# Extractor health check

`tools/health_check.py` answers "does a URL pasted into FrostWire work, today?" for every row of
`health/urls.tsv` (one or more sample URLs per extractor, videos, playlists and audio). For each
row it runs the release binary, applies the **same selection FrostWire applies to the JSON** (a
mirror of `TellurideSearchPerformer.getValidResults`, rules listed in the script header) and
checks that

- FrostWire would show a result of the right kind (a page that falls through to the Generic
  extractor, or whose formats FrostWire drops, fails here);
- every direct file it would save answers 200/206 to a one-byte ranged GET sent with the
  format's own headers (a dead CDN link fails here: the 403/410 users hit at download time);
- a page that only has HLS (downloaded by running telluride) has a master playlist that answers.

```bash
make build
make health                                        # builds, then every row, 6 in parallel
python3 tools/health_check.py                      # the same without building
python3 tools/health_check.py --only Youporn,Eporner --json report.json --md report.md
make tools-test                                    # the script's own tests, no network
```

Verdicts: `PASS`, `FAIL` (exit status 1), `EXPECTED(login|blocked|geo)` for a row whose honest
answer is a failure (Instagram, Threads and Reddit posts today), `UNEXPECTED_PASS` when such a
row starts working (change its `expect` to `ok`). `expect=blocked-ci` marks a row that works from
a home connection but is blocked from CI's datacenter IPs; `ci=skip` keeps a row out of CI.

`.github/workflows/rs-health.yml` runs it daily and opens (or updates) one issue labelled
`extractor-health`, closing it when every row passes. A new extractor is not done until it has a
row; a fixed extractor keeps its row, so a regression comes back as a FAIL.

The mirror is a copy: when FrostWire's selection changes, change `select_results` and its tests.
