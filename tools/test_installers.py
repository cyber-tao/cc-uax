#!/usr/bin/env python3
"""Exercise installers in disposable homes with offline release/build fixtures."""

import hashlib
import io
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tarfile
import tempfile
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[1]
VERSION = "9.9.9"
AGENTS = (".claude", ".codex", ".agents")


def bash_executable():
    if os.name == "nt":
        git = shutil.which("git")
        if git:
            candidate = Path(git).resolve().parents[1] / "bin/bash.exe"
            if candidate.is_file():
                return str(candidate)
        return None
    return shutil.which("bash")


def write(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="\n") as handle:
        handle.write(content)


def directory_link(link, target):
    if os.name == "nt":
        env = os.environ.copy()
        env.update(TEST_LINK=str(link), TEST_LINK_TARGET=str(target))
        subprocess.run(["powershell", "-NoProfile", "-Command",
                        "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_LINK_TARGET | Out-Null"],
                       env=env, check=True, capture_output=True)
    else:
        link.symlink_to(target, target_is_directory=True)


class InstallerFixture(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="cc-uax installers ")
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.home = self.base / "home"
        self.repo = self.base / "checkout"
        self.dest = self.base / "destination"
        self.other = self.base / "other channel"
        self.target = self.base / "build"
        self.artifacts = self.base / "artifacts"
        for directory in (self.home, self.repo, self.dest, self.other, self.target, self.artifacts):
            directory.mkdir(parents=True)
        write(self.repo / "Cargo.toml", "[workspace]\n")
        write(self.repo / "crates/cc-uax-cli/Cargo.toml", "[package]\nname='cc-uax-cli'\n")
        write(self.repo / "skills/cc-uax/SKILL.md", "new skill")
        write(self.repo / "skills/cc-uax/references/source.md", "supporting asset")
        for agent in AGENTS:
            write(self.home / agent / "skills/cc-uax/SKILL.md", "old skill")
        self.env = os.environ.copy()
        for key in ("UNINSTALL", "KEEP_BOTH", "NO_SKILL", "CARGO_HOME", "PSModulePath"):
            self.env.pop(key, None)
        self.env.update(
            HOME=self.home.as_posix(), USERPROFILE=str(self.home),
            CC_UAX_HOME=str(self.home), INSTALL_DIR=self.dest.as_posix(),
            CC_UAX_DEV_BIN=self.other.as_posix(), CC_UAX_RELEASE_DIR=self.other.as_posix(),
            CARGO_TARGET_DIR=self.target.as_posix(), REPLACE_OTHER="1", VERSION=VERSION,
            ARTIFACTS=self.artifacts.as_posix(), FAULT="", PYTHONDONTWRITEBYTECODE="1",
        )

    def set_binaries(self, name, executable=None):
        self.name = name
        executable = executable or b"#!/bin/sh\nprintf 'cc-uax 0.0.1\\n'\n"
        self.old_destination = executable + b"\n# old destination\n"
        self.old_other = executable + b"\n# old other\n"
        (self.dest / name).write_bytes(self.old_destination)
        (self.other / name).write_bytes(self.old_other)
        (self.dest / name).chmod(0o755)
        (self.other / name).chmod(0o755)

    def mark_other(self, dev):
        channel = "release" if dev else "dev"
        digest = hashlib.sha256(self.old_other).hexdigest()
        marker = self.other / (self.name + ".cc-uax-owner")
        added_path = " path " + self.other.as_posix() if dev and os.name == "nt" else ""
        write(marker, "%s %s%s" % (channel, digest, added_path))

    def assert_restored(self):
        self.assertEqual((self.dest / self.name).read_bytes(), self.old_destination)
        self.assertEqual((self.other / self.name).read_bytes(), self.old_other)
        for directory in (self.dest, self.other):
            command = [str(directory / self.name), "--version"]
            if self.name != "cc-uax.exe":
                command.insert(0, bash_executable())
            env = self.env.copy()
            env["FAULT"] = ""
            result = subprocess.run(command, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertRegex(result.stdout, r"^cc-uax ")
        for agent in AGENTS:
            self.assertEqual((self.home / agent / "skills/cc-uax/SKILL.md").read_text(), "old skill")
        self.assertEqual(list(self.base.rglob("*.cc-uax-backup-*")), [])
        self.assertFalse((self.dest / (self.name + ".cc-uax-owner")).exists())
        self.assertFalse(list(self.home.rglob("*.cc-uax-owner")))

    def assert_installed(self, no_skill=False):
        self.assertNotEqual((self.dest / self.name).read_bytes(), self.old_destination)
        self.assertFalse((self.other / self.name).exists())
        for agent in AGENTS:
            skill = self.home / agent / "skills/cc-uax"
            self.assertEqual((skill / "SKILL.md").read_text(), "old skill" if no_skill else "new skill")
            if not no_skill:
                self.assertEqual((skill / "references/source.md").read_text(), "supporting asset")
        self.assertEqual(list(self.base.rglob("*.cc-uax-backup-*")), [])

    def run_channel(self, dev, **kwargs):
        self.env.update(
            CC_UAX_RELEASE_DIR=self.dest.as_posix(),
            CC_UAX_DEV_BIN=self.other.as_posix(),
            INSTALL_DIR=(self.other if dev else self.dest).as_posix(),
            REPLACE_OTHER="0",
            KEEP_BOTH="1",
        )
        result = self.run_installer(dev=dev, **kwargs)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def check_shared_skills(self, first_dev):
        self.run_channel(first_dev)
        self.run_channel(not first_dev)
        self.run_channel(first_dev, uninstall=True)
        self.assertFalse(((self.other if first_dev else self.dest) / self.name).exists())
        self.assertTrue(((self.dest if first_dev else self.other) / self.name).is_file())
        for agent in AGENTS:
            skill = self.home / agent / "skills/cc-uax"
            self.assertTrue((skill / "SKILL.md").is_file())
            self.assertEqual(skill.samefile(self.repo / "skills/cc-uax"), not first_dev)
        self.run_channel(not first_dev, uninstall=True)
        for agent in AGENTS:
            self.assertFalse((self.home / agent / "skills/cc-uax").exists())
        self.assertTrue((self.repo / "skills/cc-uax/SKILL.md").is_file())


@unittest.skipUnless(bash_executable(), "Bash is unavailable")
class BashInstallers(InstallerFixture):
    def setUp(self):
        super().setUp()
        self.bash = bash_executable()
        self.set_binaries("cc-uax")
        self.mocks = self.base / "commands"
        self.mocks.mkdir()
        self.env["MOCK_DIR"] = self.mocks.as_posix()
        self.env["CC_UAX_HOME"] = self.home.as_posix()
        self.env["MSYS"] = "winsymlinks:nativestrict"
        candidate = """#!/usr/bin/env bash
if [ "$FAULT" = self ]; then exit 41; fi
if [ "$FAULT" = installed ] && [ "$(dirname "$0")" = "$INSTALL_DIR" ]; then exit 42; fi
printf 'cc-uax 9.9.9\\n'
"""
        write(self.target / "release/cc-uax", candidate)
        (self.target / "release/cc-uax").chmod(0o755)
        stage = f"cc-uax-x86_64-unknown-linux-gnu-{VERSION}"
        archive = self.artifacts / f"{stage}.tar.gz"
        with tarfile.open(archive, "w:gz") as stream:
            for name, data in {
                "cc-uax": candidate, "LICENSE": "test license",
                "skills/cc-uax/SKILL.md": "new skill",
                "skills/cc-uax/references/source.md": "supporting asset",
            }.items():
                info = tarfile.TarInfo(f"{stage}/{name}")
                payload = data.encode()
                info.size = len(payload)
                info.mode = 0o755 if name == "cc-uax" else 0o644
                stream.addfile(info, io.BytesIO(payload))
        write(self.artifacts / "SHA256SUMS", f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n")
        mocks = {
            "uname": '''if [ "$TEST_DEV" = 1 ]; then exec /usr/bin/uname "$@"; fi
if [ "$1" = -s ]; then printf Linux; else printf x86_64; fi''',
            "cargo": '[ "$FAULT" != build ] || exit 43\nexit 0',
            "curl": '''[ "$FAULT" != network ] || exit 44
out=""
while [ "$#" -gt 0 ]; do
    if [ "$1" = -o ]; then out="$2"; shift 2; else url="$1"; shift; fi
done
/usr/bin/cp "$ARTIFACTS/${url##*/}" "$out"''',
            "install": '[ "$FAULT" != copy ] || { printf "injected binary copy failure\\n" >&2; exit 45; }\nexec /usr/bin/install "$@"',
            "cp": '''if [ "$FAULT" = copy ] && [ "${*: -1}" = "$INSTALL_DIR/cc-uax" ]; then printf 'injected binary copy failure\\n' >&2; exit 45; fi
if [ "$FAULT" = skill ] && [[ "${*: -1}" == *".codex/skills/cc-uax/" ]]; then printf 'injected skill copy failure\\n' >&2; exit 46; fi
exec /usr/bin/cp "$@"''',
            "ln": '''if [ "$FAULT" = skill ] && [[ "${*: -1}" == *".codex/skills/cc-uax" ]]; then exit 47; fi
exec /usr/bin/ln "$@"''',
            "mv": '''if [ "$FAULT" = cleanup ] && [ "$1" = "$CC_UAX_DEV_BIN/cc-uax" ]; then printf 'injected old binary removal failure\\n' >&2; exit 48; fi
if [ "$FAULT" = signal ] && [ "$1" = "$INSTALL_DIR/cc-uax" ]; then
    /usr/bin/mv "$@" || exit
    printf 'injected TERM after rename\\n' >&2
    kill -TERM "$PPID"
    exit 0
fi
exec /usr/bin/mv "$@"''',
            "powershell.exe": '''if [ "$FAULT" = skill ] && [[ "$*" == *New-Item* ]] && [[ "$*" == *.codex* ]]; then printf 'injected skill link failure\\n' >&2; exit 47; fi
exec "$TEST_POWERSHELL_EXE" "$@"''',
        }
        for name, body in mocks.items():
            write(self.mocks / name, "#!/usr/bin/env bash\n" + body + "\n")
            (self.mocks / name).chmod(0o755)
        for name in ("install.sh", "dev-install.sh"):
            shutil.copyfile(ROOT / name, self.repo / name)

    def run_installer(self, dev=False, fault="", no_skill=False, uninstall=False, piped=False):
        self.env.update(FAULT=fault, NO_SKILL="1" if no_skill else "0", TEST_DEV="1" if dev else "0")
        if fault == "checksum":
            write(self.artifacts / "SHA256SUMS", "0" * 64 + "  " + next(self.artifacts.glob("*.tar.gz")).name + "\n")
        script = self.repo / ("dev-install.sh" if dev else "install.sh")
        self.env["SCRIPT"] = script.as_posix()
        prefix = 'export PATH="$MOCK_DIR:/usr/bin:/bin"; '
        if os.name == "nt":
            self.env["TEST_POWERSHELL_DIR"] = str(Path(shutil.which("powershell")).parent)
            self.env["TEST_POWERSHELL_EXE"] = Path(shutil.which("powershell")).as_posix()
            prefix = '''export PATH="$(/usr/bin/cygpath -u "$MOCK_DIR"):/usr/bin:/bin:$(/usr/bin/cygpath -u "$TEST_POWERSHELL_DIR")";
for name in HOME CC_UAX_HOME INSTALL_DIR CC_UAX_DEV_BIN CC_UAX_RELEASE_DIR CARGO_TARGET_DIR ARTIFACTS; do
    export "$name=$(/usr/bin/cygpath -u "${!name}")"
done; '''
        command = prefix + ('/usr/bin/cat "$SCRIPT" | bash' if piped else 'bash "$SCRIPT"')
        if uninstall:
            command += " uninstall"
        return subprocess.run([self.bash, "--noprofile", "--norc", "-c", command], env=self.env,
                              text=True, encoding="utf-8", errors="replace", capture_output=True, timeout=30)

    def test_failure_restores_both_channels_and_skills(self):
        for dev, faults in ((False, ("network", "checksum", "self", "copy", "skill", "installed", "cleanup")),
                            (True, ("build", "self", "copy", "skill", "installed", "cleanup"))):
            if hasattr(self, "path_file"):
                faults += ("path",)
            else:
                faults += ("signal",)
            for fault in faults:
                with self.subTest(dev=dev, fault=fault):
                    # Each case gets a fresh artifact, old installs and temp HOME.
                    fixture = type(self)(methodName="runTest")
                    fixture.setUp()
                    try:
                        fixture.mark_other(dev)
                        result = fixture.run_installer(dev=dev, fault=fault)
                        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                        expected = {"network": "download", "checksum": "checksum mismatch", "build": "build",
                                    "self": "self-check failed", "installed": "self-check failed",
                                    "copy": "injected binary copy failure", "skill": "skill",
                                    "cleanup": "injected old binary removal failure", "path": "injected PATH failure",
                                    "signal": "injected TERM after rename"}[fault]
                        self.assertIn(expected, result.stdout + result.stderr)
                        fixture.assert_restored()
                    finally:
                        fixture.doCleanups()

    def test_success_and_no_skill_and_pipeline(self):
        for dev, no_skill, piped in ((False, False, False), (True, False, False),
                                    (False, True, True), (True, True, False)):
            with self.subTest(dev=dev, no_skill=no_skill, piped=piped):
                fixture = type(self)(methodName="runTest")
                fixture.setUp()
                try:
                    fixture.mark_other(dev)
                    result = fixture.run_installer(dev=dev, no_skill=no_skill, piped=piped)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    fixture.assert_installed(no_skill)
                    if hasattr(fixture, "path_file"):
                        expected_path = "unrelated;;other-path" if dev else f"{fixture.dest};{fixture.old_path}"
                        self.assertEqual(fixture.path_file.read_text().replace("\\", "/"), expected_path.replace("\\", "/"))
                finally:
                    fixture.doCleanups()

    def test_dev_uninstall_honors_no_skill(self):
        result = self.run_installer(dev=True, no_skill=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        result = self.run_installer(dev=True, no_skill=True, uninstall=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse((self.dest / self.name).exists())
        for agent in AGENTS:
            self.assertEqual((self.home / agent / "skills/cc-uax/SKILL.md").read_text(), "old skill")

    def test_keep_both_release_then_dev(self):
        self.check_shared_skills(False)

    def test_keep_both_dev_then_release(self):
        self.check_shared_skills(True)

    def test_preserves_unowned_and_modified_files(self):
        self.run_channel(False, uninstall=True)
        self.assertEqual((self.dest / self.name).read_bytes(), self.old_destination)
        self.assertEqual((self.home / ".claude/skills/cc-uax/SKILL.md").read_text(), "old skill")
        self.run_channel(False)
        (self.dest / self.name).write_bytes(b"manual replacement")
        changed = self.home / ".codex/skills/cc-uax/note.txt"
        write(changed, "user note")
        self.run_channel(False, uninstall=True)
        self.assertEqual((self.dest / self.name).read_bytes(), b"manual replacement")
        self.assertEqual(changed.read_text(), "user note")
        self.assertFalse((self.home / ".agents/skills/cc-uax").exists())

    def test_unrelated_marker_conflict_rolls_back(self):
        marker = self.home / ".agents/skills/cc-uax.cc-uax-owner"
        write(marker, "unrelated file")
        result = self.run_installer()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("owner file", result.stdout + result.stderr)
        self.assertEqual(marker.read_text(), "unrelated file")
        marker.unlink()
        self.assert_restored()

    def test_same_install_directory_alias_is_not_removed(self):
        for dev in (False, True):
            for alias in (False, True):
                with self.subTest(dev=dev, alias=alias):
                    fixture = type(self)(methodName="runTest")
                    fixture.setUp()
                    try:
                        directory = fixture.dest
                        if alias:
                            directory = fixture.base / "directory alias"
                            directory_link(directory, fixture.dest)
                        fixture.env["CC_UAX_DEV_BIN"] = directory.as_posix() + "/"
                        fixture.env["CC_UAX_RELEASE_DIR"] = directory.as_posix() + "/"
                        result = fixture.run_installer(dev=dev, no_skill=True)
                        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                        self.assertNotEqual((fixture.dest / fixture.name).read_bytes(), fixture.old_destination)
                        self.assertEqual((fixture.other / fixture.name).read_bytes(), fixture.old_other)
                        self.assertEqual(list(fixture.base.rglob("*.cc-uax-backup-*")), [])
                    finally:
                        fixture.doCleanups()

    def test_skill_link_identity_survives_rollback(self):
        for dev in (False, True):
            with self.subTest(dev=dev):
                fixture = type(self)(methodName="runTest")
                fixture.setUp()
                try:
                    original = fixture.base / "old checkout"
                    write(original / "SKILL.md", "old skill")
                    link = fixture.home / ".claude/skills/cc-uax"
                    shutil.rmtree(link)
                    directory_link(link, original)
                    result = fixture.run_installer(dev=dev, fault="skill")
                    self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                    fixture.assert_restored()
                    if os.name == "nt":
                        self.assertTrue(link.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT)
                        self.assertTrue(link.samefile(original))
                    else:
                        self.assertTrue(link.is_symlink())
                    self.assertEqual((original / "SKILL.md").read_text(), "old skill")
                finally:
                    fixture.doCleanups()


@unittest.skipUnless(os.name == "nt" and shutil.which("powershell"), "Windows PowerShell is unavailable")
class PowerShellInstallers(InstallerFixture):
    @classmethod
    def setUpClass(cls):
        cls.compiler_temp = tempfile.TemporaryDirectory(prefix="cc-uax stub ")
        cls.stub = Path(cls.compiler_temp.name) / "cc-uax.exe"
        source = r'''public class Program {
    public static int Main() {
        string fault = System.Environment.GetEnvironmentVariable("FAULT");
        string path = System.IO.Path.GetDirectoryName(System.Reflection.Assembly.GetExecutingAssembly().Location);
        string dest = System.Environment.GetEnvironmentVariable("INSTALL_DIR");
        if (fault == "self" || (fault == "installed" && System.String.Equals(
            System.IO.Path.GetFullPath(path), System.IO.Path.GetFullPath(dest), System.StringComparison.OrdinalIgnoreCase))) return 41;
        System.Console.WriteLine("cc-uax 9.9.9"); return 0;
    }
}'''
        command = "Add-Type -OutputType ConsoleApplication -OutputAssembly $env:STUB_EXE -TypeDefinition @'\n" + source + "\n'@"
        env = os.environ.copy()
        env["STUB_EXE"] = str(cls.stub)
        result = subprocess.run(["powershell", "-NoProfile", "-Command", command], env=env, capture_output=True, text=True)
        if result.returncode:
            raise RuntimeError(result.stdout + result.stderr)

    @classmethod
    def tearDownClass(cls):
        cls.compiler_temp.cleanup()

    def setUp(self):
        super().setUp()
        self.set_binaries("cc-uax.exe", self.stub.read_bytes())
        (self.target / "release").mkdir()
        shutil.copyfile(self.stub, self.target / "release/cc-uax.exe")
        stage = f"cc-uax-x86_64-pc-windows-msvc-{VERSION}"
        archive = self.artifacts / f"{stage}.zip"
        with zipfile.ZipFile(archive, "w") as stream:
            stream.write(self.stub, f"{stage}/cc-uax.exe")
            for name, text in {"LICENSE": "test license", "skills/cc-uax/SKILL.md": "new skill",
                               "skills/cc-uax/references/source.md": "supporting asset"}.items():
                stream.writestr(f"{stage}/{name}", text)
        write(self.artifacts / "SHA256SUMS", f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n")
        self.path_file = self.base / "user-path.txt"
        self.old_path = f"unrelated;;{self.other};other-path"
        write(self.path_file, self.old_path)
        self.env.update(TEST_USER_PATH=str(self.path_file), PROCESSOR_ARCHITECTURE="AMD64", TEMP=str(self.base),
                        TEST_PROCESS_PATH=str(self.base / "process-path.txt"),
                        TEST_ORIGINAL_PATH=str(self.base / "original-path.txt"))
        # Redirect only the persistent PATH API in disposable script copies;
        # never write the host registry, including during a successful install.
        for name in ("install.ps1", "dev-install.ps1"):
            text = (ROOT / name).read_text(encoding="utf-8")
            text = re.sub(r"\[(?:System\.)?Environment\]::GetEnvironmentVariable\('PATH', 'User'\)", "(Get-TestUserPath)", text)
            text = re.sub(r"\[(?:System\.)?Environment\]::SetEnvironmentVariable\('PATH', (.+), 'User'\)", r"Set-TestUserPath (\1)", text)
            self.assertNotRegex(text, r"Environment\]::SetEnvironmentVariable.*'User'")
            write(self.repo / name, text)
        write(self.base / "run.ps1", r'''
$ErrorActionPreference = 'Stop'
$env:PSModulePath = Join-Path $PSHOME 'Modules'
function Get-TestUserPath { [IO.File]::ReadAllText($env:TEST_USER_PATH) }
function Set-TestUserPath($Value) {
    [IO.File]::WriteAllText($env:TEST_USER_PATH, $Value)
    if ($env:FAULT -eq 'path' -and -not (Test-Path "$env:TEST_USER_PATH.failed")) {
        [IO.File]::WriteAllText("$env:TEST_USER_PATH.failed", 'once')
        throw 'injected PATH failure'
    }
}
function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing) {
    if ($env:FAULT -eq 'network') { throw 'injected network failure' }
    Microsoft.PowerShell.Management\Copy-Item -LiteralPath (Join-Path $env:ARTIFACTS ([IO.Path]::GetFileName($Uri))) -Destination $OutFile
}
function cargo {
    $global:LASTEXITCODE = if ($env:FAULT -eq 'build') { 42 } else { 0 }
}
function Copy-Item {
    [CmdletBinding(SupportsShouldProcess)] param($LiteralPath, $Path, $Destination, [switch]$Force, [switch]$Recurse)
    if ($env:FAULT -eq 'copy' -and $Destination -eq (Join-Path $env:INSTALL_DIR 'cc-uax.exe')) { throw 'injected binary copy failure' }
    if ($env:FAULT -eq 'skill' -and $Destination -like '*\.codex\skills\cc-uax') { throw 'injected skill copy failure' }
    Microsoft.PowerShell.Management\Copy-Item @PSBoundParameters
}
function New-Item {
    [CmdletBinding(SupportsShouldProcess)] param($Path, [Alias('Type')]$ItemType, $Target, [switch]$Force)
    if ($env:FAULT -eq 'skill' -and $ItemType -eq 'Junction' -and $Path -like '*\.codex\skills\cc-uax') { throw 'injected skill link failure' }
    Microsoft.PowerShell.Management\New-Item @PSBoundParameters
}
function Move-Item {
    [CmdletBinding(SupportsShouldProcess)] param($LiteralPath, $Destination)
    if ($env:FAULT -eq 'cleanup' -and $LiteralPath -eq (Join-Path $env:CC_UAX_DEV_BIN 'cc-uax.exe')) { throw 'injected old binary removal failure' }
    Microsoft.PowerShell.Management\Move-Item @PSBoundParameters
}
[IO.File]::WriteAllText($env:TEST_ORIGINAL_PATH, $env:PATH)
try {
    if ($env:TEST_PIPE -eq '1') {
        $ProgressPreference = 'Continue'
        $ErrorActionPreference = 'Continue'
        if ($env:TEST_UNINSTALL -eq '1') { $env:UNINSTALL = '1' }
        Invoke-Expression ([IO.File]::ReadAllText($env:SCRIPT))
        if ($ProgressPreference -ne 'Continue' -or $ErrorActionPreference -ne 'Continue') { throw 'caller preferences changed' }
        Write-Host 'caller continued'
    }
    elseif ($env:TEST_UNINSTALL -eq '1') { & $env:SCRIPT -Uninstall }
    else { & $env:SCRIPT }
} finally { [IO.File]::WriteAllText($env:TEST_PROCESS_PATH, $env:PATH) }
exit $LASTEXITCODE
''')

    def run_installer(self, dev=False, fault="", no_skill=False, uninstall=False, piped=False):
        self.env.update(FAULT=fault, NO_SKILL="1" if no_skill else "0", TEST_PIPE="1" if piped else "0",
                        TEST_UNINSTALL="1" if uninstall else "0",
                        SCRIPT=str(self.repo / ("dev-install.ps1" if dev else "install.ps1")))
        if fault == "checksum":
            write(self.artifacts / "SHA256SUMS", "0" * 64 + "  " + next(self.artifacts.glob("*.zip")).name + "\n")
        return subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(self.base / "run.ps1")],
                              env=self.env, capture_output=True, text=True, timeout=30)

    def assert_restored(self):
        super().assert_restored()
        self.assertEqual(self.path_file.read_text(), self.old_path)
        self.assertEqual((self.base / "process-path.txt").read_text(), (self.base / "original-path.txt").read_text())

    def test_installer_does_not_own_existing_path_or_leak_pipeline_preferences(self):
        existing = f"before;;{self.dest};after"
        write(self.path_file, existing)
        for uninstall in (False, True):
            result = self.run_channel(False, piped=True, uninstall=uninstall)
            self.assertIn("caller continued", result.stdout)
            self.assertEqual(self.path_file.read_text(), existing)
        self.assertFalse((self.dest / self.name).exists())

    def test_path_ownership_survives_reinstall(self):
        self.run_channel(False)
        self.run_channel(False)
        self.run_channel(False, uninstall=True)
        self.assertEqual(self.path_file.read_text(), self.old_path)

    test_keep_both_dev_then_release = BashInstallers.test_keep_both_dev_then_release
    test_keep_both_release_then_dev = BashInstallers.test_keep_both_release_then_dev
    test_preserves_unowned_and_modified_files = BashInstallers.test_preserves_unowned_and_modified_files
    test_unrelated_marker_conflict_rolls_back = BashInstallers.test_unrelated_marker_conflict_rolls_back
    test_failure_restores_both_channels_and_skills = BashInstallers.test_failure_restores_both_channels_and_skills
    test_success_and_no_skill_and_pipeline = BashInstallers.test_success_and_no_skill_and_pipeline
    test_dev_uninstall_honors_no_skill = BashInstallers.test_dev_uninstall_honors_no_skill
    test_same_install_directory_alias_is_not_removed = BashInstallers.test_same_install_directory_alias_is_not_removed
    test_skill_link_identity_survives_rollback = BashInstallers.test_skill_link_identity_survives_rollback


if __name__ == "__main__":
    unittest.main()
