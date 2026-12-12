#!/usr/bin/env python3
"""Check a built archive against the checkout before publishing its digest."""

import argparse
import hashlib
from pathlib import Path
import platform
import re
import stat
import subprocess
import tarfile
import zipfile


ROOT = Path(__file__).resolve().parents[1]


def archive_files(path):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            for member in archive.infolist():
                if stat.S_ISLNK(member.external_attr >> 16):
                    raise ValueError("unexpected archive link: " + member.filename)
                if not member.is_dir():
                    yield member.filename, archive.read(member)
    else:
        with tarfile.open(path, "r:gz") as archive:
            for member in archive:
                if member.isdir():
                    continue
                if not member.isfile():
                    raise ValueError("unexpected archive link: " + member.name)
                if member.name.endswith("/cc-uax") and not member.mode & 0o111:
                    raise ValueError("archive binary is not executable")
                with archive.extractfile(member) as handle:
                    yield member.name, handle.read()


def check_archive(path, target, version, root=ROOT):
    windows = "-windows-" in target
    executable = "cc-uax.exe" if windows else "cc-uax"
    prefix = "cc-uax-%s-%s" % (target, version)
    if path.name != prefix + (".zip" if windows else ".tar.gz"):
        raise ValueError("wrong archive name: " + path.name)
    skills = root / "skills/cc-uax"
    files = {p.relative_to(root).as_posix(): p for p in skills.rglob("*") if p.is_file()}
    for required in ("SKILL.md", "agents/openai.yaml", "references/report-contract.md"):
        if not (skills / required).is_file():
            raise ValueError("skill source file missing: " + required)
    files["LICENSE"] = root / "LICENSE"
    files[executable] = root / "target" / target / "release" / executable
    expected = {prefix + "/" + name: source for name, source in files.items()}
    for name, contents in archive_files(path):
        source = expected.pop(name, None)
        if source is None or contents != source.read_bytes():
            raise ValueError("unexpected, repeated or changed archive file: " + name)
    if expected:
        raise ValueError("missing archive files: " + ", ".join(sorted(expected)))
    return files[executable]


def check_build(binary, version, revision, root=ROOT):
    # Only execute a binary already checked byte-for-byte against the local build.
    line = subprocess.check_output([str(binary), "--version"], text=True).strip()
    contract = (root / "skills/cc-uax/references/report-contract.md").read_text(encoding="utf-8")
    schemas = re.search(r"asset schema \d+, project schema \d+, index schema \d+", contract)
    if not schemas or line != f"cc-uax {version} (rev {revision[:12]}; {schemas.group()})":
        raise ValueError("wrong build identity: " + line)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("target")
    parser.add_argument("version")
    parser.add_argument("revision")
    args = parser.parse_args()
    binary = check_archive(args.archive, args.target, args.version)
    machine = platform.machine().lower()
    arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(machine, machine)
    if args.target.startswith(arch + "-") and platform.system().lower() in args.target:
        check_build(binary, args.version, args.revision)
    else:
        print("Cross-build: verified archive contents without executing " + args.target)
    digest = hashlib.sha256(args.archive.read_bytes()).hexdigest()
    with Path(str(args.archive) + ".sha256").open("w", encoding="ascii", newline="\n") as handle:
        handle.write("%s  %s\n" % (digest, args.archive.name))


if __name__ == "__main__":
    main()
