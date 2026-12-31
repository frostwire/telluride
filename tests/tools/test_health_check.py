"""Tests for tools/health_check.py: FrostWire's selection (mirrored), verdicts, one row.

No network: the binary run and the probes are replaced by fakes.
Run: python3 -m unittest discover -s tests/tools -v
"""
import importlib.util
import json
import os
import subprocess
import tempfile
import unittest
from unittest.mock import patch

TOOL = os.path.join(os.path.dirname(__file__), "..", "..", "tools", "health_check.py")
URLS = os.path.join(os.path.dirname(__file__), "..", "..", "health", "urls.tsv")
spec = importlib.util.spec_from_file_location("health_check", TOOL)
hc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hc)


def fmt(**kw):
    f = {"format_id": "f", "url": "https://cdn.example.com/a.mp4", "ext": "mp4", "protocol": "https"}
    f.update(kw)
    return f


def kinds(results):
    return [r["kind"] for r in results]


class SelectionTest(unittest.TestCase):
    def test_a_format_without_a_url_is_ignored(self):
        self.assertEqual(hc.select_results({"formats": [fmt(url=""), None, {"ext": "mp4"}]}), [])

    def test_unknown_codecs_are_judged_by_the_container(self):
        # XVideos' low and high MP4: null codecs, no height; the later one wins the tie
        info = {"formats": [fmt(format_id="mp4-low", url="https://c/low.mp4", vcodec=None, acodec=None),
                            fmt(format_id="mp4-high", url="https://c/high.mp4", vcodec=None, acodec=None)]}
        r = hc.select_results(info)
        self.assertEqual(kinds(r), ["video", "telluride-audio"])
        self.assertEqual(r[0]["format_id"], "mp4-high")

    def test_an_audio_container_with_unknown_codecs_is_audio(self):
        r = hc.select_results({"formats": [fmt(ext="mp3", url="https://c/a.mp3", vcodec=None, acodec=None)]})
        self.assertEqual(kinds(r), ["audio"])

    def test_one_side_none_and_the_other_unknown_is_still_offered_like_frostwire_does(self):
        # Audius, Vocaroo, Coub: vcodec "none" with acodec null is an audio file, and the reverse
        # a video-only file (FrostWire e87e29c70)
        audio = hc.select_results({"formats": [fmt(ext="mp3", vcodec="none", acodec=None)]})
        self.assertEqual(kinds(audio), ["audio"])
        video = hc.select_results(
            {"formats": [fmt(ext="mp4", url="https://c/v.mp4", vcodec=None, acodec="none", height=720, width=1280)]}
        )
        self.assertEqual(kinds(video), ["video"])

    def test_hls_is_never_a_direct_file_and_hls_only_pages_are_telluride_downloads(self):
        hls = fmt(format_id="hls-1080", url="https://c/master.m3u8", protocol="m3u8_native",
                  vcodec="avc1", acodec="mp4a", height=1080, width=1920)
        r = hc.select_results({"formats": [hls]})
        self.assertEqual(kinds(r), ["telluride-video"])
        self.assertEqual(r[0]["probes"][0][0], "hls")
        # Android (tellurideDownloads=false) shows nothing for such a page
        self.assertEqual(hc.select_results({"formats": [hls]}, telluride_downloads=False), [])

    def test_the_tallest_hls_wins_and_a_direct_video_beats_hls(self):
        lo = fmt(format_id="lo", url="https://c/lo.m3u8", protocol="m3u8_native", vcodec="avc1", height=480)
        hi = fmt(format_id="hi", url="https://c/hi.m3u8", protocol="m3u8_native", vcodec="avc1", height=1080)
        self.assertEqual(hc.select_results({"formats": [lo, hi]})[0]["format_id"], "hi")
        direct = fmt(format_id="mp4", vcodec="avc1", acodec="mp4a", height=360, width=640)
        self.assertEqual(hc.select_results({"formats": [hi, direct]})[0]["kind"], "video")

    def test_audio_only_hls_is_a_telluride_audio_download(self):
        # SoundCloud: every format is HLS audio; FrostWire has Telluride download the page (the later,
        # better rendition wins)
        a = fmt(format_id="lo", url="https://c/lo.m3u8", protocol="m3u8_native", ext="m4a", vcodec="none", acodec="mp4a.40.2")
        b = fmt(format_id="hi", url="https://c/hi.m3u8", protocol="m3u8_native", ext="m4a", vcodec="none", acodec="mp4a.40.2")
        r = hc.select_results({"formats": [a, b]})
        self.assertEqual([x["kind"] for x in r], ["telluride-audio"])
        self.assertEqual(r[0]["format_id"], "hi")
        self.assertEqual(r[0]["probes"][0][0], "hls")
        self.assertEqual(hc.select_results({"formats": [a, b]}, False), [])

    def test_small_formats_are_skipped_when_there_are_several(self):
        small = fmt(format_id="s", vcodec="avc1", acodec="mp4a", height=144, width=256)
        big = fmt(format_id="b", url="https://c/b.mp4", vcodec="avc1", acodec="mp4a", height=720, width=1280)
        self.assertEqual(hc.select_results({"formats": [small, big]})[0]["format_id"], "b")
        self.assertEqual(hc.select_results({"formats": [small]})[0]["format_id"], "s")

    def test_dash_video_gets_the_m4a_sibling_probed_too(self):
        v = fmt(format_id="v", vcodec="avc1", acodec="none", height=1080, width=1920)
        a = fmt(format_id="a", url="https://c/a.m4a", ext="m4a", vcodec="none", acodec="mp4a", filesize=10)
        r = hc.select_results({"formats": [v, a]})
        self.assertEqual(kinds(r), ["video", "audio"])
        self.assertEqual([p[1] for p in r[0]["probes"]], ["https://cdn.example.com/a.mp4", "https://c/a.m4a"])

    def test_headers_are_filtered_to_frostwires_allowlist(self):
        f = fmt(vcodec="avc1", acodec="mp4a", height=720, width=1280,
                http_headers={"User-Agent": "UA", "Referer": "https://r", "X-Secret": "no", "sec-fetch-mode": "navigate"})
        headers = hc.select_results({"formats": [f]})[0]["probes"][0][2]
        self.assertEqual(headers, {"User-Agent": "UA", "Referer": "https://r", "sec-fetch-mode": "navigate"})

    def test_a_muxed_only_page_offers_a_telluride_audio_row_without_a_url(self):
        f = fmt(vcodec="avc1", acodec="mp4a", height=720, width=1280)
        r = hc.select_results({"formats": [f]})
        self.assertEqual(kinds(r), ["video", "telluride-audio"])
        self.assertEqual(r[1]["probes"], [])

    def test_playlist_rows_need_an_entry_with_a_url(self):
        self.assertEqual(hc.select_playlist({"entries": [None, {"title": "a"}]}), [{"url": None, "title": "a"}])
        rows = hc.select_playlist({"entries": [{"url": "u"}, {"webpage_url": "w", "url": "u"}]})
        self.assertEqual([r["url"] for r in rows], ["u", "w"])


class VerdictTest(unittest.TestCase):
    def test_verdicts(self):
        self.assertEqual(hc.verdict("ok", []), "PASS")
        self.assertEqual(hc.verdict("ok", ["error"]), "FAIL")
        self.assertEqual(hc.verdict("login", ["error"]), "EXPECTED(login)")
        self.assertEqual(hc.verdict("blocked", []), "UNEXPECTED_PASS")

    def test_ci_expectations_are_ok_locally(self):
        for expect in ("blocked-ci", "walled-ci"):
            self.assertEqual(hc.effective_expect(expect, False), "ok")
        self.assertEqual(hc.effective_expect("login", True), "login")

    def test_error_categories(self):
        self.assertEqual(hc.error_category("Account authentication is required"), "login")
        self.assertEqual(hc.error_category("HTTP Error 403: Forbidden"), "blocked")
        self.assertEqual(hc.error_category("not available in your country"), "geo")
        for message in ("???", "Unable to download webpage", "not available in this format",
                        "HTTP 404: https://x/login/403?geo=bot"):
            self.assertEqual(hc.error_category(message), "unknown", message)


class OutputTest(unittest.TestCase):
    def test_json_after_the_banner(self):
        info, err = hc.parse_output('Banner Build 49\nCopyright\n\n{"title": "t"}\n')
        self.assertEqual(info, {"title": "t"})
        self.assertIsNone(err)

    def test_error_line(self):
        info, err = hc.parse_output("Banner\nERROR: [Reddit] Account authentication is required\n")
        self.assertIsNone(info)
        self.assertEqual(err, "[Reddit] Account authentication is required")


def run_row(row, stdout, prober=lambda kind, url, headers: (True, "HTTP 206"), ci=False):
    row = {"notes": "", "ci": "run", **row}
    return hc.check_row(row, "telluride", 5, ci, prober=prober, runner=lambda cmd, t: stdout)


GOOD = json.dumps({"extractor_key": "Youporn", "title": "t", "formats": [
    fmt(format_id="1080", vcodec="avc1", acodec="mp4a", height=1080, width=1920)]})


class RowTest(unittest.TestCase):
    base = {"extractor_key": "Youporn", "url": "https://x/", "kind": "video", "expect": "ok"}

    def test_blocked_ci_reports_missing_formats(self):
        row = {**self.base, "expect": "blocked-ci"}
        result = run_row(row, "ERROR: No video formats found", ci=True)
        self.assertEqual(result["verdict"], "FAIL")

    def test_blocked_ci_reports_cli_timeout(self):
        def hung(cmd, timeout):
            raise subprocess.TimeoutExpired(cmd, timeout)

        row = {**self.base, "expect": "blocked-ci"}
        result = hc.check_row(row, "telluride", 5, ci=True, runner=hung)
        self.assertEqual(result["verdict"], "FAIL")

    def test_blocked_ci_accepts_only_refusals(self):
        row = {**self.base, "expect": "blocked-ci"}
        for message in ("HTTP Error 403", "HTTP 429", "not available in your area",
                        "Sign in to confirm you’re not a bot", "Network is unreachable",
                        "Unable to download webpage: Connection timed out",
                        "Unable to download webpage: timeout: connect",
                        "Unable to download webpage: host not found"):
            with self.subTest(message=message):
                result = run_row(row, "ERROR: " + message, ci=True)
                self.assertEqual(result["verdict"], "EXPECTED(blocked)")
        result = run_row(row, GOOD, prober=lambda *args: (False, "no answer"), ci=True)
        self.assertEqual(result["verdict"], "EXPECTED(blocked)")
        mixed = run_row({**row, "extractor_key": "Other"}, GOOD,
                        prober=lambda *args: (False, "HTTP 403"), ci=True)
        self.assertEqual(mixed["verdict"], "FAIL")

    def test_walled_ci_accepts_missing_formats(self):
        row = {**self.base, "expect": "walled-ci"}
        result = run_row(row, "ERROR: No video formats found", ci=True)
        self.assertEqual(result["verdict"], "EXPECTED(blocked)")

    def test_a_working_row_passes(self):
        r = run_row(self.base, GOOD)
        self.assertEqual(r["verdict"], "PASS", r["problems"])

    def test_a_dead_direct_link_fails(self):
        r = run_row(self.base, GOOD, prober=lambda k, u, h: (False, "HTTP 410"))
        self.assertEqual(r["verdict"], "FAIL")
        self.assertIn("HTTP 410", r["problems"][0])

    def test_the_wrong_extractor_fails(self):
        r = run_row({**self.base, "extractor_key": "Eporner"}, GOOD)
        self.assertEqual(r["verdict"], "FAIL")
        self.assertIn("not Eporner", r["problems"][0])

    def test_no_results_fails_and_a_login_row_is_expected(self):
        empty = json.dumps({"extractor_key": "Youporn", "formats": []})
        self.assertEqual(run_row(self.base, empty)["verdict"], "FAIL")
        err = "ERROR: [Instagram] login required\n"
        self.assertEqual(run_row({**self.base, "expect": "login"}, err)["verdict"], "EXPECTED(login)")

    def test_a_row_marked_blocked_that_works_is_an_unexpected_pass(self):
        r = run_row({**self.base, "expect": "blocked"}, GOOD)
        self.assertEqual(r["verdict"], "UNEXPECTED_PASS")

    def test_an_audio_row_needs_an_audio_result(self):
        r = run_row({**self.base, "kind": "audio"}, GOOD)  # only video + telluride-audio: audio is there
        self.assertEqual(r["verdict"], "PASS", r["problems"])
        only_video = json.dumps({"extractor_key": "Youporn", "formats": [
            fmt(url="https://c/m.m3u8", protocol="m3u8_native", vcodec="avc1", height=720)]})
        self.assertEqual(run_row({**self.base, "kind": "audio"}, only_video)["verdict"], "FAIL")

    def test_a_playlist_row(self):
        pl = json.dumps({"extractor_key": "Youporn", "entries": [{"url": "https://x/v"}]})
        self.assertEqual(run_row({**self.base, "kind": "playlist"}, pl)["verdict"], "PASS")
        self.assertEqual(run_row({**self.base, "kind": "playlist"}, json.dumps({"entries": []}))["verdict"], "FAIL")

    def test_an_hls_only_page_probes_the_playlist(self):
        hls = json.dumps({"extractor_key": "Youporn", "formats": [
            fmt(url="https://c/m.m3u8", protocol="m3u8_native", vcodec="avc1", height=720)]})
        seen = []
        r = run_row(self.base, hls, prober=lambda k, u, h: (seen.append(k) or True, "ok"))
        self.assertEqual(r["verdict"], "PASS")
        self.assertEqual(seen, ["hls"])


class UrlListTest(unittest.TestCase):
    def test_the_shipped_list_parses_and_covers_every_kind_and_expectation(self):
        rows = hc.load_rows(URLS)
        self.assertGreater(len(rows), 40)
        self.assertEqual({r["kind"] for r in rows}, {"video", "playlist", "audio"})
        self.assertTrue({"ok", "blocked", "blocked-ci", "walled-ci"} <= {r["expect"] for r in rows})
        for r in rows:
            self.assertTrue(r["url"].startswith("http"), r)

    def test_a_bad_row_is_rejected(self):
        with tempfile.NamedTemporaryFile("w", suffix=".tsv", delete=False) as f:
            f.write("X\thttps://x/\tvideo\tmaybe\n")
        with self.assertRaises(SystemExit):
            hc.load_rows(f.name)
        os.unlink(f.name)

    def test_failed_keys_are_distinct_and_exclude_expected_failures_and_passes(self):
        def check(row, *args):
            return dict(row, verdict=row["url"], shown=[], problems=[])

        with tempfile.TemporaryDirectory() as tmp, patch.object(hc, "check_row", check), \
                patch.object(hc, "page_evidence", return_value={}):
            urls = os.path.join(tmp, "urls.tsv")
            keys = os.path.join(tmp, "keys")
            with open(urls, "w") as f:
                f.write("A\tPASS\tvideo\tok\nB\tEXPECTED(blocked)\tvideo\tblocked-ci\n")
                f.write("C\tFAIL\tvideo\tok\nC\tFAIL\taudio\tok\nD\tFAIL\tvideo\tok\n")
            args = ["--binary", TOOL, "--urls", urls, "--failed-keys", keys]
            self.assertEqual(hc.main(args), 1)
            with open(keys) as f:
                self.assertEqual(f.read(), "C,D")
            self.assertEqual(hc.main(args + ["--only", "A,B"]), 0)
            with open(keys) as f:
                self.assertEqual(f.read(), "")

    def test_the_issue_body_lists_only_failing_rows(self):
        body = hc.failures_markdown(
            [{"extractor_key": "Good", "kind": "video", "url": "https://g/", "verdict": "PASS", "problems": []},
             {"extractor_key": "Eporner", "kind": "video", "url": "https://e/", "verdict": "FAIL",
              "problems": ["answered by Generic, not Eporner"]},
             {"extractor_key": "Reddit", "kind": "video", "url": "https://r/", "verdict": "EXPECTED(blocked)",
              "problems": ["x"]}],
            "2026-11-30",
        )
        self.assertIn("**1** of 3 rows fail", body)
        self.assertIn("Eporner", body)
        self.assertNotIn("Reddit", body)
        self.assertNotIn("Good", body)

    def test_the_issue_body_never_contains_media_urls(self):
        body = hc.failures_markdown(
            [{"extractor_key": "X", "kind": "video", "url": "https://x.example/watch?v=1", "verdict": "FAIL",
              "problems": ["extraction failed: HTTP Error 404: https://x.example/watch?v=1"]}],
            "2026-12-01",
        )
        self.assertNotIn("x.example", body)
        self.assertIn("HTTP Error 404: <url>", body)

    def test_markdown_counts_verdicts(self):
        md = hc.markdown([{"extractor_key": "A", "kind": "video", "expect": "ok", "verdict": "PASS",
                           "shown": [], "problems": []},
                          {"extractor_key": "B", "kind": "video", "expect": "ok", "verdict": "FAIL",
                           "shown": [], "problems": ["a | b"]}])
        self.assertIn("FAIL 1, PASS 1", md)
        self.assertIn("a \\| b", md)


class PageFactsTest(unittest.TestCase):
    def test_a_wall_is_reported_with_its_notice_and_no_title(self):
        body = (
            "<html><head><title>Some video name</title><script>var playervars = 1;</script></head>"
            "<body><div id='watch-container'></div><p>You must verify your age to continue.</p></body></html>"
        )
        facts = hc.page_facts(200, "https://example.com/wall", body)
        self.assertEqual(facts["status"], 200)
        self.assertEqual(facts["final_url"], "https://example.com/wall")
        self.assertEqual(facts["markers"], ["playervars", "watch-container"])
        self.assertIn("verify your age", facts["notice"])
        self.assertNotIn("Some video name", facts["notice"])

    def test_an_ordinary_page_has_no_notice(self):
        self.assertIsNone(hc.page_facts(200, "https://example.com/", "<p>hello</p>")["notice"])


if __name__ == "__main__":
    unittest.main()
