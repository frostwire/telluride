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


if __name__ == "__main__":
    unittest.main()
