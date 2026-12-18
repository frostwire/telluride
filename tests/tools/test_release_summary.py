"""tools/release_summary.py: the summary file's rules, the tweet and the card page (no network, no Chrome)."""

import importlib.util
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "release_summary", Path(__file__).resolve().parents[2] / "tools" / "release_summary.py"
)
rs = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rs)

SENTENCE = "downloads that stopped partway now finish"


class ReleaseSummaryTest(unittest.TestCase):
    def test_the_sentence_of_this_build(self):
        self.assertEqual(rs.parse_summary(f"build 54: {SENTENCE}\n", 54), SENTENCE)
        self.assertEqual(rs.parse_summary("\nbuild 54:   two \t words\n\n", 54), "two words")

    def test_a_summary_left_from_the_last_build_is_refused(self):
        with self.assertRaises(rs.SummaryError) as e:
            rs.parse_summary(f"build 53: {SENTENCE}", 54)
        self.assertIn("not 54", str(e.exception))

    def test_the_shape_of_the_line_is_checked(self):
        for text in ("", f"{SENTENCE}", f"build 54: {SENTENCE}.", f"build 54: Downloads finish",
                     f"build 54: {SENTENCE}\nbuild 54: again"):
            with self.subTest(text=text), self.assertRaises(rs.SummaryError):
                rs.parse_summary(text, 54)

    def test_a_missing_file_says_what_to_write(self):
        with tempfile.TemporaryDirectory() as d, self.assertRaises(rs.SummaryError) as e:
            rs.read_summary(54, Path(d) / "summary.txt")
        self.assertIn("build 54:", str(e.exception))

    def test_the_tweet_names_the_build_and_links_the_release(self):
        t = rs.tweet(54, SENTENCE)
        self.assertTrue(t.startswith(f"Telluride build 54 is out: {SENTENCE}. "))
        self.assertTrue(t.endswith("\nhttps://github.com/frostwire/telluride/releases/tag/telluride-build-54"))

    def test_links_count_as_23_characters(self):
        self.assertEqual(rs.tweet_length("ab https://example.com/a/very/long/path/indeed"), 3 + 23)

    def test_a_summary_too_long_for_x_is_refused_with_the_excess(self):
        rs.check(54, SENTENCE)
        with self.assertRaises(rs.SummaryError) as e:
            rs.check(54, "word " * 60)
        self.assertIn("shorten the summary by", str(e.exception))

    def test_the_committed_summary_is_valid(self):
        line = (rs.ROOT / "release" / "summary.txt").read_text(encoding="utf-8").strip()
        build = int(line.split(":")[0].split()[1])
        rs.check(build, rs.read_summary(build))

    def test_the_card_page_is_self_contained_and_escapes_the_sentence(self):
        page = rs.card_html(54, "fixes <b> & quotes", b"\x89PNG")
        self.assertIn("Build 54", page)
        self.assertIn("Fixes &lt;b&gt; &amp; quotes.", page)
        self.assertIn("data:image/png;base64,", page)
        self.assertNotIn("http://", page)
        self.assertNotIn("https://", page)
        self.assertNotIn('class="logo"', rs.card_html(54, SENTENCE, None))


if __name__ == "__main__":
    unittest.main()
