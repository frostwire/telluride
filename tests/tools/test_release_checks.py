"""tools/release_checks.py: when the required CI is good enough to publish, and what docs serve."""

import importlib.util
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "release_checks", Path(__file__).resolve().parents[2] / "tools" / "release_checks.py"
)
rc = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rc)

OK = {"status": "completed", "conclusion": "success"}
BAD = {"status": "completed", "conclusion": "failure"}
RUNNING = {"status": "in_progress", "conclusion": ""}


class CiVerdictTest(unittest.TestCase):
    def test_every_workflow_succeeded(self):
        self.assertEqual(rc.ci_verdict({"rs-ci.yml": [OK], "rs-fuzz.yml": [OK]}), (rc.PASSED, []))

    def test_one_success_is_enough_when_a_commit_ran_twice(self):
        # the tag and master both run CI on the release commit
        self.assertEqual(rc.ci_verdict({"rs-ci.yml": [BAD, OK]})[0], rc.PASSED)

    def test_a_running_workflow_means_wait(self):
        state, lines = rc.ci_verdict({"rs-ci.yml": [OK], "rs-fuzz.yml": [RUNNING]})
        self.assertEqual(state, rc.WAIT)
        self.assertEqual(lines, ["rs-fuzz.yml: still running"])

    def test_a_failure_stops_the_release_even_while_another_runs(self):
        state, lines = rc.ci_verdict({"rs-ci.yml": [BAD], "rs-fuzz.yml": [RUNNING]})
        self.assertEqual(state, rc.FAILED)
        self.assertEqual(lines, ["rs-ci.yml: failure", "rs-fuzz.yml: still running"])

    def test_a_workflow_that_never_ran_fails(self):
        self.assertEqual(rc.ci_verdict({"rs-ci.yml": []}), (rc.FAILED, ["rs-ci.yml: no run on this commit"]))

    def test_a_cancelled_run_is_not_a_pass(self):
        cancelled = {"status": "completed", "conclusion": "cancelled"}
        self.assertEqual(rc.ci_verdict({"rs-fuzz.yml": [cancelled]}), (rc.FAILED, ["rs-fuzz.yml: cancelled"]))


class DocsVersionTest(unittest.TestCase):
    def test_reads_the_project_version(self):
        state = {"projects": {"telluride": {"version": "53.0.0", "commit": "1dcf63b"}}}
        self.assertEqual(rc.docs_version(state, "telluride"), "53.0.0")

    def test_a_state_without_the_projects_wrapper(self):
        self.assertEqual(rc.docs_version({"telluride": {"version": "52.0.0"}}, "telluride"), "52.0.0")

    def test_an_unknown_project_or_shape_is_none(self):
        self.assertIsNone(rc.docs_version({"projects": {}}, "telluride"))
        self.assertIsNone(rc.docs_version({"projects": {"telluride": "53"}}, "telluride"))
        self.assertIsNone(rc.docs_version({"projects": []}, "telluride"))



# The Telluride part of frostwire.com/downloads as the site renders it (2026-12-18).
PAGE_54 = """
<h2>Telluride CLI <small>Build 54</small></h2>
<a href="/download/?tool=telluride-win"><span>Windows<small>telluride_windows.x86_64.zip</small></span></a>
<a href="/download/?tool=telluride-mac_arm64"><span>Apple Silicon<small>telluride_macos.arm64.zip</small></span></a>
<a href="/download/?tool=telluride-mac_x86_64"><span>Intel<small>telluride_macos.x86_64.zip</small></span></a>
<a href="/download/?tool=telluride-linux_x86_64"><span>x86_64<small>telluride_linux.x86_64.tar.gz</small></span></a>
<a href="/download/?tool=telluride-linux_arm64"><span>ARM64<small>telluride_linux.arm64.tar.gz</small></span></a>
<h2>FrostWire <small>Build 340</small></h2>
"""


class DownloadsPageTest(unittest.TestCase):
    def test_the_live_markup_of_build_54_passes(self):
        self.assertEqual(rc.downloads_page_problems(PAGE_54, 54), [])

    def test_an_older_build_on_the_page_fails(self):
        problems = rc.downloads_page_problems(PAGE_54.replace("Build 54", "Build 53"), 54)
        self.assertEqual(problems, ["the Telluride heading says build 53, not 54"])

    def test_the_other_products_build_numbers_do_not_count(self):
        page = PAGE_54.replace("Telluride CLI <small>Build 54</small>", "Telluride CLI")
        self.assertEqual(rc.downloads_page_problems(page, 340)[0], "no Telluride CLI heading with a build number")

    def test_a_missing_download_fails(self):
        page = PAGE_54.replace("telluride_macos.x86_64.zip", "")
        self.assertEqual(rc.downloads_page_problems(page, 54), ["no telluride_macos.x86_64.zip"])

    def test_build_53_lists_the_bare_programs(self):
        self.assertIn("telluride_macos.arm64", rc.telluride_downloads(53))
        self.assertIn("telluride.exe", rc.telluride_downloads(53))
        self.assertNotIn("telluride.exe", rc.telluride_downloads(54))
        # the bare name must not match inside the build 54 archive name
        self.assertIn("no telluride_macos.arm64", rc.downloads_page_problems(PAGE_54.replace("Build 54", "Build 53"), 53))


if __name__ == "__main__":
    unittest.main()
