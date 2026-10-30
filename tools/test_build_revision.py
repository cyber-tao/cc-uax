#!/usr/bin/env python3
"""Verify Cargo's incremental revision tracking against isolated Git repositories."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
BUILD_SCRIPT = ROOT / "crates/cc-uax-cli/build.rs"


@unittest.skipUnless(shutil.which("cargo") and shutil.which("git"), "Cargo and Git are required")
class BuildRevisionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="cc-uax revision ")
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.repo = self.base / "repository"
        self.repo.mkdir()
        self.env = os.environ.copy()
        for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "CARGO_TARGET_DIR"):
            self.env.pop(key, None)
        self.env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                        CARGO_TARGET_DIR=str(self.base / "target"), CARGO_TERM_COLOR="never")
        self.run_command(["git", "init", "-b", "revision-test"])
        for key, value in (("user.name", "Revision test"), ("user.email", "revision@example.invalid"),
                           ("commit.gpgsign", "false"), ("core.autocrlf", "false"),
                           ("core.hooksPath", str(self.base / "empty-hooks"))):
            self.git("config", "--local", key, value)
        (self.repo / "Cargo.toml").write_text(
            '[package]\nname = "revision_fixture"\nversion = "0.0.0"\nedition = "2024"\n',
            encoding="utf-8",
        )
        shutil.copyfile(BUILD_SCRIPT, self.repo / "build.rs")
        (self.repo / "src").mkdir()
        (self.repo / "src/main.rs").write_text(
            'fn main() { println!("{}", env!("CC_UAX_GIT_REVISION")); }\n', encoding="utf-8",
        )
        self.git("add", "Cargo.toml", "build.rs", "src/main.rs")
        self.git("commit", "-m", "Initial revision")

    def run_command(self, command, cwd=None):
        result = subprocess.run(command, cwd=cwd or self.repo, env=self.env,
                                text=True, encoding="utf-8", errors="replace",
                                capture_output=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def git(self, *args, cwd=None):
        return self.run_command(["git", *args], cwd=cwd).stdout.strip()

    def build(self, cwd=None):
        result = self.run_command(["cargo", "build", "--offline", "--verbose"], cwd=cwd)
        executable = self.base / "target/debug" / ("revision_fixture.exe" if os.name == "nt" else "revision_fixture")
        revision = self.run_command([str(executable)], cwd=cwd).stdout.strip()
        return revision, result

    def assert_built_revision(self, cwd=None):
        revision, _ = self.build(cwd=cwd)
        self.assertEqual(revision, self.git("rev-parse", "--short=12", "HEAD", cwd=cwd))
        return revision

    def assert_fresh(self, cwd=None):
        _, result = self.build(cwd=cwd)
        self.assertIn("Fresh revision_fixture", result.stderr)
        self.assertNotIn("build-script-build", result.stderr)

    def test_packed_branch_becoming_loose_refreshes_incremental_build(self):
        self.git("pack-refs", "--all", "--prune")
        loose = self.repo / ".git/refs/heads/revision-test"
        self.assertFalse(loose.exists())
        packed_revision = self.assert_built_revision()
        self.assert_fresh()

        self.git("commit", "--allow-empty", "-m", "Create loose branch ref")
        self.assertTrue(loose.is_file())
        self.assertNotEqual(self.assert_built_revision(), packed_revision)
        self.assert_fresh()

    def test_loose_updates_packing_and_detached_head_remain_current(self):
        first_revision = self.assert_built_revision()
        self.git("commit", "--allow-empty", "-m", "Update existing loose ref")
        branch_revision = self.assert_built_revision()
        self.assertNotEqual(branch_revision, first_revision)

        self.git("pack-refs", "--all", "--prune")
        self.assertFalse((self.repo / ".git/refs/heads/revision-test").exists())
        self.assertEqual(self.assert_built_revision(), branch_revision)
        self.assert_fresh()

        self.git("checkout", "--detach", first_revision)
        self.assertEqual(self.assert_built_revision(), first_revision)
        self.git("commit", "--allow-empty", "-m", "Update detached HEAD")
        self.assertNotEqual(self.assert_built_revision(), first_revision)
        self.assert_fresh()
        self.git("checkout", "revision-test")
        self.assertEqual(self.assert_built_revision(), branch_revision)

    def test_linked_worktree_uses_shared_branch_ref(self):
        linked = self.base / "linked checkout"
        self.git("worktree", "add", "-b", "linked-revision", str(linked), "HEAD")
        self.git("pack-refs", "--all", "--prune")
        loose = self.repo / ".git/refs/heads/linked-revision"
        self.assertFalse(loose.exists())
        packed_revision = self.assert_built_revision(cwd=linked)
        self.assert_fresh(cwd=linked)

        self.git("commit", "--allow-empty", "-m", "Update shared worktree ref", cwd=linked)
        self.assertTrue(loose.is_file())
        self.assertNotEqual(self.assert_built_revision(cwd=linked), packed_revision)
        self.assert_fresh(cwd=linked)


if __name__ == "__main__":
    unittest.main()
