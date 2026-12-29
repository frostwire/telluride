"""The oldest Rust we promise is one number, and `make msrv` builds with it."""
import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def stated(path, pattern):
    return re.search(pattern, (ROOT / path).read_text(encoding="utf-8")).group(1)


class MinimumRustVersionTest(unittest.TestCase):
    def setUp(self):
        self.version = stated("Cargo.toml", r'rust-version = "([\d.]+)"')

    def test_every_place_states_the_same_version(self):
        self.assertEqual(self.version, stated("jni/Cargo.toml", r'rust-version = "([\d.]+)"'))
        self.assertEqual(self.version, stated("README.md", r"minimum supported Rust version is (\d+\.\d+)"))
        self.assertEqual(self.version, stated("src/lib.rs", r"Rust \*\*([\d.]+)\*\*"))

    def test_make_msrv_checks_both_lockfiles_with_it(self):
        lines = subprocess.run(
            ["make", "-n", "msrv"], cwd=ROOT, check=True, capture_output=True, text=True
        ).stdout.splitlines()
        checks = [line for line in lines if f"+{self.version} check" in line and "--locked" in line]
        self.assertEqual(2, len(checks), lines)
        self.assertIn("--manifest-path jni/Cargo.toml", checks[1])


if __name__ == "__main__":
    unittest.main()
