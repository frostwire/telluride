"""Keep dependency examples current and build the manual in the gates."""
import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class DocumentationTest(unittest.TestCase):
    def test_dependency_versions_match_cargo_major(self):
        manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
        major = re.search(r'^version\s*=\s*"(\d+)\.', manifest, re.MULTILINE).group(1)
        dependency = r'telluride-rs\s*=\s*(?:\{[^}]*?\bversion\s*=\s*)?"([^"]*)"'
        for path in ("README.md", "src/lib.rs"):
            with self.subTest(path=path):
                versions = re.findall(dependency, (ROOT / path).read_text(encoding="utf-8"))
                self.assertTrue(versions, "missing telluride-rs dependency example")
                for version in versions:
                    self.assertEqual(major, version)

    def test_gates_build_docs_with_warnings_as_errors(self):
        commands = subprocess.check_output(["make", "-n", "gates"], cwd=ROOT, text=True)
        self.assertRegex(commands, r'RUSTDOCFLAGS="-D warnings" .*\bcargo doc\b')


if __name__ == "__main__":
    unittest.main()
