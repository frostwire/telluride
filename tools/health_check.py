#!/usr/bin/env python3
"""Extractor health check: what FrostWire would show for a pasted URL, and whether it downloads.

For every row of health/urls.tsv this runs the built telluride binary (`-m`, or `-p` for
playlists), applies the same selection FrostWire applies to the JSON, and checks that

  (a) FrostWire would show at least one result of the right kind (video, or audio),
  (b) every direct file FrostWire would save answers 200/206 to a one-byte ranged GET sent with
      the format's own http_headers (the allowlisted ones, as FrostWire sends them),
  (c) a page that only has HLS (downloaded by running telluride itself) has a master playlist
      that answers with #EXTM3U,
  (d) the extractor that answered is the one the row names (a page that falls through to
      Generic has no extractor, and Generic's placeholder links are dead).

Selection mirrors FrostWire's TellurideSearchPerformer.getValidResults (common/, desktop path,
tellurideDownloads=true) as of FrostWire d30386143 + the HLS commits:
  * a format without a url is skipped; codecs that are null (unknown, not "none") are
    judged by the container (video container -> muxed video, audio container -> audio);
  * HLS formats (url has .m3u8 or protocol starts with m3u8) never count as direct files; the
    best one with a video stream is kept for pages with no direct video; mhtml is skipped;
  * with more than one format, small landscape (width < 320) and small portrait (height < 480)
    formats are skipped; formats with neither codec are skipped;
  * the best video is the tallest (later wins ties, formats come worst to best); the best audio
    is the largest audio-only format; an mp4/webm video with no audio gets the best m4a/webm
    audio as a hidden mux sibling; a muxed-only page also offers an "(audio)" row, which on
    desktop is downloaded by telluride (-a), so it has no URL to probe;
  * http headers are filtered to FrostWire's allowlist.
The mirror is a copy, not a link: when TellurideSearchPerformer changes, change it here too
(tests/tools/test_health_check.py pins the rules).

Verdicts: PASS, FAIL, EXPECTED(login|blocked|geo) for a row that is known to fail honestly,
UNEXPECTED_PASS for a row marked as failing that works now. Exit status 1 if any row FAILs.

Stdlib only. Usage:
  python3 tools/health_check.py [--binary PATH] [--urls health/urls.tsv] [--json out.json]
                                [--md out.md] [--fail-md issue.md] [--only Key,Key] [--jobs 6]
                                [--timeout 90] [--ci]
"""
import argparse
import concurrent.futures
import json
import os
import re
import ssl
import subprocess
import sys
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
RS = os.path.dirname(HERE)

EXPECTS = ("ok", "login", "blocked", "blocked-ci", "walled-ci", "geo")
ALLOWED_HEADERS = {
    "user-agent",
    "referer",
    "cookie",
    "origin",
    "accept",
    "accept-language",
    "authorization",
    "x-youtube-client-name",
    "x-youtube-client-version",
    "sec-fetch-mode",
}
VIDEO_CONTAINERS = {"mp4", "m4v", "webm", "mkv", "mov", "flv", "3gp", "avi", "ts"}
AUDIO_CONTAINERS = {"mp3", "m4a", "aac", "ogg", "opus", "flac", "wav"}
FALLBACK_UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36"


# ---------------------------------------------------------------------------------------------
# FrostWire's selection (pure functions, no network)
# ---------------------------------------------------------------------------------------------


def _int(value):
    """Gson's view of a number field: missing or null is 0."""
    if isinstance(value, bool) or value is None:
        return 0
    try:
        return int(value)
    except (TypeError, ValueError):
        return 0


def _norm(raw):
    """One format as FrostWire reads it (TellurideJSONMediaFormat), or None."""
    if not isinstance(raw, dict) or not raw.get("url"):
        return None
    headers = raw.get("http_headers")
    return {
        "format_id": raw.get("format_id"),
        "url": raw["url"],
        "ext": raw.get("ext"),
        "protocol": raw.get("protocol"),
        "vcodec": raw.get("vcodec"),
        "acodec": raw.get("acodec"),
        "height": _int(raw.get("height")),
        "width": _int(raw.get("width")),
        "filesize": _int(raw.get("filesize")),
        "headers": headers if isinstance(headers, dict) else {},
    }


def no_codec(codec):
    return codec is None or codec == "none"


def infer_unknown_codecs(f):
    """Unknown codecs are judged by the container (FrostWire d30386143 and e87e29c70): both null,
    or one side "none" and the other null (that side is the stream that is present)."""
    if f["ext"] is None:
        return
    ext = f["ext"].lower()
    if f["vcodec"] is None and f["acodec"] is None:
        if ext in VIDEO_CONTAINERS:
            f["vcodec"] = "unknown"
            f["acodec"] = "unknown"
        elif ext in AUDIO_CONTAINERS:
            f["vcodec"] = "none"
            f["acodec"] = "unknown"
    elif f["vcodec"] == "none" and f["acodec"] is None:
        f["acodec"] = "unknown"
    elif f["acodec"] == "none" and f["vcodec"] is None:
        f["vcodec"] = "unknown"


def is_hls(f):
    return ".m3u8" in f["url"] or (f["protocol"] or "").startswith("m3u8")


def allowlisted(headers):
    return {k: v for k, v in headers.items() if isinstance(v, str) and k.lower() in ALLOWED_HEADERS}


def _mux_pair(video_ext, audio_ext):
    """DashMux.supportsPair, as far as the health check cares: mp4 with m4a/mp4, webm with webm."""
    v, a = (video_ext or "").lower(), (audio_ext or "").lower()
    return (v == "mp4" and a in ("m4a", "mp4")) or (v == "webm" and a == "webm")


def select_results(info, telluride_downloads=True):
    """The rows FrostWire would show for a video page's JSON.

    Each row: {kind: video|audio|telluride-video|telluride-audio, url, headers, height, probes}
    where probes lists what a download needs to answer: ("range", url, headers) for a file,
    ("hls", url, headers) for a playlist. Returns [] when FrostWire would show nothing.
    """
    raw_formats = info.get("formats") or []
    count = len(raw_formats)
    best_video = best_audio = best_m4a = best_webm = best_hls = best_hls_audio = None
    for raw in raw_formats:
        f = _norm(raw)
        if f is None:
            continue
        infer_unknown_codecs(f)
        if is_hls(f):
            if (
                telluride_downloads
                and f["vcodec"] != "none"
                and (best_hls is None or f["height"] >= best_hls["height"])
            ):
                best_hls = f
            elif telluride_downloads and f["vcodec"] == "none" and not no_codec(f["acodec"]):
                best_hls_audio = f  # listed worst to best: the later one wins
            continue
        if f["ext"] == "mhtml":
            continue
        if count > 1 and f["height"] != 0 and f["width"] > f["height"] and f["width"] < 320:
            continue
        if count > 1 and f["height"] > f["width"] and f["height"] < 480:
            continue
        if no_codec(f["vcodec"]) and no_codec(f["acodec"]):
            continue
        audio_only = not no_codec(f["acodec"]) and no_codec(f["vcodec"])
        if audio_only:
            if best_audio is None or f["filesize"] > best_audio["filesize"]:
                best_audio = f
            ext = (f["ext"] or "").lower()
            if ext in ("m4a", "mp4") and (best_m4a is None or f["filesize"] > best_m4a["filesize"]):
                best_m4a = f
            if ext == "webm" and (best_webm is None or f["filesize"] > best_webm["filesize"]):
                best_webm = f
        elif not no_codec(f["vcodec"]):
            if (
                best_video is None
                or f["height"] > best_video["height"]
                or (f["height"] == best_video["height"] and f["filesize"] >= best_video["filesize"])
            ):
                best_video = f

    def direct(kind, f, extra=()):
        headers = allowlisted(f["headers"])
        return {
            "kind": kind,
            "url": f["url"],
            "height": f["height"],
            "format_id": f["format_id"],
            "probes": [("range", f["url"], headers)] + list(extra),
        }

    if best_video is None and best_hls is not None:
        return [
            {
                "kind": "telluride-video",
                "url": None,
                "height": best_hls["height"],
                "format_id": best_hls["format_id"],
                "probes": [("hls", best_hls["url"], best_hls["headers"])],
            }
        ]
    # SoundCloud and the like: audio that only exists as HLS segments; Telluride downloads the page
    if best_video is None and best_audio is None and best_hls_audio is not None:
        return [
            {
                "kind": "telluride-audio",
                "url": None,
                "height": 0,
                "format_id": best_hls_audio["format_id"],
                "probes": [("hls", best_hls_audio["url"], best_hls_audio["headers"])],
            }
        ]
    results = []
    if best_video is not None:
        extra = []
        if no_codec(best_video["acodec"]):
            sibling = None
            if (best_video["ext"] or "").lower() == "mp4":
                sibling = best_m4a
            elif (best_video["ext"] or "").lower() == "webm":
                sibling = best_webm
            if sibling is not None and _mux_pair(best_video["ext"], sibling["ext"]):
                extra.append(("range", sibling["url"], allowlisted(sibling["headers"])))
        results.append(direct("video", best_video, extra))
    if best_audio is not None:
        results.append(direct("audio", best_audio))
    elif best_video is not None and not no_codec(best_video["acodec"]):
        if telluride_downloads:
            results.append(
                {"kind": "telluride-audio", "url": None, "height": 0, "format_id": None, "probes": []}
            )
        else:
            results.append(direct("audio", best_video))
    return results


def select_playlist(info):
    """getValidPlaylistResults: one row per non-null entry; a row needs a page URL to open."""
    rows = []
    for entry in info.get("entries") or []:
        if not isinstance(entry, dict):
            continue
        rows.append({"url": entry.get("webpage_url") or entry.get("url"), "title": entry.get("title")})
    return rows


# ---------------------------------------------------------------------------------------------
# Verdicts
# ---------------------------------------------------------------------------------------------


def effective_expect(expect, ci):
    """Both CI exceptions require a working row locally."""
    if not ci and expect in ("blocked-ci", "walled-ci"):
        return "ok"
    return "blocked" if expect == "walled-ci" else expect


def verdict(expect, problems):
    """A recognizable refusal must account for every problem on a blocked-ci row."""
    if not problems:
        return "PASS" if expect == "ok" else "UNEXPECTED_PASS"
    if expect == "blocked-ci":
        return "FAIL" if any(error_category(p) == "unknown" for p in problems) else "EXPECTED(blocked)"
    return "FAIL" if expect == "ok" else f"EXPECTED({expect})"


URL_RE = re.compile(r"https?://\S+", re.I)


def error_category(text):
    """Identify a refusal from the message, ignoring words in URLs."""
    t = URL_RE.sub(" ", text or "").lower()
    if re.search(r"\b(geo|your country|your region|your area|your location|blocked it in)\b", t):
        return "geo"
    if re.search(r"\b(log ?in|sign ?in|authentication|account|private|members|cookies|age)\b", t):
        return "login"
    if re.search(r"\b(http (?:error )?(?:403|429)|blocked|forbidden|bot|denied|network security|"
                 r"challenge|captcha|no answer|network is unreachable|host not found|"
                 r"connection timed out|unable to download webpage: (?:timeout: |.*\btimed out))\b", t):
        return "blocked"
    return "unknown"


# ---------------------------------------------------------------------------------------------
# Network probes
# ---------------------------------------------------------------------------------------------


_CA_FILES = ("/etc/ssl/cert.pem", "/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt")
_context = None


def ssl_context():
    """Verifying TLS context. A python.org build on macOS ships no CA bundle (its default store is
    empty), so fall back to the system's file; verification is never switched off."""
    global _context
    if _context is None:
        ctx = ssl.create_default_context()
        if not ctx.cert_store_stats().get("x509_ca"):
            for path in _CA_FILES:
                if os.path.exists(path):
                    ctx = ssl.create_default_context(cafile=path)
                    break
        _context = ctx
    return _context


def _request(url, headers, byte_range, timeout, retries=1):
    """(status, first bytes). A dropped connection or timeout is retried once: archive.org's
    redirect lands on a slow storage node now and then, which is not a dead link."""
    status, body = _request_once(url, headers, byte_range, timeout)
    while status is None and retries > 0:
        retries -= 1
        status, body = _request_once(url, headers, byte_range, timeout * 2)
    return status, body


def _request_once(url, headers, byte_range, timeout):
    hdrs = dict(headers)
    if not any(k.lower() == "user-agent" for k in hdrs):
        hdrs["User-Agent"] = FALLBACK_UA
    if byte_range:
        hdrs["Range"] = byte_range
    req = urllib.request.Request(url, headers=hdrs)
    try:
        with urllib.request.urlopen(req, timeout=timeout, context=ssl_context()) as resp:
            return resp.status, resp.read(2048)
    except urllib.error.HTTPError as e:
        return e.code, b""
    except Exception as e:  # DNS, TLS, timeout: not a verdict on the link itself
        return None, str(e).encode()


def probe(kind, url, headers, timeout=25):
    """(ok, note). `range`: a one-byte ranged GET answers 200/206. `hls`: the playlist answers."""
    if kind == "range":
        status, body = _request(url, headers, "bytes=0-0", timeout)
        if status is None:
            return False, f"no answer ({body[:80].decode(errors='replace')})"
        return status in (200, 206), f"HTTP {status}"
    status, body = _request(url, headers, None, timeout)
    if status is None:
        return False, f"no answer ({body[:80].decode(errors='replace')})"
    if status not in (200, 206):
        return False, f"HTTP {status}"
    return body.lstrip(b"\xef\xbb\xbf").startswith(b"#EXTM3U"), f"HTTP {status}, " + (
        "playlist" if body.lstrip(b"\xef\xbb\xbf").startswith(b"#EXTM3U") else "not a playlist"
    )


# ---------------------------------------------------------------------------------------------
# One row
# ---------------------------------------------------------------------------------------------


def parse_output(stdout):
    """(json or None, error text). The banner has no `{`; the JSON starts at the first one."""
    start = stdout.find("{")
    if start >= 0:
        try:
            return json.loads(stdout[start:]), None
        except json.JSONDecodeError:
            pass
    errors = [l[len("ERROR:") :].strip() for l in stdout.splitlines() if l.startswith("ERROR:")]
    if errors:
        return None, errors[-1]
    lines = [l for l in stdout.splitlines() if l.strip()]
    return None, lines[-1] if lines else "no output"


def extraction_failed(info):
    """No JSON, or an error object (the playlist mode's way of failing) instead of media."""
    return info is None or ("error" in info and "formats" not in info and "entries" not in info)


def check_row(row, binary, timeout, ci, prober=probe, runner=None):
    """Runs one row; returns its report dict. `runner(cmd, timeout)` and `prober` are test seams."""
    expect = effective_expect(row["expect"], ci)
    out = {
        "extractor_key": row["extractor_key"],
        "url": row["url"],
        "kind": row["kind"],
        "expect": row["expect"],
        "got_extractor": None,
        "shown": [],
        "problems": [],
        "seconds": 0.0,
    }
    started = time.time()
    cmd = [binary, "-p" if row["kind"] == "playlist" else "-m", row["url"]]
    info = error = None
    # a site that is merely slow or flaky gets a second try before the row fails
    for attempt in range(2 if expect == "ok" else 1):
        try:
            if runner:
                stdout = runner(cmd, timeout)
            else:
                proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
                stdout = proc.stdout + proc.stderr
        except subprocess.TimeoutExpired:
            stdout = f"ERROR: timed out after {timeout}s"
        info, error = parse_output(stdout)
        if not extraction_failed(info):
            break
    if extraction_failed(info):
        message = error or str(info.get("error"))
        out["problems"].append(f"extraction failed: {message}")
        out["error_category"] = error_category(message)
    else:
        out["got_extractor"] = info.get("extractor_key")
        passed_checks(row, info, out, prober)
    out["seconds"] = round(time.time() - started, 1)
    out["verdict"] = verdict(expect, out["problems"])
    return out


def passed_checks(row, info, out, prober):
    key = row["extractor_key"]
    got = info.get("extractor_key")
    if got and got.lower() != key.lower():
        out["problems"].append(f"answered by {got}, not {key}")
    if row["kind"] == "playlist":
        rows = select_playlist(info)
        out["shown"] = [{"kind": "entry", "url": r["url"]} for r in rows[:3]]
        if not rows:
            out["problems"].append("no entries: FrostWire would show nothing")
        elif not any(r["url"] for r in rows):
            out["problems"].append("entries have no URL to open")
        return
    results = select_results(info, True)
    android = select_results(info, False)
    out["android_shows"] = bool(android)
    if not results:
        out["problems"].append("FrostWire would show no results")
        return
    wanted = "audio" if row["kind"] == "audio" else "video"
    if not any(r["kind"].endswith(wanted) for r in results):
        out["problems"].append(f"no {wanted} result among {[r['kind'] for r in results]}")
    for r in results:
        shown = {"kind": r["kind"], "height": r["height"], "format_id": r["format_id"], "checks": []}
        for kind, url, headers in r["probes"]:
            ok, note = prober(kind, url, headers)
            shown["checks"].append({"probe": kind, "ok": ok, "note": note, "url": url[:120]})
            if not ok:
                out["problems"].append(f"{r['kind']} {r['format_id']}: {kind} probe failed ({note})")
        out["shown"].append(shown)


# ---------------------------------------------------------------------------------------------
# Evidence for a failing row
# ---------------------------------------------------------------------------------------------

# The headers telluride itself sends for a page (http::std_headers plus the age-gate cookies of
# the extractors that need them): the point is to see what telluride was answered, not to try
# a different client.
PAGE_HEADERS = {
    "User-Agent": FALLBACK_UA,
    "Accept": "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    "Accept-Language": "en-us,en;q=0.5",
    "Sec-Fetch-Mode": "navigate",
    "Cookie": "age_verified=1; accessAgeDisclaimerPH=1; accessPH=1; platform=pc",
}
PAGE_MARKERS = ("playervars", "mediaDefinition", "watch-container", "flashvars", "geoBlocked", "RNKEY", "video-title", "mainContent")
# strongest first; a bare "your region" or "captcha" is in every page's cookie and sign-up text
NOTICE_RES = tuple(
    re.compile(p, re.I)
    for p in (
        r"elected officials|verify your age|age[ -]verification",
        r"not available in your|blocked in your|unavailable in your",
        r"access denied|unusual traffic|are you (?:a )?human",
    )
)


def page_facts(status, final_url, body):
    """What a page answered, small enough for a CI log: status, where the redirects ended, size,
    which player markers it has, and the text around a wall notice. No titles or other content."""
    markup = re.sub(r"(?is)<(script|style|title)\b.*?</\1\s*>", " ", body)
    text = " ".join(re.sub(r"<[^>]*>", " ", markup).split())
    notice = next((m for m in (r.search(text) for r in NOTICE_RES) if m), None)
    raw = next((m for m in (r.search(markup) for r in NOTICE_RES) if m), None)
    return {
        "status": status,
        "final_url": final_url,
        "bytes": len(body),
        "markers": [m for m in PAGE_MARKERS if m in body],
        "watch_links": len(re.findall(r"""href=["']/watch/\d""", body)),
        # tag and classes of whatever carries a title, never its text
        "title_elements": sorted(
            {
                f"{tag} {' '.join(classes.split())}"
                for tag, classes in re.findall(r"""<(\w+)\b[^>]*\bclass=["']([^"']*video-title[^"']*)""", body)
            }
        )[:8],
        "link_classes": sorted(
            {
                " ".join((re.search(r"""\bclass=["']([^"']*)""", tag) or ["", "(none)"])[1].split())
                for tag in re.findall(r"""<a\b[^>]*\bhref=["']/watch/\d[^>]*>""", body)
            }
        )[:8],
        "notice": text[max(0, notice.start() - 80) : notice.end() + 160] if notice else None,
        "notice_html": " ".join(markup[max(0, raw.start() - 300) : raw.end() + 100].split()) if raw else None,
    }


def page_evidence(url, timeout=25):
    """page_facts for a live GET of `url`, or the reason there was no answer."""
    req = urllib.request.Request(url, headers=PAGE_HEADERS)
    try:
        try:
            resp = urllib.request.urlopen(req, timeout=timeout, context=ssl_context())
        except urllib.error.HTTPError as e:
            resp = e
        with resp:
            body = resp.read(4_000_000).decode("utf-8", errors="replace")
            return page_facts(resp.getcode(), resp.geturl(), body)
    except Exception as e:  # evidence only: never turns a report into a crash
        return {"status": None, "error": str(e)[:200]}


# ---------------------------------------------------------------------------------------------
# Driver
# ---------------------------------------------------------------------------------------------


def load_rows(path):
    rows = []
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            if not line.strip() or line.startswith("#") or line.startswith("extractor_key\t"):
                continue
            c = line.rstrip("\n").split("\t")
            if len(c) < 4:
                raise SystemExit(f"{path}:{n}: expected at least 4 tab separated columns")
            row = {
                "extractor_key": c[0],
                "url": c[1],
                "kind": c[2],
                "expect": c[3],
                "notes": c[4] if len(c) > 4 else "",
                "ci": c[5] if len(c) > 5 and c[5] else "run",
            }
            if row["kind"] not in ("video", "playlist", "audio"):
                raise SystemExit(f"{path}:{n}: kind must be video, playlist or audio")
            if row["expect"] not in EXPECTS:
                raise SystemExit(f"{path}:{n}: expect must be one of {EXPECTS}")
            if row["ci"] not in ("run", "skip"):
                raise SystemExit(f"{path}:{n}: ci must be run or skip")
            rows.append(row)
    return rows


def markdown(reports):
    counts = {}
    for r in reports:
        v = r["verdict"].split("(")[0]
        counts[v] = counts.get(v, 0) + 1
    lines = [
        "| " + ", ".join(f"{k} {v}" for k, v in sorted(counts.items())) + " |",
        "|---|",
        "",
        "| Extractor | Kind | Expect | Verdict | Shown | Detail |",
        "|---|---|---|---|---|---|",
    ]
    for r in reports:
        shown = ", ".join(
            f"{s['kind']}{'/' + str(s['height']) + 'p' if s.get('height') else ''}" for s in r["shown"][:3]
        )
        detail = "; ".join(r["problems"])[:160].replace("|", "\\|")
        lines.append(
            f"| {r['extractor_key']} | {r['kind']} | {r['expect']} | **{r['verdict']}** | {shown} | {detail} |"
        )
    return "\n".join(lines) + "\n"


def failures_markdown(reports, date=""):
    """The body of the GitHub issue: only the rows that FAIL, each with what is wrong."""
    bad = [r for r in reports if r["verdict"] == "FAIL"]
    lines = [f"Extractor health check {date}: **{len(bad)}** of {len(reports)} rows fail.", ""]
    for r in bad:
        # Never put media URLs in a public issue: they can read as promoting copyright
        # infringement. The key and the problem are enough; the URL is in health/urls.tsv.
        lines.append(f"- **{r['extractor_key']}** ({r['kind']})")
        for problem in r["problems"][:4]:
            lines.append(f"  - {URL_RE.sub('<url>', problem)}")
    lines += [
        "",
        "Run locally: `make health ONLY=<Key>`.",
        "Fix the FAIL rows first (see the telluride-extractor-sync skill); a row that fails for a",
        "good reason (login, geo, a block) is marked in `health/urls.tsv` instead.",
    ]
    return "\n".join(lines) + "\n"


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--binary", default=os.path.join(RS, "target", "release", "telluride"))
    ap.add_argument("--urls", default=os.path.join(RS, "health", "urls.tsv"))
    ap.add_argument("--json")
    ap.add_argument("--md")
    ap.add_argument("--fail-md", help="write only the failing rows, as a GitHub issue body")
    ap.add_argument("--failed-keys", help="write distinct failing extractor keys as a comma separated list")
    ap.add_argument("--only", help="comma separated extractor keys")
    ap.add_argument("--jobs", type=int, default=6)
    ap.add_argument("--timeout", type=int, default=90)
    ap.add_argument("--ci", action="store_true", default=bool(os.environ.get("CI")))
    args = ap.parse_args(argv)

    rows = load_rows(args.urls)
    if args.only:
        wanted = {k.lower() for k in args.only.split(",")}
        rows = [r for r in rows if r["extractor_key"].lower() in wanted]
    if args.ci:
        rows = [r for r in rows if r["ci"] != "skip"]
    if not os.path.exists(args.binary):
        raise SystemExit(f"{args.binary} not found: cargo build --release")

    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
        futures = [pool.submit(check_row, r, args.binary, args.timeout, args.ci) for r in rows]
        reports = [f.result() for f in futures]

    table = markdown(reports)
    sys.stdout.write(table)
    # the log and the JSON artifact only: the issue body is public and carries no URLs
    for r in reports:
        if r["verdict"] == "FAIL":
            r["evidence"] = page_evidence(r["url"])
            print(f"evidence {r['extractor_key']} {r['url']}: {json.dumps(r['evidence'])}", file=sys.stderr)
    if args.md:
        with open(args.md, "w", encoding="utf-8") as f:
            f.write(table)
    if args.fail_md:
        with open(args.fail_md, "w", encoding="utf-8") as f:
            f.write(failures_markdown(reports, time.strftime("%Y-%m-%d")))
    if args.json:
        with open(args.json, "w", encoding="utf-8") as f:
            json.dump(reports, f, indent=2)
    failed = sorted({r["extractor_key"] for r in reports if r["verdict"] == "FAIL"})
    if args.failed_keys:
        with open(args.failed_keys, "w", encoding="utf-8") as f:
            f.write(",".join(failed))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
