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
        for cmd in ("start", "watch", "sign-windows", "verify", "publish", "crates"):
            r = run(cmd)
            self.assertNotEqual(r.returncode, 0, cmd)
            self.assertIn("build number", r.stderr, cmd)

    def test_rejects_unknown_argument(self):
        r = run("start", "49", "--force")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("unknown argument", r.stderr)


if __name__ == "__main__":
    unittest.main()
