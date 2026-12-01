"""Tests for tools/extractor_sync.py against a synthetic yt-dlp-like repo.

Run: python3 -m unittest discover -s tests/tools -v
"""
import json
import os
import subprocess
import sys
import tempfile
import unittest

TOOL = os.path.join(os.path.dirname(__file__), "..", "..", "tools", "extractor_sync.py")


def sh(cwd, *cmd, env=None):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, env=env)
    assert r.returncode == 0, f"{cmd}: {r.stderr}"
    return r.stdout.strip()


class SyncToolTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = self.tmp.name
        self.up = os.path.join(t, "upstream")
        os.makedirs(os.path.join(self.up, "yt_dlp", "extractor"))
        sh(self.up, "git", "init", "-q", "-b", "master")
        sh(self.up, "git", "config", "user.email", "t@example.com")
        sh(self.up, "git", "config", "user.name", "t")
        self.clone = os.path.join(t, "clone")
        self.c0 = self.commit("yt_dlp/extractor/vimeo.py", "v0", "[ie/vimeo] initial")
        self.commit("yt_dlp/extractor/other.py", "o0", "[ie/other] unrelated")
        self.c1 = self.commit("yt_dlp/extractor/vimeo.py", "v1", "[ie/vimeo] fix formats")
        self.c2 = self.commit("yt_dlp/extractor/vimeo.py", "v2", "[cleanup] tidy")
        self.commit("yt_dlp/extractor/common.py", "c1", "[ie] fix m3u8 parsing")
        sh(t, "git", "clone", "-q", self.up, self.clone)
        self.ledger = os.path.join(t, "PORTED.tsv")
        with open(self.ledger, "w") as f:
            f.write("rust_module\tyt_dlp_file\tyt_dlp_commit\tported_on\tnotes\n")
            f.write(f"vimeo\tyt_dlp/extractor/vimeo.py\t{self.c0}\t2026-01-01\t\n")
        self.env = {**os.environ, "TELLURIDE_LEDGER": self.ledger, "TELLURIDE_BASELINE": os.path.join(t, "BASE")}

    def tearDown(self):
        self.tmp.cleanup()

    def commit(self, path, content, msg):
        full = os.path.join(self.up, path)
        with open(full, "a") as f:
            f.write(content + "\n")
        sh(self.up, "git", "add", path)
        sh(self.up, "git", "commit", "-q", "-m", msg)
        return sh(self.up, "git", "rev-parse", "HEAD")

    def run_tool(self, *args, check=True):
        r = subprocess.run([sys.executable, TOOL, "--ytdlp", self.clone, *args], capture_output=True, text=True, env=self.env)
        if check:
            self.assertEqual(r.returncode, 0, r.stderr)
        return r

    def test_lists_only_commits_touching_the_ported_file_after_the_synced_one(self):
        data = json.loads(self.run_tool("--format", "json").stdout)
        subjects = [c["subject"] for c in data["extractors"][0]["changes"]]
        self.assertEqual(subjects, ["[ie/vimeo] fix formats", "[cleanup] tidy"])

    def test_cleanup_commits_are_marked_low_priority(self):
        data = json.loads(self.run_tool("--format", "json").stdout)
        flags = {c["subject"]: c["low_priority"] for c in data["extractors"][0]["changes"]}
        self.assertFalse(flags["[ie/vimeo] fix formats"])
        self.assertTrue(flags["[cleanup] tidy"])

    def test_shared_helper_changes_are_reported(self):
        md = self.run_tool().stdout
        self.assertIn("Shared helpers changed upstream", md)
        self.assertIn("fix m3u8 parsing", md)

    def test_markdown_report_names_the_module(self):
        md = self.run_tool().stdout
        self.assertIn("## vimeo", md)
        self.assertIn("1 of 1 ported extractors", md)

    def test_advance_moves_the_ledger_and_clears_drift(self):
        self.run_tool("--advance", "vimeo")
        data = json.loads(self.run_tool("--format", "json").stdout)
        self.assertEqual(data["extractors"][0]["changes"], [])
        with open(self.ledger) as f:
            self.assertIn(sh(self.clone, "git", "rev-parse", "origin/master")[:9], f.read())

    def test_advance_to_a_specific_commit(self):
        self.run_tool("--advance", "vimeo", self.c1)
        data = json.loads(self.run_tool("--format", "json").stdout)
        self.assertEqual([c["subject"] for c in data["extractors"][0]["changes"]], ["[cleanup] tidy"])

    def test_advance_unknown_module_fails(self):
        self.assertNotEqual(self.run_tool("--advance", "nope", check=False).returncode, 0)

    def test_fail_if_drift_sets_exit_code(self):
        self.assertEqual(self.run_tool("--fail-if-drift", check=False).returncode, 1)
        self.run_tool("--advance", "vimeo")
        self.assertEqual(self.run_tool("--fail-if-drift", check=False).returncode, 0)

    def test_deleted_upstream_file_is_flagged(self):
        sh(self.up, "git", "rm", "-q", "yt_dlp/extractor/vimeo.py")
        sh(self.up, "git", "commit", "-q", "-m", "[ie/vimeo] remove")
        data = json.loads(self.run_tool("--format", "json").stdout)
        self.assertTrue(data["extractors"][0]["deleted_upstream"])

    def test_a_descriptive_file_column_is_read_for_its_paths_and_a_row_without_one_is_skipped(self):
        with open(self.ledger, "a") as f:
            f.write(f"vimeo2\tyt_dlp/extractor/vimeo.py (formats) + yt_dlp/extractor/other.py\t{self.c0}\t2026-01-01\t\n")
            f.write(f"ours\t(none: yt-dlp has no such extractor)\t{self.c0}\t2026-01-01\t\n")
        data = json.loads(self.run_tool("--format", "json").stdout)
        by = {e["module"]: e for e in data["extractors"]}
        self.assertEqual(by["vimeo2"]["files"], ["yt_dlp/extractor/vimeo.py", "yt_dlp/extractor/other.py"])
        self.assertFalse(by["vimeo2"]["deleted_upstream"])
        self.assertNotIn("ours", by)

    def test_new_extractors_since_baseline(self):
        with open(os.path.join(self.tmp.name, "BASE"), "w") as f:
            f.write(self.c0 + "\n")
        self.commit("yt_dlp/extractor/brandnew.py", "x", "[ie/brandnew] add")
        out = self.run_tool("--new").stdout.split()
        self.assertIn("yt_dlp/extractor/brandnew.py", out)
        self.assertIn("yt_dlp/extractor/other.py", out)
        self.assertNotIn("yt_dlp/extractor/vimeo.py", out)

    def test_new_requires_a_baseline(self):
        self.assertNotEqual(self.run_tool("--new", check=False).returncode, 0)


if __name__ == "__main__":
    unittest.main()
