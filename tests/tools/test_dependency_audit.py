"""`make deny` checks every lockfile that ships: the crate's and the Android library's (jni/)."""

import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class DependencyAudit(unittest.TestCase):
    def test_make_deny_checks_the_crate_and_the_android_library(self):
        plan = subprocess.run(
            ["make", "-n", "--no-print-directory", "deny"], cwd=ROOT, capture_output=True, text=True, check=True
        ).stdout
        checks = [line for line in plan.splitlines() if " deny " in line and " check" in line]
        self.assertTrue(all("--locked" in line for line in checks), checks)
        self.assertTrue(any("jni/Cargo.toml" not in line for line in checks), checks)
        android = [line for line in checks if "--manifest-path jni/Cargo.toml" in line]
        self.assertEqual(1, len(android), checks)
        # One policy for both.
        self.assertIn(f"--config {ROOT / 'deny.toml'}", android[0])


if __name__ == "__main__":
    unittest.main()
