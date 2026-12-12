#!/usr/bin/env python3
"""Exercise release checks without running or uploading any archive."""

import io
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile

import verify_release


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.files = [
            "LICENSE", "skills/cc-uax/SKILL.md", "skills/cc-uax/agents/openai.yaml",
            "skills/cc-uax/references/report-contract.md", "skills/cc-uax/future/asset",
        ]
        for name in self.files:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode())

    def make_archive(self, target, omit=None, changed=None):
        windows = "windows" in target
        name = "cc-uax.exe" if windows else "cc-uax"
        binary = self.root / "target" / target / "release" / name
        binary.parent.mkdir(parents=True, exist_ok=True)
        binary.write_bytes(b"binary")
        prefix = "cc-uax-%s-1.0" % target
        path = self.root / (prefix + (".zip" if windows else ".tar.gz"))
        files = {p: (self.root / p).read_bytes() for p in self.files if p != omit}
        files[name] = binary.read_bytes()
        if changed:
            files[changed] = b"wrong"
        if windows:
            with zipfile.ZipFile(path, "w") as archive:
                for item, data in files.items():
                    archive.writestr(prefix + "/" + item, data)
        else:
            with tarfile.open(path, "w:gz") as archive:
                for item, data in files.items():
                    info = tarfile.TarInfo(prefix + "/" + item)
                    info.size = len(data)
                    info.mode = 0o755 if item == name else 0o644
                    archive.addfile(info, io.BytesIO(data))
        return path, binary

    def test_full_tree_and_exact_contents(self):
        for target in ("x86_64-pc-windows-msvc", "aarch64-apple-darwin"):
            with self.subTest(target=target):
                path, binary = self.make_archive(target)
                self.assertEqual(verify_release.check_archive(path, target, "1.0", self.root), binary)
                with self.assertRaisesRegex(ValueError, "wrong archive name"):
                    verify_release.check_archive(path, target, "1.1", self.root)
                for name in self.files:
                    self.make_archive(target, omit=name)
                    with self.assertRaisesRegex(ValueError, "missing archive"):
                        verify_release.check_archive(path, target, "1.0", self.root)
                self.make_archive(target, changed=binary.name)
                with self.assertRaisesRegex(ValueError, "changed archive"):
                    verify_release.check_archive(path, target, "1.0", self.root)

    @mock.patch("subprocess.check_output")
    def test_build_identity_matches_version_and_revision(self, output):
        contract = self.root / "skills/cc-uax/references/report-contract.md"
        contract.write_text("asset schema 1, project schema 2, index schema 3", encoding="utf-8")
        output.return_value = "cc-uax 1.0 (rev abcdef123456; asset schema 1, project schema 2, index schema 3)\n"
        verify_release.check_build(Path("bin"), "1.0", "abcdef1234567890", self.root)
        for version, revision in (("1.1", "abcdef123456"), ("1.0", "abcdef123457")):
            with self.assertRaisesRegex(ValueError, "wrong build identity"):
                verify_release.check_build(Path("bin"), version, revision, self.root)
        output.return_value = output.return_value.replace("index schema 3", "index schema 4")
        with self.assertRaisesRegex(ValueError, "wrong build identity"):
            verify_release.check_build(Path("bin"), "1.0", "abcdef1234567890", self.root)


if __name__ == "__main__":
    unittest.main()
