#!/usr/bin/env python3
"""Generate cc-uax version and opcode tables from Unreal Engine release-branch source.

Reads the UE git repository through `git show` / `git grep` against release refs
only: it never checks out, fetches or writes anything in that repository. Every
construct it cannot parse exactly is an error; it never guesses a value.

Extracts, from origin/4.0 .. origin/5.9:
  * the UE4 and UE5 object version enums in ObjectVersion.h, renamed to
    EUnrealEngineObjectLegacyVersion and EUnrealEngineObjectCurrentVersion in 5.9;
    the UE5 enum does not exist before 5.0 and is -1 in `LATEST_BY_RELEASE` there
  * the tracked custom versions (enum values plus GUID)
  * EExprToken (Script.h)

  * the structs UE serializes with their own serializer: every `F` struct whose
    `TStructOpsTypeTraits` specialization declares `WithSerializer = true` or
    `WithStructuredSerializer = true` in some release
  * the transitive subclasses of `UBlueprintGeneratedClass` in any release; every one
    of them inherits `SerializeDefaultObject`, which writes the sparse-class pointer

and writes crates/cc-uax-core/src/version/generated.rs,
crates/cc-uax-core/src/script/expr_token.rs,
crates/cc-uax-core/src/property/native_structs.rs and
crates/cc-uax-core/src/decode/blueprint_generated_classes.rs under their UE names. A constant
whose value an older release named differently carries a `Declared as` doc comment.

    python tools/ue_tables.py --ue <UE_GIT_REPO>           # write
    python tools/ue_tables.py --ue <UE_GIT_REPO> --check   # drift check

--ue defaults to the CC_UAX_UE_SOURCE environment variable.

Exit status: 0 written or up to date, 1 drift (a unified diff is printed),
2 extraction error.
"""

from __future__ import annotations

import argparse
import difflib
import os
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath
from typing import Dict, FrozenSet, List, Optional, Sequence, Tuple

REPO_ROOT = Path(__file__).resolve().parents[1]
CORE_SRC = REPO_ROOT / "crates" / "cc-uax-core" / "src"
VERSION_OUTPUT = CORE_SRC / "version" / "generated.rs"
EXPR_TOKEN_OUTPUT = CORE_SRC / "script" / "expr_token.rs"
NATIVE_STRUCTS_OUTPUT = CORE_SRC / "property" / "native_structs.rs"
BLUEPRINT_CLASSES_OUTPUT = CORE_SRC / "decode" / "blueprint_generated_classes.rs"
BLUEPRINT_GENERATED_CLASS_ROOT = "BlueprintGeneratedClass"
UE_SOURCE_ENV = "CC_UAX_UE_SOURCE"
RUST_EDITION = "2024"
GENERATOR_PATH = "tools/ue_tables.py"

SEARCH_ROOTS = ("Engine/Source", "Engine/Plugins")
SOURCE_SUFFIXES = (".h", ".cpp", ".inl")
OBJECT_VERSION_HEADER = "Engine/Source/Runtime/Core/Public/UObject/ObjectVersion.h"
SCRIPT_HEADER = "Engine/Source/Runtime/CoreUObject/Public/UObject/Script.h"

CUSTOM_LATEST_NAME = "LatestVersion"
RESERVED_MODULE_ITEMS = frozenset({"GUID", "LATEST_BY_RELEASE"})

RUST_KEYWORDS = frozenset(
    """as async await break const continue crate dyn else enum extern false fn for
    gen if impl in let loop match mod move mut pub ref return self static struct
    super trait true type unsafe use where while abstract become box do final macro
    override priv try typeof unsized virtual yield""".split()
)

Release = Tuple[int, int]
Guid = Tuple[int, int, int, int]


@dataclass(frozen=True)
class FileVersionEnum:
    module: str
    enum_name: str
    latest_name: str
    alternate_enum_name: Optional[str] = None


@dataclass(frozen=True)
class ExprTokenEnum:
    enum_name: str
    header: str
    excluded: FrozenSet[str]


@dataclass(frozen=True)
class Config:
    # Adding a NEWER release widens what `ue5::AUTOMATIC_VERSION` and the custom
    # versions' `LatestVersion` accept, so it must come with decoder verification.
    # Older releases (the UE4 branches) add history and widen nothing.
    releases: Tuple[Release, ...]
    file_versions: Tuple[FileVersionEnum, ...]
    custom_versions: Tuple[str, ...]
    expr_token: ExprTokenEnum
    object_version_header: str = OBJECT_VERSION_HEADER
    release_ref_format: str = "origin/{major}.{minor}"


DEFAULT_CONFIG = Config(
    releases=tuple((4, minor) for minor in range(0, 28))
    + tuple((5, minor) for minor in range(0, 10)),
    file_versions=(
        FileVersionEnum(
            "ue4", "EUnrealEngineObjectUE4Version", "VER_UE4_AUTOMATIC_VERSION",
            "EUnrealEngineObjectLegacyVersion",
        ),
        FileVersionEnum(
            "ue5", "EUnrealEngineObjectUE5Version", "AUTOMATIC_VERSION",
            "EUnrealEngineObjectCurrentVersion",
        ),
    ),
    custom_versions=(
        "FReleaseObjectVersion",
        "FUE5MainStreamObjectVersion",
        "FUE5ReleaseStreamObjectVersion",
        "FNiagaraCustomVersion",
        "FFortniteMainBranchObjectVersion",
        "FFortniteReleaseBranchCustomObjectVersion",
        "FInstancedStructCustomVersion",
        "FStateTreeInstanceStorageCustomVersion",
        "FPropertyBagCustomVersion",
        "FFrameworkObjectVersion",
        "FEditorObjectVersion",
        "FAnimPhysObjectVersion",
        "FCoreObjectVersion",
        "FBlueprintsObjectVersion",
        "FSequencerObjectVersion",
    ),
    expr_token=ExprTokenEnum("EExprToken", SCRIPT_HEADER, frozenset({"EX_Max"})),
)


class ExtractError(Exception):
    """A source construct the generator does not understand exactly."""


class EnumNotFound(ExtractError):
    """The named enum is not declared in the file."""


# --------------------------------------------------------------------------
# Source access
# --------------------------------------------------------------------------


def decode_source(data: bytes) -> str:
    return data.decode("utf-8-sig", "replace").replace("\r\n", "\n")


def parse_cat_file_batch(data: bytes, requests: Sequence[str]) -> Dict[str, bytes]:
    """Parse a `git cat-file --batch` response: per request a `<sha> <type> <size>`
    header, `size` bytes of content and a newline. A `missing` answer is an error."""
    blobs: Dict[str, bytes] = {}
    position = 0
    for request in requests:
        end = data.find(b"\n", position)
        if end == -1:
            raise ExtractError("git cat-file response ended before %s" % request)
        header = data[position:end].decode("utf-8", "replace").split()
        position = end + 1
        if len(header) == 2 and header[1] == "missing":
            raise ExtractError("%s is missing from the repository" % request)
        if len(header) != 3 or not header[2].isdigit():
            raise ExtractError("unexpected git cat-file header %r for %s" % (" ".join(header), request))
        size = int(header[2])
        if position + size > len(data):
            raise ExtractError("git cat-file response truncated inside %s" % request)
        blobs[request] = data[position : position + size]
        position += size + 1
    if position < len(data):
        raise ExtractError("git cat-file returned more objects than requested")
    return blobs


class SourceTree:
    """Read-only view of one ref of a UE git repository."""

    def __init__(self, ue_root: Path, ref: str) -> None:
        self.ue_root = ue_root
        self.ref = ref
        self._cache: Dict[str, Optional[str]] = {}

    def _run(self, *args: str) -> "subprocess.CompletedProcess[bytes]":
        try:
            return subprocess.run(
                ["git", "-C", str(self.ue_root), *args],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=False,
            )
        except OSError as error:
            raise ExtractError("cannot run git: %s" % error)

    def exists(self) -> bool:
        completed = self._run("rev-parse", "--verify", "--quiet", "%s^{commit}" % self.ref)
        return completed.returncode == 0

    def read(self, path: str) -> Optional[str]:
        if path not in self._cache:
            completed = self._run("show", "%s:%s" % (self.ref, path))
            self._cache[path] = (
                decode_source(completed.stdout) if completed.returncode == 0 else None
            )
        return self._cache[path]

    def read_many(self, paths: Sequence[str]) -> None:
        """Fill the cache for `paths` with one `git cat-file --batch` process; a
        thousand `git show` processes per release are far slower. A path the ref
        does not contain is an error: callers pass paths `git grep` just found."""
        wanted = [path for path in paths if path not in self._cache]
        if not wanted:
            return
        requests = ["%s:%s" % (self.ref, path) for path in wanted]
        try:
            completed = subprocess.run(
                ["git", "-C", str(self.ue_root), "cat-file", "--batch"],
                input="".join(request + "\n" for request in requests).encode("utf-8"),
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=False,
            )
        except OSError as error:
            raise ExtractError("cannot run git: %s" % error)
        if completed.returncode != 0:
            stderr = completed.stderr.decode("utf-8", "replace").strip()
            raise ExtractError("git cat-file failed: %s" % stderr)
        blobs = parse_cat_file_batch(completed.stdout, requests)
        for path, request in zip(wanted, requests):
            self._cache[path] = decode_source(blobs[request])

    def grep_files(self, pattern: str) -> List[str]:
        # git grep exits 1 when nothing matches, which is a valid answer here.
        completed = self._run("grep", "-l", "-E", pattern, self.ref, "--", *SEARCH_ROOTS)
        if completed.returncode not in (0, 1):
            stderr = completed.stderr.decode("utf-8", "replace").strip()
            raise ExtractError("git grep failed: %s" % stderr)
        prefix = "%s:" % self.ref
        files = []
        for line in completed.stdout.decode("utf-8", "replace").splitlines():
            path = line[len(prefix):] if line.startswith(prefix) else line
            if path.endswith(SOURCE_SUFFIXES):
                files.append(path)
        return sorted(files)


# --------------------------------------------------------------------------
# C++ text helpers
# --------------------------------------------------------------------------


def strip_comments(text: str) -> str:
    """Blank out comments, keeping string literals and line numbers intact."""
    out: List[str] = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if c == "/" and nxt == "/":
            end = text.find("\n", i)
            end = n if end == -1 else end
            out.append(" " * (end - i))
            i = end
        elif c == "/" and nxt == "*":
            end = text.find("*/", i + 2)
            if end == -1:
                raise ExtractError("unterminated block comment")
            end += 2
            out.append("".join("\n" if ch == "\n" else " " for ch in text[i:end]))
            i = end
        elif c in "\"'":
            j = i + 1
            while j < n and text[j] != c:
                if text[j] == "\\":
                    j += 1
                elif text[j] == "\n":
                    break
                j += 1
            out.append(text[i : j + 1])
            i = j + 1
        else:
            out.append(c)
            i += 1
    return "".join(out)


def matching_brace(text: str, open_index: int) -> int:
    depth = 0
    for i in range(open_index, len(text)):
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return i
    raise ExtractError("unbalanced braces")


def line_of(text: str, index: int) -> int:
    return text.count("\n", 0, index) + 1


def declaration_regex(name: str) -> "re.Pattern[str]":
    # `struct [API_MACRO] Name [: bases] {` or `namespace Name {`; a forward
    # declaration ends in `;` before any `{` and is not a match.
    return re.compile(
        r"\b(?:struct|namespace)\s+(?:[A-Za-z0-9_]+_API\s+)?%s\b[^;{]*\{" % re.escape(name)
    )


def find_declaration(text: str, name: str) -> Optional[Tuple[int, int]]:
    """Return the (open, close) brace offsets of the named struct/namespace."""
    matches = list(declaration_regex(name).finditer(text))
    if not matches:
        return None
    if len(matches) > 1:
        raise ExtractError("%s is declared %d times in one file" % (name, len(matches)))
    open_index = matches[0].end() - 1
    return open_index, matching_brace(text, open_index)


ENUM_RE = re.compile(r"\benum\s+(?:class\s+)?([A-Za-z_]\w*)\s*(?::\s*[A-Za-z_]\w*\s*)?\{")


def find_enum(text: str, start: int, end: int, name: Optional[str]) -> Tuple[str, int, int]:
    """Find the named enum (or the first enum) in text[start:end]."""
    for match in ENUM_RE.finditer(text, start, end):
        if name is None or match.group(1) == name:
            open_index = match.end() - 1
            return match.group(1), open_index, matching_brace(text, open_index)
    raise EnumNotFound("enum %s not found" % (name or "<first>"))


# --------------------------------------------------------------------------
# Enum parsing
# --------------------------------------------------------------------------

IDENT = r"[A-Za-z_]\w*"
ENTRY_RE = re.compile(r"^(%s)(?:\s*=\s*(.+))?$" % IDENT, re.S)
EXPR_INT_RE = re.compile(r"^(-?(?:0[xX][0-9A-Fa-f]+|\d+))$")
EXPR_REF_RE = re.compile(r"^(%s)(?:\s*([+-])\s*(\d+))?$" % IDENT)
INCLUDE_RE = re.compile(r'^#\s*include\s+"([^"]+)"\s*$')
FLAG_DEFINE_RE = re.compile(r"^#\s*(?:define|undef)\s+%s\s*$" % IDENT)
INL_MACRO_DEFINE_RE = re.compile(
    r"^#\s*define\s+(%s)\s*\(\s*Version\s*,\s*ID\s*\)\s*Version\s*,\s*$" % IDENT
)
INL_GUARD_RE = re.compile(r"^#\s*(?:if|elif)\s+defined\s*\(\s*\w+\s*\)\s*$|^#\s*endif\s*$")
INL_OTHER_DEFINE_RE = re.compile(r"^#\s*define\s+%s\s*\(" % IDENT)


def parse_int_literal(text: str) -> int:
    negative = text.startswith("-")
    digits = text[1:] if negative else text
    value = int(digits, 16) if digits[:2] in ("0x", "0X") else int(digits, 10)
    return -value if negative else value


@dataclass
class ParsedEnum:
    entries: List[Tuple[str, int]] = field(default_factory=list)

    def value_of(self, name: str) -> int:
        for entry, value in self.entries:
            if entry == name:
                return value
        raise ExtractError("enumerator %s not found" % name)


class EnumBuilder:
    def __init__(self, where: str) -> None:
        self.where = where
        self.parsed = ParsedEnum()
        self.values: Dict[str, int] = {}
        self.next_value = 0

    def add(self, name: str, value: Optional[int]) -> None:
        if name in self.values:
            raise ExtractError("%s: duplicate enumerator %s" % (self.where, name))
        if value is None:
            value = self.next_value
        self.values[name] = value
        self.parsed.entries.append((name, value))
        self.next_value = value + 1

    def evaluate(self, expr: str) -> int:
        expr = " ".join(expr.split())
        m = EXPR_INT_RE.match(expr)
        if m:
            return parse_int_literal(m.group(1))
        m = EXPR_REF_RE.match(expr)
        if m:
            base_name, op, amount = m.groups()
            if base_name not in self.values:
                raise ExtractError(
                    "%s: unsupported enumerator expression %r" % (self.where, expr)
                )
            base = self.values[base_name]
            if op is None:
                return base
            return base + int(amount) if op == "+" else base - int(amount)
        raise ExtractError("%s: unsupported enumerator expression %r" % (self.where, expr))

    def add_text(self, text: str) -> None:
        for raw in text.split(","):
            item = " ".join(raw.split())
            if not item:
                continue
            m = ENTRY_RE.match(item)
            if not m:
                raise ExtractError("%s: cannot parse enumerator %r" % (self.where, item))
            name, expr = m.groups()
            self.add(name, None if expr is None else self.evaluate(expr))


def parse_inl(builder: EnumBuilder, inl_text: str, where: str) -> None:
    """Expand a `MACRO(Version, ID)` list, checking each explicit ID."""
    text = strip_comments(inl_text)
    macro: Optional[str] = None
    seen_invocation = False
    body: List[str] = []
    for lineno, line in enumerate(text.split("\n"), start=1):
        stripped = line.strip()
        if not stripped:
            continue
        if stripped.startswith("#"):
            m = INL_MACRO_DEFINE_RE.match(stripped)
            if m:
                if macro is not None and macro != m.group(1):
                    raise ExtractError("%s:%d: second version macro %s" % (where, lineno, m.group(1)))
                macro = m.group(1)
            elif seen_invocation and re.match(r"^#\s*undef\s+%s\s*$" % IDENT, stripped):
                pass
            elif not seen_invocation and (
                INL_GUARD_RE.match(stripped) or INL_OTHER_DEFINE_RE.match(stripped)
            ):
                pass
            else:
                raise ExtractError("%s:%d: unsupported directive %r" % (where, lineno, stripped))
            continue
        if macro is None:
            raise ExtractError("%s:%d: content before the version macro definition" % (where, lineno))
        seen_invocation = True
        body.append(stripped)
    if macro is None:
        raise ExtractError("%s: no `#define M(Version, ID) Version,` macro" % where)
    joined = " ".join(body)
    invocation = re.compile(
        r"%s\s*\(\s*(%s)\s*,\s*(\d+)\s*\)" % (re.escape(macro), IDENT)
    )
    position = 0
    for m in invocation.finditer(joined):
        if joined[position : m.start()].strip():
            raise ExtractError("%s: unexpected text %r" % (where, joined[position : m.start()].strip()))
        name, explicit = m.group(1), int(m.group(2))
        if explicit != builder.next_value:
            raise ExtractError(
                "%s: %s declares ID %d but its position gives %d"
                % (where, name, explicit, builder.next_value)
            )
        builder.add(name, explicit)
        position = m.end()
    if joined[position:].strip():
        raise ExtractError("%s: unexpected text %r" % (where, joined[position:].strip()))


def resolve_include(tree, including_file: str, include: str) -> str:
    directory = PurePosixPath(including_file).parent
    for ancestor in [directory, *directory.parents]:
        candidate = str(ancestor / include)
        if tree.read(candidate) is not None:
            return candidate
    raise ExtractError('%s:%s: cannot resolve #include "%s"' % (tree.ref, including_file, include))


def parse_enum_body(tree, path: str, text: str, open_index: int, close_index: int) -> ParsedEnum:
    where = "%s:%s" % (tree.ref, path)
    builder = EnumBuilder(where)
    pending: List[str] = []
    first_line = line_of(text, open_index)
    for offset, line in enumerate(text[open_index + 1 : close_index].split("\n")):
        stripped = line.strip()
        if not stripped.startswith("#"):
            pending.append(line)
            continue
        lineno = first_line + offset
        builder.add_text("\n".join(pending))
        pending = []
        m = INCLUDE_RE.match(stripped)
        if m:
            inl_path = resolve_include(tree, path, m.group(1))
            inl_text = tree.read(inl_path)
            assert inl_text is not None
            parse_inl(builder, inl_text, "%s:%s" % (tree.ref, inl_path))
        elif FLAG_DEFINE_RE.match(stripped):
            pass
        else:
            raise ExtractError("%s:%d: unsupported directive %r inside enum" % (where, lineno, stripped))
    builder.add_text("\n".join(pending))
    return builder.parsed


# --------------------------------------------------------------------------
# GUIDs
# --------------------------------------------------------------------------

HEX = r"0x([0-9A-Fa-f]{1,8})"
GUID_ARGS = r"%s\s*,\s*%s\s*,\s*%s\s*,\s*%s" % (HEX, HEX, HEX, HEX)


def guid_regexes(name: str) -> Tuple["re.Pattern[str]", "re.Pattern[str]"]:
    qualified = re.compile(r"\b%s::GUID\s*\(\s*%s\s*\)" % (re.escape(name), GUID_ARGS))
    in_body = re.compile(r"\bGUID\s*[({]\s*%s\s*[)}]" % GUID_ARGS)
    return qualified, in_body


def to_guid(match: "re.Match[str]") -> Guid:
    a, b, c, d = (int(group, 16) for group in match.groups())
    return a, b, c, d


def find_guids(text: str, name: str, body: Optional[Tuple[int, int]]) -> set:
    qualified, in_body = guid_regexes(name)
    found = {to_guid(m) for m in qualified.finditer(text)}
    if body is not None:
        found |= {to_guid(m) for m in in_body.finditer(text, body[0], body[1])}
    return found


# --------------------------------------------------------------------------
# Extraction per release
# --------------------------------------------------------------------------


@dataclass
class CustomVersionRelease:
    guid: Guid
    parsed: ParsedEnum
    path: str


def extract_enum(tree, path: str, enum_name: str) -> ParsedEnum:
    raw = tree.read(path)
    if raw is None:
        raise ExtractError("%s: %s not found" % (tree.ref, path))
    text = strip_comments(raw)
    _, open_index, close_index = find_enum(text, 0, len(text), enum_name)
    return parse_enum_body(tree, path, text, open_index, close_index)


def extract_file_version_enums(tree, config: Config) -> Dict[str, Optional[ParsedEnum]]:
    result: Dict[str, Optional[ParsedEnum]] = {}
    for spec in config.file_versions:
        result[spec.module] = None
        for name in (spec.enum_name, spec.alternate_enum_name):
            if name is None:
                continue
            try:
                result[spec.module] = extract_enum(tree, config.object_version_header, name)
                break
            except EnumNotFound:
                continue
    return result


def alternation(names: Sequence[str]) -> str:
    return "(" + "|".join(re.escape(n) for n in names) + ")"


def extract_custom_versions(tree, config: Config) -> Dict[str, CustomVersionRelease]:
    names_alt = alternation(config.custom_versions)
    decl_files = tree.grep_files(
        r"(struct|namespace)[[:space:]]+([A-Za-z0-9_]+[[:space:]]+)?%s([^A-Za-z0-9_]|$)" % names_alt
    )
    guid_files = tree.grep_files(r"%s::GUID[[:space:]]*\(" % names_alt)
    tree.read_many(sorted(set(decl_files) | set(guid_files)))
    result: Dict[str, CustomVersionRelease] = {}
    for cpp_name in config.custom_versions:
        declarations = []
        for path in decl_files:
            raw = tree.read(path)
            if raw is None:
                continue
            text = strip_comments(raw)
            body = find_declaration(text, cpp_name)
            # A namespace may be reopened elsewhere only to declare
            # `extern const FGuid GUID`; the block holding the enum defines it.
            if body is not None and ENUM_RE.search(text, body[0], body[1]):
                declarations.append((path, text, body))
        if not declarations:
            continue
        if len(declarations) > 1:
            paths = ", ".join(path for path, _, _ in declarations)
            raise ExtractError("%s: %s is declared in several files: %s" % (tree.ref, cpp_name, paths))
        path, text, body = declarations[0]
        _, open_index, close_index = find_enum(text, body[0], body[1], None)
        parsed = parse_enum_body(tree, path, text, open_index, close_index)

        guids = find_guids(text, cpp_name, body)
        for guid_path in guid_files:
            if guid_path == path:
                continue
            raw = tree.read(guid_path)
            if raw is not None:
                guids |= find_guids(strip_comments(raw), cpp_name, None)
        if len(guids) != 1:
            raise ExtractError(
                "%s: expected one GUID for %s, found %d" % (tree.ref, cpp_name, len(guids))
            )
        result[cpp_name] = CustomVersionRelease(guid=guids.pop(), parsed=parsed, path=path)
    return result


# --------------------------------------------------------------------------
# Natively serialized structs
# --------------------------------------------------------------------------

STRUCT_OPS_RE = re.compile(r"\bstruct\s+TStructOpsTypeTraits\s*<\s*F(%s)\s*>[^;{]*\{" % IDENT)
ANONYMOUS_ENUM_RE = re.compile(r"\benum\b[^;{]*\{")
SERIALIZER_ENTRY_RE = re.compile(
    r"\b(WithSerializer|WithStructuredSerializer)\s*=\s*([^,}]*?)\s*(?=[,}])", re.S
)


def extract_native_serializer_structs(tree) -> Tuple[set, List[str]]:
    """Struct names (without the leading `F`) whose `TStructOpsTypeTraits`
    specialization declares `WithSerializer` or `WithStructuredSerializer` as the
    literal `true`. Any other value is not counted; a value that is neither `true`
    nor `false` is warned about, since it may be a macro that is true somewhere."""
    files = tree.grep_files(r"TStructOpsTypeTraits<F")
    tree.read_many(files)
    names: set = set()
    warnings: List[str] = []
    for path in files:
        raw = tree.read(path)
        if raw is None:
            raise ExtractError("%s: %s vanished" % (tree.ref, path))
        text = strip_comments(raw)
        for match in STRUCT_OPS_RE.finditer(text):
            open_index = match.end() - 1
            body_end = matching_brace(text, open_index)
            for enum_match in ANONYMOUS_ENUM_RE.finditer(text, open_index, body_end):
                enum_end = matching_brace(text, enum_match.end() - 1)
                for entry in SERIALIZER_ENTRY_RE.finditer(text, enum_match.end(), enum_end + 1):
                    value = " ".join(entry.group(2).split())
                    if value == "true":
                        names.add(match.group(1))
                    elif value != "false":
                        warnings.append(
                            "%s: F%s declares %s = %s in %s, which is not a literal; not counted"
                            % (tree.ref, match.group(1), entry.group(1), value, path)
                        )
    return names, warnings


CLASS_DECLARATION_RE = re.compile(
    r"\bclass\s+(?:[A-Z0-9_]+_API\s+)?U(\w+)(?:\s+final)?\s*:\s*public\s+U(\w+)"
)


def extract_blueprint_generated_classes(tree) -> set:
    """Names (without the leading `U`) of `UBlueprintGeneratedClass` and every class
    deriving from it, found by following the first base of each declaration until no
    new name appears."""
    found = {BLUEPRINT_GENERATED_CLASS_ROOT}
    frontier = {BLUEPRINT_GENERATED_CLASS_ROOT}
    while frontier:
        files = tree.grep_files(
            "public[[:space:]]+U" + alternation(sorted(frontier))
        )
        tree.read_many(files)
        discovered = set()
        for path in files:
            raw = tree.read(path)
            if raw is None:
                raise ExtractError("%s: %s vanished" % (tree.ref, path))
            for match in CLASS_DECLARATION_RE.finditer(strip_comments(raw)):
                if match.group(2) in frontier and match.group(1) not in found:
                    discovered.add(match.group(1))
        found |= discovered
        frontier = discovered
    return found


# --------------------------------------------------------------------------
# Merging across releases
# --------------------------------------------------------------------------


@dataclass
class MergedEnum:
    constants: List[Tuple[str, int]]
    latest_by_release: List[int]
    latest_value: Optional[int]
    warnings: List[str]
    declared_as: Dict[str, List[Tuple[str, str]]] = field(default_factory=dict)


def is_sentinel(name: str) -> bool:
    return name.endswith(("PlusOne", "PLUS_ONE"))


def release_label(release: Release) -> str:
    return "%d.%d" % release


def release_ranges(releases: Sequence[Release], indices: Sequence[int]) -> str:
    groups: List[List[int]] = []
    for index in sorted(indices):
        if groups and groups[-1][-1] + 1 == index:
            groups[-1].append(index)
        else:
            groups.append([index])
    return ", ".join(
        release_label(releases[group[0]])
        if len(group) == 1
        else "%s–%s" % (release_label(releases[group[0]]), release_label(releases[group[-1]]))
        for group in groups
    )


def release_ref(release: Release, config: Config = DEFAULT_CONFIG) -> str:
    return config.release_ref_format.format(major=release[0], minor=release[1])


def merge_releases(
    label: str,
    per_release: Sequence[Optional[ParsedEnum]],
    releases: Sequence[Release],
    latest_name: Optional[str],
    excluded: FrozenSet[str] = frozenset(),
) -> MergedEnum:
    """Check that values are stable across releases and take the newest names."""

    def skipped(name: str) -> bool:
        return name == latest_name or name in excluded or is_sentinel(name)

    newest = per_release[-1]
    if newest is None:
        raise ExtractError(
            "%s is not declared in the newest release %s" % (label, release_label(releases[-1]))
        )
    known: Dict[str, int] = {}
    declared_in: Dict[str, List[int]] = {}
    for index, parsed in enumerate(per_release):
        if parsed is None:
            continue
        for name, value in parsed.entries:
            if skipped(name):
                continue
            if name in known and known[name] != value:
                raise ExtractError(
                    "%s::%s is %d in an older release but %d in %s"
                    % (label, name, known[name], value, release_label(releases[index]))
                )
            known[name] = value
            declared_in.setdefault(name, []).append(index)

    newest_names = {name for name, _ in newest.entries}
    constants = [(name, value) for name, value in newest.entries if not skipped(name)]
    names_at: Dict[int, List[str]] = {}
    for name, value in constants:
        names_at.setdefault(value, []).append(name)
    warnings = []
    declared_as: Dict[str, List[Tuple[str, str]]] = {}
    for name, value in known.items():
        if name in newest_names:
            continue
        current = names_at.get(value, [])
        if current:
            warnings.append(
                "%s::%s = %d is not declared in the newest release; %d is %s there"
                % (label, name, value, value, ", ".join(current))
            )
        else:
            warnings.append(
                "%s::%s = %d is not declared in the newest release (renamed or removed)"
                % (label, name, value)
            )
        span = release_ranges(releases, declared_in[name])
        for current_name in current:
            declared_as.setdefault(current_name, []).append((name, span))
    latest_by_release: List[int] = []
    latest_value: Optional[int] = None
    if latest_name is not None:
        latest_by_release = [
            parsed.value_of(latest_name) if parsed is not None else -1 for parsed in per_release
        ]
        for index in range(1, len(latest_by_release)):
            if latest_by_release[index] < latest_by_release[index - 1]:
                raise ExtractError(
                    "%s %s decreases from %d in %s to %d in %s"
                    % (
                        label,
                        latest_name,
                        latest_by_release[index - 1],
                        release_label(releases[index - 1]),
                        latest_by_release[index],
                        release_label(releases[index]),
                    )
                )
        latest_value = latest_by_release[-1]
    return MergedEnum(constants, latest_by_release, latest_value, warnings, declared_as)


# --------------------------------------------------------------------------
# Rust emission
# --------------------------------------------------------------------------


def check_rust_names(module: str, names: Sequence[str]) -> None:
    for name in names:
        if name in RUST_KEYWORDS:
            raise ExtractError("%s::%s is a Rust keyword" % (module, name))
        if name in RESERVED_MODULE_ITEMS:
            raise ExtractError("%s::%s collides with a generated item" % (module, name))


def rust_guid(guid: Guid) -> str:
    parts = ", ".join("0x%04X_%04X" % (part >> 16, part & 0xFFFF) for part in guid)
    return "Guid([%s])" % parts


def generated_header(config: Config) -> List[str]:
    first = release_ref(config.releases[0], config)
    last = release_ref(config.releases[-1], config)
    return [
        "// @generated by %s from Unreal Engine %s .. %s." % (GENERATOR_PATH, first, last),
        "// Do not edit; regenerate with `python %s --ue <UE_GIT_REPO>`." % GENERATOR_PATH,
    ]


def declared_as_docs(merged: MergedEnum, name: str, indent: str) -> List[str]:
    return [
        "%s/// Declared as `%s` in %s." % (indent, old_name, span)
        for old_name, span in merged.declared_as.get(name, [])
    ]


def emit_module(
    lines: List[str],
    module: str,
    merged: MergedEnum,
    count: int,
    doc: str,
    guid: Optional[str] = None,
    latest_name: Optional[str] = None,
) -> None:
    if latest_name is not None and merged.latest_value is None:
        raise ExtractError("%s has no latest value" % module)
    check_rust_names(module, [name for name, _ in merged.constants])
    lines.append("/// %s" % doc)
    lines.append("pub mod %s {" % module)
    if guid is not None:
        lines.append("    use super::Guid;")
        lines.append("    pub const GUID: Guid = %s;" % guid)
    values = ", ".join(str(v) for v in merged.latest_by_release)
    lines.append("    /// Latest version of each release in `RELEASES`; -1 where it is not declared.")
    lines.append("    pub const LATEST_BY_RELEASE: [i32; %d] = [%s];" % (count, values))
    if latest_name is not None:
        lines.append(
            "    /// Latest version of the newest release in `RELEASES`."
        )
        lines.append("    pub const %s: i32 = %d;" % (latest_name, merged.latest_value))
    for name, value in merged.constants:
        lines += declared_as_docs(merged, name, "    ")
        lines.append("    pub const %s: i32 = %d;" % (name, value))
    lines.append("}")
    lines.append("")


def render_version_tables(
    config: Config,
    file_versions: Dict[str, MergedEnum],
    customs: Dict[str, Tuple[Guid, MergedEnum, str]],
) -> str:
    count = len(config.releases)
    releases = ", ".join("(%d, %d)" % release for release in config.releases)
    lines = generated_header(config) + [
        "#![allow(dead_code, non_snake_case, non_upper_case_globals)]",
        "",
        "use crate::reader::Guid;",
        "",
        "/// UE releases the tables below were extracted from, oldest first.",
        "pub const RELEASES: [(u16, u16); %d] = [%s];" % (count, releases),
        "",
    ]
    for spec in config.file_versions:
        emit_module(
            lines,
            spec.module,
            file_versions[spec.module],
            count,
            "`%s` (%s)." % (spec.enum_name, config.object_version_header),
            latest_name=spec.latest_name,
        )
    for cpp_name in config.custom_versions:
        guid, merged, path = customs[cpp_name]
        emit_module(
            lines,
            cpp_name,
            merged,
            count,
            "`%s` (%s)." % (cpp_name, path),
            guid=rust_guid(guid),
            latest_name=CUSTOM_LATEST_NAME,
        )
    return "\n".join(lines)


def render_expr_tokens(config: Config, merged: MergedEnum) -> str:
    spec = config.expr_token
    seen_values: Dict[int, str] = {}
    seen_names = set()
    for name, value in merged.constants:
        if not 0 <= value <= 0xFF:
            raise ExtractError("%s::%s = %d does not fit in a u8" % (spec.enum_name, name, value))
        if value in seen_values:
            raise ExtractError(
                "%s::%s and %s share the value 0x%02X"
                % (spec.enum_name, name, seen_values[value], value)
            )
        seen_values[value] = name
        seen_names.add(name)
    if "name" in seen_names or any(name in RUST_KEYWORDS for name in seen_names):
        raise ExtractError("%s has an enumerator that collides with Rust syntax" % spec.enum_name)
    newest = release_ref(config.releases[-1], config)
    lines = generated_header(config) + [
        "//! `%s` (%s) of %s." % (spec.enum_name, spec.header, newest),
        "//! The generator rejects any opcode whose value changed between releases.",
        "#![allow(dead_code, non_upper_case_globals)]",
        "",
    ]
    for name, value in merged.constants:
        lines += declared_as_docs(merged, name, "")
        lines.append("pub const %s: u8 = 0x%02X;" % (name, value))
    lines.append("")
    lines.append("pub const fn name(token: u8) -> Option<&'static str> {")
    lines.append("    match token {")
    for name, _ in merged.constants:
        lines.append('        %s => Some("%s"),' % (name, name))
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")
    return "\n".join(lines)


def render_native_structs(config: Config, names: Sequence[str]) -> str:
    last = release_ref(config.releases[-1], config)
    lines = generated_header(config) + [
        "//! Structs Unreal serializes with their own serializer: the `F` struct has a",
        "//! `TStructOpsTypeTraits` specialization declaring `WithSerializer = true` or",
        "//! `WithStructuredSerializer = true` in at least one release up to %s." % last,
        "//! Names carry no leading `F` and are sorted for binary search.",
        "",
        "pub(crate) const NATIVE_SERIALIZER_STRUCTS: &[&str] = &[",
    ]
    lines += ['    "%s",' % name for name in sorted(names)]
    lines += ["];", ""]
    return "\n".join(lines)


def render_blueprint_generated_classes(config: Config, names: Sequence[str]) -> str:
    last = release_ref(config.releases[-1], config)
    lines = generated_header(config) + [
        "//! `UBlueprintGeneratedClass` and its transitive subclasses in at least one release",
        "//! up to %s. They inherit `UBlueprintGeneratedClass::SerializeDefaultObject`," % last,
        "//! so each one writes the sparse-class pointer. Names carry no leading `U` and are",
        "//! sorted for binary search.",
        "",
        "pub(crate) const BLUEPRINT_GENERATED_CLASSES: &[&str] = &[",
    ]
    lines += ['    "%s",' % name for name in sorted(names)]
    lines += ["];", ""]
    return "\n".join(lines)


def rustfmt(source: str) -> str:
    try:
        completed = subprocess.run(
            ["rustfmt", "--edition", RUST_EDITION, "--emit", "stdout"],
            input=source.encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=str(REPO_ROOT),
            check=False,
        )
    except OSError as error:
        raise ExtractError("cannot run rustfmt: %s" % error)
    if completed.returncode != 0:
        raise ExtractError("rustfmt failed: %s" % completed.stderr.decode("utf-8", "replace"))
    return completed.stdout.decode("utf-8").replace("\r\n", "\n")


# --------------------------------------------------------------------------
# Entry point
# --------------------------------------------------------------------------


def extract_tables(trees: Sequence, config: Config) -> Tuple[str, str, List[str]]:
    file_version_releases = [extract_file_version_enums(tree, config) for tree in trees]
    custom_releases = [extract_custom_versions(tree, config) for tree in trees]
    token_releases = [
        extract_enum(tree, config.expr_token.header, config.expr_token.enum_name) for tree in trees
    ]

    warnings: List[str] = []
    file_versions = {}
    for spec in config.file_versions:
        merged = merge_releases(
            spec.enum_name,
            [r[spec.module] for r in file_version_releases],
            config.releases,
            spec.latest_name,
        )
        warnings += merged.warnings
        file_versions[spec.module] = merged

    customs = {}
    for cpp_name in config.custom_versions:
        per_release = [r.get(cpp_name) for r in custom_releases]
        present = [entry for entry in per_release if entry is not None]
        if not present:
            raise ExtractError("%s is not declared in any release" % cpp_name)
        guids = {entry.guid for entry in present}
        if len(guids) > 1:
            raise ExtractError("%s changes GUID between releases" % cpp_name)
        merged = merge_releases(
            cpp_name,
            [entry.parsed if entry is not None else None for entry in per_release],
            config.releases,
            CUSTOM_LATEST_NAME,
        )
        warnings += merged.warnings
        customs[cpp_name] = (guids.pop(), merged, present[-1].path)

    tokens = merge_releases(
        config.expr_token.enum_name,
        token_releases,
        config.releases,
        None,
        config.expr_token.excluded,
    )
    warnings += tokens.warnings

    return (
        render_version_tables(config, file_versions, customs),
        render_expr_tokens(config, tokens),
        warnings,
    )


def extract_native_structs(trees: Sequence, config: Config) -> Tuple[str, List[str]]:
    names: set = set()
    warnings: List[str] = []
    for tree in trees:
        found, tree_warnings = extract_native_serializer_structs(tree)
        names |= found
        warnings += tree_warnings
    return render_native_structs(config, sorted(names)), warnings


def generate(
    ue_root: Path, config: Config = DEFAULT_CONFIG
) -> Tuple[str, str, str, str, List[str]]:
    trees = []
    for release in config.releases:
        tree = SourceTree(ue_root, release_ref(release, config))
        if not tree.exists():
            raise ExtractError("ref %s not found in %s" % (tree.ref, ue_root))
        trees.append(tree)
    version_source, token_source, warnings = extract_tables(trees, config)
    native_source, native_warnings = extract_native_structs(trees, config)
    blueprint_classes = set()
    for tree in trees:
        blueprint_classes |= extract_blueprint_generated_classes(tree)
    return (
        rustfmt(version_source),
        rustfmt(token_source),
        rustfmt(native_source),
        rustfmt(render_blueprint_generated_classes(config, sorted(blueprint_classes))),
        warnings + native_warnings,
    )


def display_path(path: Path) -> str:
    try:
        return path.relative_to(REPO_ROOT).as_posix()
    except ValueError:
        return str(path)


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument(
        "--ue",
        type=Path,
        default=os.environ.get(UE_SOURCE_ENV),
        help="UE git repository (default: $%s)" % UE_SOURCE_ENV,
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="compare with the committed files instead of writing them",
    )
    args = parser.parse_args(argv)
    if args.ue is None:
        parser.error("--ue or $%s is required" % UE_SOURCE_ENV)

    try:
        version_source, token_source, native_source, classes_source, warnings = generate(
            Path(args.ue)
        )
    except ExtractError as error:
        print("error: %s" % error, file=sys.stderr)
        return 2
    for warning in warnings:
        print("warning: %s" % warning, file=sys.stderr)

    outputs = [
        (VERSION_OUTPUT, version_source),
        (EXPR_TOKEN_OUTPUT, token_source),
        (NATIVE_STRUCTS_OUTPUT, native_source),
        (BLUEPRINT_CLASSES_OUTPUT, classes_source),
    ]
    if args.check:
        drifted = False
        for path, generated in outputs:
            current = (
                path.read_text(encoding="utf-8").replace("\r\n", "\n") if path.exists() else ""
            )
            if current == generated:
                print("%s is up to date" % display_path(path))
                continue
            drifted = True
            sys.stdout.writelines(
                difflib.unified_diff(
                    current.splitlines(keepends=True),
                    generated.splitlines(keepends=True),
                    fromfile="committed/%s" % display_path(path),
                    tofile="generated/%s" % display_path(path),
                )
            )
        if drifted:
            print("error: generated tables drifted from UE source", file=sys.stderr)
            return 1
        return 0

    for path, generated in outputs:
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("w", encoding="utf-8", newline="\n") as handle:
            handle.write(generated)
        print("wrote %s" % display_path(path))
    return 0


if __name__ == "__main__":
    sys.exit(main())
