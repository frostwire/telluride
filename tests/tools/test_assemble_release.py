"""tools/assemble_release.py: one archive per platform holding a plain `telluride`, signed copies
win, missing files fail, checksums match, archives are reproducible and keep the exec bit."""

import hashlib
import importlib.util
import tarfile
import tempfile
import unittest
import zipfile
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


def members(path: Path):
    """{name: (bytes, permission bits)} of every entry of a release archive."""
    if path.name.endswith(".tar.gz"):
        with tarfile.open(path) as t:
            return {m.name: (t.extractfile(m).read(), m.mode & 0o777) for m in t.getmembers()}
    with zipfile.ZipFile(path) as z:
        return {i.filename: (z.read(i), (i.external_attr >> 16) & 0o777) for i in z.infolist()}


class AssembleTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.art = self.root / "art"
        self.out = self.root / "out"
        for platform, exe in ar.PLATFORMS.items():
            put(self.art, f"telluride_{platform}", exe, b"unsigned-" + platform.encode())
        put(self.art, ar.ANDROID, ar.ANDROID, b"jni")

    def tearDown(self):
        self.tmp.cleanup()

    def test_the_release_assets_are_archives_named_by_platform(self):
        self.assertEqual(
            ar.EXPECTED,
            [
                "telluride_linux.x86_64.tar.gz",
                "telluride_linux.arm64.tar.gz",
                "telluride_macos.arm64.zip",
                "telluride_macos.x86_64.zip",
                "telluride_windows.x86_64.zip",
                "libtelluride-android.zip",
            ],
        )

    def test_each_archive_holds_only_the_plain_executable_with_the_exec_bit(self):
        self.assertEqual(ar.assemble(self.art, self.out, []), [])
        for platform, exe in ar.PLATFORMS.items():
            got = members(self.out / ar.archive_name(platform))
            self.assertEqual(list(got), [exe], platform)
            self.assertEqual(got[exe], (b"unsigned-" + platform.encode(), 0o755), platform)
        self.assertEqual((self.out / ar.ANDROID).read_bytes(), b"jni")

    def test_archives_are_reproducible(self):
        ar.assemble(self.art, self.out, [])
        again = self.root / "again"
        ar.assemble(self.art, again, [])
        self.assertEqual((again / "SHA256SUMS.txt").read_text(), (self.out / "SHA256SUMS.txt").read_text())

    def test_all_unsigned_passes_and_is_flagged(self):
        self.assertEqual(ar.assemble(self.art, self.out, []), [])
        notes = (self.out / "release-notes.md").read_text()
        self.assertIn("telluride_windows.x86_64.zip: UNSIGNED", notes)
        self.assertIn("telluride_macos.arm64.zip: UNSIGNED", notes)
        self.assertNotIn("linux", notes)

    def test_signed_copy_wins(self):
        put(self.art, "signed-telluride_windows.x86_64", "telluride.exe", b"signed")
        self.assertEqual(ar.assemble(self.art, self.out, ["telluride_windows.x86_64.zip"]), [])
        self.assertEqual(members(self.out / "telluride_windows.x86_64.zip")["telluride.exe"][0], b"signed")
        self.assertIn("telluride_windows.x86_64.zip: signed", (self.out / "release-notes.md").read_text())

    def test_require_signed_fails_without_signed_copy(self):
        problems = ar.assemble(self.art, self.out, ["telluride_macos.arm64.zip"])
        self.assertEqual(len(problems), 1)
        self.assertIn("telluride_macos.arm64.zip", problems[0])

    def test_require_signed_rejects_a_name_that_is_not_a_signable_asset(self):
        problems = ar.assemble(self.art, self.out, ["telluride_macos.arm64"])
        self.assertEqual(len(problems), 1)
        self.assertIn("not a signable release asset", problems[0])

    def test_missing_executable_fails(self):
        (self.art / "telluride_windows.x86_64" / "telluride.exe").unlink()
        problems = ar.assemble(self.art, self.out, [])
        self.assertEqual(problems, ["missing telluride.exe of windows.x86_64 (artifact telluride_windows.x86_64)"])

    def test_missing_android_zip_fails(self):
        (self.art / ar.ANDROID / ar.ANDROID).unlink()
        self.assertEqual(ar.assemble(self.art, self.out, []), [f"missing asset {ar.ANDROID}"])

    def test_checksums_match_files(self):
        ar.assemble(self.art, self.out, [])
        for line in (self.out / "SHA256SUMS.txt").read_text().splitlines():
            digest, name = line.split("  ")
            self.assertEqual(hashlib.sha256((self.out / name).read_bytes()).hexdigest(), digest)
        self.assertEqual(len((self.out / "SHA256SUMS.txt").read_text().splitlines()), len(ar.EXPECTED))


if __name__ == "__main__":
    unittest.main()
