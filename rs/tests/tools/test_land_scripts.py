"""land.sh and bump_frostwire.sh against throwaway git repositories: a bare origin, a Telluride
clone with a worker worktree, and a FrostWire clone with the telluride submodule."""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[2] / "tools"
ENV = {
    **os.environ,
    "GIT_AUTHOR_NAME": "t",
    "GIT_AUTHOR_EMAIL": "t@example.com",
    "GIT_COMMITTER_NAME": "t",
    "GIT_COMMITTER_EMAIL": "t@example.com",
    "GIT_CONFIG_COUNT": "1",
    "GIT_CONFIG_KEY_0": "protocol.file.allow",
    "GIT_CONFIG_VALUE_0": "always",
    "GIT_EDITOR": "true",
}


def run(cwd, *cmd, check=True, **extra):
    r = subprocess.run(
        cmd, cwd=cwd, env={**ENV, **extra}, capture_output=True, text=True
    )
    if check and r.returncode != 0:
        raise AssertionError(f"{cmd} failed in {cwd}:\n{r.stdout}\n{r.stderr}")
    return r


def git(cwd, *args, **kw):
    return run(cwd, "git", *args, **kw)


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


class Repos(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.origin = self.tmp / "origin.git"
        git(self.tmp, "init", "-q", "--bare", "-b", "master", str(self.origin))
        self.tl = self.tmp / "tl"
        git(self.tmp, "clone", "-q", str(self.origin), str(self.tl))
        git(self.tl, "checkout", "-q", "-B", "master")
        (self.tl / "rs" / "tools").mkdir(parents=True, exist_ok=True)
        for name in ("land.sh", "bump_frostwire.sh"):
            shutil.copy(TOOLS / name, self.tl / "rs" / "tools" / name)
        write(
            self.tl / "rs" / "tools" / "gates.sh",
            "#!/usr/bin/env bash\n[ ! -f GATES_FAIL ] || { echo gates failed; exit 1; }\n",
        )
        os.chmod(self.tl / "rs" / "tools" / "gates.sh", 0o755)
        write(self.tl / "rs" / "PORTED.tsv", "alpha\tyt_dlp/alpha.py\tc1\td\tn\n")
        write(self.tl / "rs" / "src" / "lib.rs", "// base\n")
        git(self.tl, "add", "-A")
        git(self.tl, "commit", "-q", "-m", "base")
        git(self.tl, "push", "-q", "origin", "master")

    def worker(self, name="trs-x"):
        wt = self.tmp / ("wt-" + name)
        git(self.tl, "worktree", "add", "-q", str(wt), "-b", name)
        return wt

    def commit(self, repo, message, **files):
        for key, text in files.items():
            rel = key.replace("__", "/")
            if rel.endswith("_rs"):
                rel = rel[:-3] + ".rs"
            elif rel.endswith("_tsv"):
                rel = rel[:-4] + ".tsv"
            write(repo / rel, text)
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "-m", message)

    def land(self, *args, **kw):
        return run(self.tl, str(self.tl / "rs" / "tools" / "land.sh"), *args, **kw)

    def head(self, repo, ref="HEAD"):
        return git(repo, "rev-parse", ref).stdout.strip()


class LandTest(Repos):
    def test_a_clean_branch_is_fast_forwarded_and_not_pushed_by_default(self):
        wt = self.worker()
        self.commit(wt, "feature", rs__src__a_rs="// a\n")
        r = self.land("trs-x")
        self.assertIn("not pushed", r.stdout)
        self.assertEqual(self.head(self.tl, "master"), self.head(wt, "trs-x"))
        self.assertNotEqual(self.head(self.tl, "master"), self.head(self.origin, "master"))

    def test_push_publishes_master(self):
        wt = self.worker()
        self.commit(wt, "feature", rs__src__a_rs="// a\n")
        self.land("trs-x", "--push")
        self.assertEqual(self.head(self.tl, "master"), self.head(self.origin, "master"))

    def test_a_branch_behind_master_is_rebased_first(self):
        wt = self.worker()
        self.commit(wt, "feature", rs__src__a_rs="// a\n")
        self.commit(self.tl, "master moves", rs__src__b_rs="// b\n")
        git(self.tl, "push", "-q", "origin", "master")
        self.land("trs-x")
        log = git(self.tl, "log", "--format=%s", "-3", "master").stdout.split("\n")
        self.assertEqual(log[:2], ["feature", "master moves"])

    def test_failing_gates_stop_the_merge(self):
        wt = self.worker()
        self.commit(wt, "breaks", rs__GATES_FAIL="x")
        before = self.head(self.tl, "master")
        r = self.land("trs-x", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("gates failed", r.stderr)
        self.assertEqual(self.head(self.tl, "master"), before)

    def test_additive_conflicts_stop_without_union_and_land_with_it(self):
        wt = self.worker()
        self.commit(wt, "worker row", rs__PORTED_tsv="alpha\tyt_dlp/alpha.py\tc1\td\tn\nbeta\tb\tc\td\tn\n")
        self.commit(self.tl, "master row", rs__PORTED_tsv="alpha\tyt_dlp/alpha.py\tc1\td\tn\ngamma\tg\tc\td\tn\n")
        git(self.tl, "push", "-q", "origin", "master")
        r = self.land("trs-x", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("--union", r.stderr)
        self.assertEqual(git(wt, "status", "--porcelain").stdout, "", "the rebase was aborted")
        self.land("trs-x", "--union")
        ledger = (self.tl / "rs" / "PORTED.tsv").read_text()
        self.assertIn("beta\t", ledger)
        self.assertIn("gamma\t", ledger)
        self.assertNotIn("<<<<<<<", ledger)

    def test_duplicate_ledger_rows_after_a_union_are_refused(self):
        wt = self.worker()
        self.commit(wt, "worker beta", rs__PORTED_tsv="alpha\tyt_dlp/alpha.py\tc1\td\tn\nbeta\tfrom worker\tc\td\tn\n")
        self.commit(self.tl, "master beta", rs__PORTED_tsv="alpha\tyt_dlp/alpha.py\tc1\td\tn\nbeta\tfrom master\tc\td\tn\n")
        git(self.tl, "push", "-q", "origin", "master")
        before = self.head(self.tl, "master")
        r = self.land("trs-x", "--union", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("duplicate ledger rows", r.stderr)
        self.assertIn("beta", r.stderr)
        self.assertEqual(self.head(self.tl, "master"), before)

    def test_a_conflict_in_code_is_never_resolved_for_you(self):
        wt = self.worker()
        self.commit(wt, "worker edit", rs__src__lib_rs="// worker\n")
        self.commit(self.tl, "master edit", rs__src__lib_rs="// master\n")
        git(self.tl, "push", "-q", "origin", "master")
        r = self.land("trs-x", "--union", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("not additive", r.stderr)
        self.assertEqual(git(wt, "status", "--porcelain").stdout, "")
        self.assertEqual((wt / "rs" / "src" / "lib.rs").read_text(), "// worker\n")

    def test_it_refuses_tracked_changes_unknown_branches_and_master(self):
        write(self.tl / "rs" / "src" / "lib.rs", "// dirty\n")
        self.assertIn("tracked changes", self.land("trs-x", check=False).stderr)
        git(self.tl, "checkout", "--", "rs/src/lib.rs")
        self.assertIn("no local branch", self.land("nope", check=False).stderr)
        self.assertIn("master is where", self.land("master", check=False).stderr)


class BumpTest(Repos):
    def setUp(self):
        super().setUp()
        self.fw = self.tmp / "fw"
        git(self.tmp, "init", "-q", "-b", "master", str(self.fw))
        git(self.fw, "submodule", "add", "-q", str(self.origin), "telluride")
        write(self.fw / "README.md", "frostwire\n")
        git(self.fw, "add", "-A")
        git(self.fw, "commit", "-q", "-m", "fw base")
        write(self.fw / "blog-draft.md", "a user's untracked draft\n")
        self.new = None

    def telluride_moves(self):
        self.commit(self.tl, "Telluride fix: say why", rs__src__fix_rs="// fix\n")
        git(self.tl, "push", "-q", "origin", "master")
        self.new = self.head(self.tl)

    def bump(self, *args, **kw):
        return run(
            self.tl,
            str(self.tl / "rs" / "tools" / "bump_frostwire.sh"),
            *args,
            FROSTWIRE_DIR=str(self.fw),
            **kw,
        )

    def test_it_commits_only_the_pointer_and_leaves_untracked_files_alone(self):
        self.telluride_moves()
        r = self.bump("--commit", "--trailer", "Co-Authored-By: Someone <s@example.com>")
        self.assertIn("committed", r.stdout)
        files = git(self.fw, "show", "--name-only", "--format=", "HEAD").stdout.split()
        self.assertEqual(files, ["telluride"])
        message = git(self.fw, "log", "-1", "--format=%B").stdout
        self.assertIn("[telluride] Bump the submodule: Telluride fix: say why", message)
        self.assertTrue(message.strip().endswith("Co-Authored-By: Someone <s@example.com>"))
        self.assertEqual(git(self.fw, "ls-tree", "HEAD", "telluride").stdout.split()[2], self.new)
        self.assertEqual(
            git(self.fw, "status", "--porcelain").stdout.strip(), "?? blog-draft.md"
        )

    def test_without_commit_it_only_stages_the_pointer(self):
        self.telluride_moves()
        r = self.bump()
        self.assertIn("staged telluride", r.stdout)
        self.assertEqual(git(self.fw, "diff", "--cached", "--name-only").stdout.split(), ["telluride"])

    def test_a_commit_that_is_not_on_origin_is_refused(self):
        self.commit(self.tl, "local only", rs__src__x_rs="// x\n")
        r = self.bump("--ref", "master", "--commit", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("not on origin/master", r.stderr)
        self.assertEqual(git(self.fw, "log", "--format=%s").stdout.strip().split("\n")[0], "fw base")

    def test_other_staged_changes_stop_it_before_anything_is_committed(self):
        self.telluride_moves()
        write(self.fw / "README.md", "edited\n")
        git(self.fw, "add", "README.md")
        r = self.bump("--commit", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("staged changes", r.stderr)
        self.assertEqual(git(self.fw, "log", "--format=%s").stdout.strip().split("\n")[0], "fw base")

    def test_already_at_the_commit_is_not_an_error(self):
        self.telluride_moves()
        self.bump("--commit")
        r = self.bump("--commit")
        self.assertIn("already points at", r.stdout)

    def test_it_checks_urls_with_the_built_binary(self):
        self.telluride_moves()
        # a stand-in binary: prints the banner and, for -m, a tiny JSON answer
        if os.uname().sysname == "Darwin":
            name = "telluride_macos." + ("arm64" if os.uname().machine == "arm64" else "x86_64")
        else:
            name = "telluride_linux." + ("arm64" if os.uname().machine == "aarch64" else "x86_64")
        fake = self.fw / "telluride" / name
        write(
            fake,
            '#!/bin/sh\necho "Telluride Cloud Video Downloader. Build 49"\n'
            '[ "$1" = "-m" ] && echo \'{"extractor":"Fake","formats":[{"protocol":"https"}]}\'\nexit 0\n',
        )
        os.chmod(fake, 0o755)
        gradlew = self.fw / "desktop" / "gradlew"
        write(gradlew, "#!/bin/sh\nexit 0\n")
        os.chmod(gradlew, 0o755)
        r = self.bump("--build", "--check", "https://example.test/v")
        self.assertIn("Build 49", r.stdout)
        self.assertIn("ok    https://example.test/v: Fake, 1 formats (https)", r.stdout)


if __name__ == "__main__":
    unittest.main()
