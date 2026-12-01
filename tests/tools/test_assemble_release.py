"""tools/assemble_release.py: signed copies win, missing assets fail, checksums match."""

import hashlib
import importlib.util
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "assemble_release", Path(__file__).resolve().parents[2] / "tools" / "assemble_release.py"
)
ar = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ar)


def put(root, folder, name, data):
    d = root / folder
    d.mkdir(parents=True, exist_ok=True)
    (d / name).write_bytes(data)


class AssembleTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.art = self.root / "art"
        self.out = self.root / "out"
        for n in ar.EXPECTED:
            put(self.art, n, n, b"unsigned-" + n.encode())

    def tearDown(self):
        self.tmp.cleanup()

    def test_all_unsigned_passes_and_is_flagged(self):
        self.assertEqual(ar.assemble(self.art, self.out, []), [])
        notes = (self.out / "release-notes.md").read_text()
        self.assertIn("telluride.exe: UNSIGNED", notes)

    def test_signed_copy_wins(self):
        put(self.art, "signed-telluride.exe", "telluride.exe", b"signed")
        self.assertEqual(ar.assemble(self.art, self.out, ["telluride.exe"]), [])
        self.assertEqual((self.out / "telluride.exe").read_bytes(), b"signed")
        self.assertIn("telluride.exe: signed in CI", (self.out / "release-notes.md").read_text())

    def test_require_signed_fails_without_signed_copy(self):
        problems = ar.assemble(self.art, self.out, ["telluride_macos.arm64"])
        self.assertEqual(len(problems), 1)
        self.assertIn("telluride_macos.arm64", problems[0])

    def test_missing_asset_fails(self):
        (self.art / "telluride.exe" / "telluride.exe").unlink()
        problems = ar.assemble(self.art, self.out, [])
        self.assertEqual(problems, ["missing asset telluride.exe"])

    def test_checksums_match_files(self):
        ar.assemble(self.art, self.out, [])
        for line in (self.out / "SHA256SUMS.txt").read_text().splitlines():
            digest, name = line.split("  ")
            self.assertEqual(hashlib.sha256((self.out / name).read_bytes()).hexdigest(), digest)
        self.assertEqual(len((self.out / "SHA256SUMS.txt").read_text().splitlines()), len(ar.EXPECTED))


if __name__ == "__main__":
    unittest.main()
