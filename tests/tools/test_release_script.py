"""tools/release.sh guards that need no network: it refuses bad input and never acts without --go."""

import subprocess
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "tools" / "release.sh"


def run(*args):
    return subprocess.run(["bash", str(SCRIPT), *args], capture_output=True, text=True)


class ReleaseScriptTest(unittest.TestCase):
    def test_help(self):
        r = run("--help")
        self.assertEqual(r.returncode, 0)
        self.assertIn("--go", r.stdout)

    def test_unknown_command(self):
        r = run("frobnicate")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("unknown command", r.stderr)

    def test_commands_need_a_build_number(self):
        for cmd in ("status", "crates"):
            r = run(cmd)
            self.assertNotEqual(r.returncode, 0, cmd)
            self.assertIn("build number", r.stderr, cmd)

    def test_rejects_unknown_argument(self):
        r = run("49", "--force")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("unknown argument", r.stderr)

    def test_a_build_number_alone_is_a_dry_run(self):
        r = run("9999")
        self.assertEqual(r.returncode, 0)
        self.assertIn("dry run", r.stdout)
        self.assertIn("website", r.stdout)
        # the one step goes all the way: crates.io and FrostWire's submodule are phases too
        self.assertIn("crates", r.stdout)
        self.assertIn("frostwire", r.stdout)
        self.assertLess(r.stdout.index("website"), r.stdout.index("crates"))
        self.assertLess(r.stdout.index("crates"), r.stdout.index("frostwire"))

    def test_nothing_is_published_before_the_tagged_commit_passed_ci(self):
        phases = [line.split()[0] for line in run("9999").stdout.splitlines() if line.startswith("  ")]
        self.assertLess(phases.index("verify"), phases.index("checks"))
        self.assertLess(phases.index("checks"), phases.index("publish"))
        # the docs are rebuilt once the crate they document is out, before FrostWire moves
        self.assertLess(phases.index("crates"), phases.index("docs"))
        self.assertLess(phases.index("docs"), phases.index("frostwire"))

    def test_unknown_phase_is_rejected(self):
        r = run("9999", "--go", "--from", "frobnicate")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("unknown phase", r.stderr)


if __name__ == "__main__":
    unittest.main()
