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
python3 tools/health_check.py --only Site1,Site2 --json report.json --md report.md
make tools-test                                    # the script's own tests, no network
```

Verdicts: `PASS`, `FAIL` (exit status 1), `EXPECTED(login|blocked|geo)` for a row whose honest
answer is a failure (some social media posts today), `UNEXPECTED_PASS` when such a
row starts working (change its `expect` to `ok`).

Both CI exceptions count as `ok` locally. In CI, `expect=blocked-ci` accepts a failure only when
every problem indicates HTTP 403 or 429, a geographic restriction, a login or bot check, or no
network response. Missing formats still trigger a `FAIL`, even alongside a refusal.
Use `expect=walled-ci` only when CI gets a page that looks like a broken extractor, such as a
page without its player. Any failure then counts as `EXPECTED(blocked)` in CI. Use `ci=skip`
to keep a row out of CI.

For every FAIL row the script also fetches the page once, with the headers telluride sends, and
prints the status, the redirect target, the player markers found and the text of a wall notice to
the log (and the JSON report, never the issue). That is what tells a site change from a wall that
only CI's address gets.

`.github/workflows/rs-health.yml` runs it daily and opens (or updates) one issue labelled
`extractor-health`, closing it when every row passes. A new extractor is not done until it has a
row; a fixed extractor keeps its row, so a regression comes back as a FAIL.

The mirror is a copy: when FrostWire's selection changes, change `select_results` and its tests.
