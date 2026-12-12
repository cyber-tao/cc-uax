#!/usr/bin/env python3
"""Real-corpus acceptance harness for cc-uax.

Scans real UE projects with a release build of cc-uax and records the numbers that
ordinary workspace tests cannot cover: exit code, report status, scan accounting,
unsupported-package counts, opaque-region totals and their attribution, byte
conservation, whether every partial asset explains itself, the mount count, the
FileVersionUE5 and FileVersionUE4 distributions the scan actually covered, the engine
releases that saved the scanned packages, rendered report size, wall time and peak
memory.

The version distribution is read from the report rather than by walking Content,
so it reflects exactly what was scanned, including auto-mounted plugin roots.

Reports are rendered in full, without --max-output-bytes: a budgeted report depends
on the size of its own `stats`, which differs between a cold and a warm run, so
only complete reports can be compared for equality.

Each scan runs cold against a fresh cache file and then again warm: the warm report
must equal the cold one everywhere except the top-level `stats`. Wall time and peak
memory are recorded and compared against the baseline as warnings only; `--repeat N`
repeats the cold scan and keeps the minimum of each.

The first run writes a baseline. Later runs compare against it and fail on any
regression, so a decoder change that silently loses evidence or reclassifies
packages is caught against real assets.

This is deliberately not a Cargo workspace member (see CLAUDE.md): corpora live
outside the repository, so corpus paths are arguments and every generated report
and baseline is written to --output-dir, which defaults to a directory under the
OS temp dir. Nothing corpus-specific is written into the repository.

Usage:
    python tools/corpus_acceptance.py PROJECT [PROJECT ...] [--output-dir DIR]
                                      [--update-baseline] [--no-warm-check]

PROJECT is a UE project root, a .uproject file, or a Content directory.
--output-dir is where reports and the baseline are written (default
<temp>/cc-uax-corpus). Each run creates its own run-*/ report directory. The
baseline keys are hashes of resolved input paths. To migrate a leaf-name baseline,
rerun the original build and corpora in a fresh --output-dir before comparing
the new build. --update-baseline replaces only the selected entries atomically.
--no-warm-check skips the second, warm-cache
run of each corpus.

Examples:
    python tools/corpus_acceptance.py D:/Work/StackOBot D:/Work/Vehicle_58
    python tools/corpus_acceptance.py D:/Work/StackOBot --update-baseline

Exit status: 0 when the run passed or a baseline was recorded, 1 on an invariant
or regression failure or a fatal error.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
from typing import Any, Dict, List, Optional, Sequence

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# A time or memory figure this much above the baseline is worth a warning. Both
# depend on the machine, so they never fail a run.
PERFORMANCE_RATIO = 1.25
# Below this a baseline run is too short for a ratio to mean anything.
PERFORMANCE_MIN_SECONDS = 5.0
# A smaller baseline peak is too small for a ratio to mean anything.
PERFORMANCE_MIN_MEMORY_BYTES = 1 << 30
# A smaller rise is scheduling noise, not a regression.
PERFORMANCE_MIN_MEMORY_DELTA = 512 << 20

ELIDED = "@elided"
STATUS_RANK = {"complete": 0, "partial": 1, "unsupported": 2}


class HarnessError(Exception):
    pass


def _is_elided(item: Any) -> bool:
    return isinstance(item, dict) and ELIDED in item


def count_json_array(value: Any) -> int:
    """An array from a budgeted report (the harness itself renders in full, but a
    report file rendered with --max-output-bytes can still be measured) keeps its
    leading entries followed by an `{"@elided": N}` marker, so a raw element count
    understates the real total.

    Reports are sparse, so an absent section arrives here as `None`; that counts
    as zero.
    """
    if value is None:
        return 0
    items = value if isinstance(value, list) else [value]
    total = 0
    for item in items:
        if _is_elided(item):
            total += item[ELIDED]
        else:
            total += 1
    return total


def json_array_complete(value: Any) -> bool:
    """Whether every element of a budgeted array survived, so a set comparison
    over it is sound rather than a comparison of two prefixes."""
    if value is None:
        return True
    if _is_elided(value):
        return False
    if isinstance(value, list):
        return not any(_is_elided(item) for item in value)
    return True


def _require(mapping: Any, key: str, context: str) -> Any:
    if not isinstance(mapping, dict) or key not in mapping:
        raise HarnessError("report is missing required field '%s.%s'" % (context, key))
    return mapping[key]


def _number(mapping: Any, key: str) -> Any:
    # Reports are sparse: a zero counter or empty collection is omitted, so an
    # absent key means the default rather than an error.
    if isinstance(mapping, dict) and key in mapping:
        return mapping[key]
    return 0


def _section(mapping: Any, key: str) -> Any:
    if isinstance(mapping, dict) and key in mapping:
        return mapping[key]
    return None


def measure_report(
    report: Dict[str, Any],
    exit_code: int,
    seconds: float,
    report_bytes: int,
    peak_memory_bytes: Optional[int] = None,
) -> Dict[str, Any]:
    analysis = report.get("analysis")
    stats = report.get("stats")
    if analysis is None or stats is None:
        raise HarnessError("report has no analysis/stats section")
    status = report.get("status")
    if status is None:
        raise HarnessError("report has no top-level status")
    coverage = _require(analysis, "coverage", "analysis")
    reachability = report.get("reachability")

    # Capability counts are recorded per kind so a capability that stops being
    # reported at all shows up, not just one whose statuses shift.
    capabilities: Dict[str, Dict[str, Any]] = {}
    for entry in analysis.get("capabilities") or []:
        if not isinstance(entry, dict) or "kind" not in entry:
            continue
        capabilities[entry["kind"]] = {
            "complete": _number(entry, "complete"),
            "partial": _number(entry, "partial"),
            "unsupported": _number(entry, "unsupported"),
        }

    evidence = _section(analysis, "reference_evidence")
    unreachable = _section(reachability, "unreachable_project_assets")
    value_only_reachable = _section(reachability, "value_reference_only_reachable")
    isolated = _section(reachability, "isolated_project_assets")
    editor_only_reachable = _section(reachability, "editor_only_reachable")

    # The version distribution comes from the report, so it covers exactly what was
    # scanned -- including auto-mounted plugin content, which a Content-directory
    # walk would miss.
    versions = dict(analysis.get("file_versions") or {})
    # UE4-format packages are analysed like any other; this distribution says how
    # many of them the scan covered.
    ue4_versions = dict(analysis.get("ue4_file_versions") or {})
    ue4_packages = sum(ue4_versions.values())

    # Only a complete pair can be compared as sets; a budgeted prefix cannot
    # disprove an overlap.
    sets_complete = json_array_complete(unreachable) and json_array_complete(
        value_only_reachable
    )
    overlap = 0
    if sets_complete:
        reachable = set(value_only_reachable or [])
        overlap = sum(1 for item in (unreachable or []) if item in reachable)

    return {
        "exit_code": exit_code,
        "status": status,
        "seconds": round(seconds, 1),
        "report_bytes": report_bytes,
        "peak_memory_bytes": peak_memory_bytes,
        "discovered": _require(stats, "discovered", "stats"),
        "indexed": _require(stats, "indexed", "stats"),
        "failed": _require(stats, "failed", "stats"),
        "assets": _require(analysis, "assets", "analysis"),
        "complete_assets": _require(analysis, "complete_assets", "analysis"),
        "partial_assets": _require(analysis, "partial_assets", "analysis"),
        "unsupported_assets": _require(analysis, "unsupported_assets", "analysis"),
        "scan_failures": _require(analysis, "scan_failures", "analysis"),
        "failures": count_json_array(report.get("failures")),
        "diagnostics": count_json_array(report.get("diagnostics")),
        "mounts": count_json_array(report.get("mounts")),
        "export_bytes_total": _number(coverage, "export_bytes_total"),
        "opaque_bytes": _number(coverage, "opaque_bytes"),
        "opaque_value_bytes": _number(coverage, "opaque_value_bytes"),
        "class_payload_bytes": _number(coverage, "class_payload_bytes"),
        "unattributed_tail_bytes": _number(coverage, "unattributed_tail_bytes"),
        "known_opaque_regions": _number(coverage, "known_opaque_regions"),
        "unclassified_bytes": _number(coverage, "unclassified_bytes"),
        "diagnostic_errors": _number(coverage, "diagnostic_errors"),
        "diagnostic_warnings": _number(coverage, "diagnostic_warnings"),
        "grouped_regions": _require(analysis, "grouped_opaque_regions", "analysis"),
        "grouped_bytes": _require(analysis, "grouped_opaque_bytes", "analysis"),
        "grouped_value_bytes": _number(analysis, "grouped_opaque_value_bytes"),
        "unexplained_partials": _require(
            analysis, "partial_assets_without_explanation", "analysis"
        ),
        "compiled_payload_only_partials": _number(
            analysis, "partial_assets_compiled_payload_only"
        ),
        "capabilities": capabilities,
        "reference_checked_assets": _number(evidence, "checked_assets"),
        "reference_value_packages": _number(evidence, "value_packages"),
        "reference_confirmed": _number(evidence, "confirmed_by_tables"),
        "reference_value_only": _number(evidence, "value_only_packages"),
        "reference_assets_with_value_only": _number(
            evidence, "assets_with_value_only_packages"
        ),
        "unreachable_assets": count_json_array(unreachable),
        "value_only_reachable": count_json_array(value_only_reachable),
        "isolated_assets": count_json_array(isolated),
        "editor_only_reachable": count_json_array(editor_only_reachable),
        "reachability_sets_complete": sets_complete,
        "reachability_overlap": overlap,
        "file_version_ue5": versions,
        "file_version_ue4": ue4_versions,
        "ue4_packages": ue4_packages,
        "engine_releases": dict(analysis.get("engine_releases") or {}),
        "engine_release_unknown": analysis.get("engine_release_unknown") or 0,
        "bytes_read": _number(stats, "bytes_read"),
        "bytes_total": _number(coverage, "bytes_total"),
    }


def check_invariants(result: Dict[str, Any]) -> List[str]:
    """Invariants that must hold for every corpus regardless of the baseline."""
    problems: List[str] = []
    if result["unclassified_bytes"] != 0:
        problems.append(
            "unclassified_bytes is %s; every export byte must be decoded or "
            "classified opaque" % result["unclassified_bytes"]
        )
    # Every discovered file is either indexed or an asset-level failure. There is
    # deliberately no remainder term: one made this hold by construction.
    if result["discovered"] != result["indexed"] + result["failed"]:
        problems.append(
            "scan accounting broken: discovered %s != indexed %s + failed %s"
            % (result["discovered"], result["indexed"], result["failed"])
        )
    if result["assets"] != (
        result["complete_assets"] + result["partial_assets"] + result["unsupported_assets"]
    ):
        problems.append(
            "asset status accounting broken for %s assets" % result["assets"]
        )
    if result["grouped_regions"] != result["known_opaque_regions"]:
        problems.append(
            "grouped opaque regions %s != coverage.known_opaque_regions %s"
            % (result["grouped_regions"], result["known_opaque_regions"])
        )
    if result["grouped_bytes"] != result["opaque_bytes"]:
        problems.append(
            "grouped opaque bytes %s != coverage.opaque_bytes %s"
            % (result["grouped_bytes"], result["opaque_bytes"])
        )
    # Value-level regions (an undecodable property value, a metadata payload) sit
    # inside decoded spans, so they are accounted separately from the export-level
    # regions that partition export bytes; each side must reconcile on its own.
    if result["grouped_value_bytes"] != result["opaque_value_bytes"]:
        problems.append(
            "grouped opaque value bytes %s != coverage.opaque_value_bytes %s"
            % (result["grouped_value_bytes"], result["opaque_value_bytes"])
        )
    if result["exit_code"] != 0 and result["exit_code"] != 2:
        problems.append(
            "unexpected exit code %s; a scan should exit 0 or 2" % result["exit_code"]
        )
    # The two tail buckets are subsets of opaque_bytes covering export tails only,
    # so they can never exceed it; if they do, one of them is double-counting.
    tail_bytes = result["class_payload_bytes"] + result["unattributed_tail_bytes"]
    if tail_bytes > result["opaque_bytes"]:
        problems.append(
            "tail byte split %s exceeds coverage.opaque_bytes %s"
            % (tail_bytes, result["opaque_bytes"])
        )
    if result["unexplained_partials"] != 0:
        problems.append(
            "%s partial asset(s) carry neither a diagnostic code nor a capability "
            "detail; a partial must say what is missing" % result["unexplained_partials"]
        )
    if result["compiled_payload_only_partials"] > result["partial_assets"]:
        problems.append(
            "compiled-payload-only partials %s exceed partial assets %s"
            % (result["compiled_payload_only_partials"], result["partial_assets"])
        )
    # A capability is reported at most once per asset, so its three status counts
    # cannot exceed the asset total; if they do, one asset reported it twice.
    for kind, counts in result["capabilities"].items():
        total = counts["complete"] + counts["partial"] + counts["unsupported"]
        if total > result["assets"]:
            problems.append(
                "capability %s is reported by %s assets, more than the %s scanned"
                % (kind, total, result["assets"])
            )
    if result["reference_checked_assets"] > result["assets"]:
        problems.append(
            "reference cross-check ran on %s assets, more than the %s scanned"
            % (result["reference_checked_assets"], result["assets"])
        )
    if result["reference_confirmed"] > result["reference_value_packages"]:
        problems.append(
            "confirmed value packages %s exceed the %s found"
            % (result["reference_confirmed"], result["reference_value_packages"])
        )
    if result["reference_assets_with_value_only"] > result["reference_checked_assets"]:
        problems.append(
            "%s assets carry value-only packages but only %s were checked"
            % (result["reference_assets_with_value_only"], result["reference_checked_assets"])
        )
    # The two sides of the same fact: neither can be zero while the other is not.
    if (result["reference_value_only"] == 0) != (
        result["reference_assets_with_value_only"] == 0
    ):
        problems.append(
            "value-only accounting disagrees: %s package(s) across %s asset(s)"
            % (result["reference_value_only"], result["reference_assets_with_value_only"])
        )
    if result["value_only_reachable"] > 0 and result["reference_value_only"] == 0:
        problems.append(
            "%s package(s) are value-reachable while no asset reports a value-only "
            "package" % result["value_only_reachable"]
        )
    if result["reachability_sets_complete"] and result["reachability_overlap"] != 0:
        problems.append(
            "%s package(s) are both value-reachable and unreachable; the second "
            "walk did not subtract the first" % result["reachability_overlap"]
        )
    if (
        not result["file_version_ue5"]
        and not result["file_version_ue4"]
        and result["complete_assets"] + result["partial_assets"] > 0
    ):
        problems.append(
            "no FileVersionUE4 or FileVersionUE5 distribution reported; the scan cannot state which "
            "version gates it exercised"
        )
    return problems


def compare_with_baseline(result: Dict[str, Any], baseline: Dict[str, Any]) -> List[str]:
    """Regressions are one-directional: evidence may improve, never degrade."""
    problems: List[str] = []
    for key in ("exit_code", "discovered", "indexed", "assets", "unsupported_assets"):
        if result[key] != baseline[key]:
            problems.append("%s changed: %s -> %s" % (key, baseline[key], result[key]))
    # Status is ordered evidence: a report moving towards `complete` is the
    # improvement this harness exists to allow, so only the other direction fails.
    before = STATUS_RANK.get(str(baseline["status"]))
    after = STATUS_RANK.get(str(result["status"]))
    if before is None or after is None:
        problems.append(
            "status is not a report status: %s -> %s" % (baseline["status"], result["status"])
        )
    elif after > before:
        problems.append(
            "status degraded: %s -> %s" % (baseline["status"], result["status"])
        )
    if result["failed"] > baseline["failed"]:
        problems.append("failed assets rose: %s -> %s" % (baseline["failed"], result["failed"]))
    if result["complete_assets"] < baseline["complete_assets"]:
        problems.append(
            "complete assets fell: %s -> %s"
            % (baseline["complete_assets"], result["complete_assets"])
        )
    # Opaque bytes as a whole are allowed to move either way: correctly classifying
    # a payload that used to be *misread* as properties raises them, which is an
    # improvement. What may never rise is the part the decoder cannot attribute,
    # or the number of errors it raises.
    if result["unattributed_tail_bytes"] > baseline["unattributed_tail_bytes"]:
        problems.append(
            "unattributed tail bytes rose: %s -> %s"
            % (baseline["unattributed_tail_bytes"], result["unattributed_tail_bytes"])
        )
    if result["diagnostic_errors"] > baseline["diagnostic_errors"]:
        problems.append(
            "diagnostic errors rose: %s -> %s"
            % (baseline["diagnostic_errors"], result["diagnostic_errors"])
        )
    # Losing a mount means losing whole content roots from the scan.
    if result["mounts"] < baseline["mounts"]:
        problems.append("mounts fell: %s -> %s" % (baseline["mounts"], result["mounts"]))
    # More unreachable assets means the reference graph got weaker, which is how a
    # lost edge kind shows up: the assets are still indexed, just no longer reached.
    if result["unreachable_assets"] > baseline["unreachable_assets"]:
        problems.append(
            "unreachable project assets rose: %s -> %s"
            % (baseline["unreachable_assets"], result["unreachable_assets"])
        )
    if result["reference_checked_assets"] < baseline["reference_checked_assets"]:
        problems.append(
            "reference cross-check coverage fell: %s -> %s asset(s)"
            % (baseline["reference_checked_assets"], result["reference_checked_assets"])
        )
    if result["value_only_reachable"] < baseline["value_only_reachable"]:
        problems.append(
            "value-reachable packages fell: %s -> %s"
            % (baseline["value_only_reachable"], result["value_only_reachable"])
        )
    # A UE4-format package that stops being analysed loses its evidence and edges.
    if "ue4_packages" in baseline and result["ue4_packages"] < baseline["ue4_packages"]:
        problems.append(
            "UE4-format packages analysed fell: %s -> %s"
            % (baseline["ue4_packages"], result["ue4_packages"])
        )
    # A capability disappearing from the histogram means a whole class of evidence
    # stopped being reported, even if every other count holds.
    for kind in baseline.get("capabilities") or {}:
        if kind not in result["capabilities"]:
            problems.append("capability %s is no longer reported by any asset" % kind)
    # Version coverage is the only statement of which gates real assets exercise,
    # so a version disappearing from the distribution is lost coverage even if
    # every other count improves.
    for key, label in (("file_version_ue4", "FileVersionUE4"), ("file_version_ue5", "FileVersionUE5")):
        for version, before_count in (baseline.get(key) or {}).items():
            now = result[key].get(version, 0)
            if now < before_count:
                problems.append(
                    "%s %s coverage fell: %s -> %s package(s)"
                    % (label, version, before_count, now)
                )
    # The saving release distinguishes 5.7–5.9 and 5.2 from 5.3, which the file
    # versions cannot; a release dropping out of the scan is lost coverage.
    if "engine_releases" in baseline:
        for release, before_count in baseline["engine_releases"].items():
            now = (result.get("engine_releases") or {}).get(release, 0)
            if now < before_count:
                problems.append(
                    "engine release %s coverage fell: %s -> %s package(s)"
                    % (release, before_count, now)
                )
    return problems


def performance_warnings(result: Dict[str, Any], baseline: Dict[str, Any]) -> List[str]:
    """Time and peak memory against the baseline. Both depend on the machine, so
    these are reported and never fail a run."""
    warnings: List[str] = []
    old_seconds = baseline.get("seconds")
    new_seconds = result.get("seconds")
    if (
        old_seconds is not None
        and new_seconds is not None
        and old_seconds >= PERFORMANCE_MIN_SECONDS
        and new_seconds > PERFORMANCE_RATIO * old_seconds
    ):
        warnings.append(
            "scan time %ss -> %ss (x%.2f)"
            % (old_seconds, new_seconds, new_seconds / old_seconds)
        )
    old_memory = baseline.get("peak_memory_bytes")
    new_memory = result.get("peak_memory_bytes")
    if (
        old_memory
        and new_memory is not None
        and old_memory >= PERFORMANCE_MIN_MEMORY_BYTES
        and new_memory - old_memory >= PERFORMANCE_MIN_MEMORY_DELTA
        and new_memory > PERFORMANCE_RATIO * old_memory
    ):
        warnings.append(
            "peak memory %.2f GB -> %.2f GB (x%.2f)"
            % (old_memory / 2**30, new_memory / 2**30, new_memory / old_memory)
        )
    return warnings


def best_cold_measurement(
    runs: Sequence["tuple[float, Optional[int]]"],
) -> "tuple[float, Optional[int]]":
    """The minimum wall time and the minimum known peak memory over repeated cold
    scans: the fastest and leanest run is the one least disturbed by the machine."""
    peaks = [peak for _, peak in runs if peak is not None]
    return min(seconds for seconds, _ in runs), (min(peaks) if peaks else None)


def first_report_difference(cold: Any, warm: Any) -> Optional[str]:
    """JSON path of the first difference between a cold and a warm report, ignoring
    the top-level `stats` object (cache hits, misses and bytes read differ by
    design), or None when they are equal."""
    cold = {key: value for key, value in cold.items() if key != "stats"}
    warm = {key: value for key, value in warm.items() if key != "stats"}
    return _first_difference(cold, warm, "$")


def _first_difference(cold: Any, warm: Any, path: str) -> Optional[str]:
    if isinstance(cold, dict) and isinstance(warm, dict):
        for key in sorted(set(cold) | set(warm)):
            child = "%s.%s" % (path, key)
            if key not in warm:
                return "%s (only in the cold report)" % child
            if key not in cold:
                return "%s (only in the warm report)" % child
            found = _first_difference(cold[key], warm[key], child)
            if found is not None:
                return found
        return None
    if isinstance(cold, list) and isinstance(warm, list):
        for index, (left, right) in enumerate(zip(cold, warm)):
            found = _first_difference(left, right, "%s[%d]" % (path, index))
            if found is not None:
                return found
        if len(cold) != len(warm):
            return "%s (length %d != %d)" % (path, len(cold), len(warm))
        return None
    if cold != warm or type(cold) is not type(warm):
        return path
    return None


def corpus_name(target: str) -> str:
    """Independent of run order, safe as a directory name even for reserved names."""
    identity = os.path.normcase(os.path.realpath(target))
    return hashlib.sha256(os.fsencode(identity)).hexdigest()


def _unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise HarnessError("ambiguous baseline: duplicate key %s" % key)
        result[key] = value
    return result


def read_baseline(path: str) -> Optional[Dict[str, Any]]:
    if os.path.islink(path) or (os.path.exists(path) and not os.path.isfile(path)):
        raise HarnessError("baseline must be a regular file: %s" % path)
    try:
        with open(path, "r", encoding="utf-8-sig") as handle:
            document = json.load(handle, object_pairs_hook=_unique_keys)
    except FileNotFoundError:
        return None
    except (OSError, ValueError) as error:
        raise HarnessError("cannot read baseline %s: %s" % (path, error)) from error
    if not isinstance(document, dict) or document.get("format") != "cc-uax-corpus-v2":
        raise HarnessError(
            "unrecognized or legacy baseline; leaf names cannot identify the original "
            "corpora. Preserve it and rerun the original build's binary with this "
            "harness in a fresh --output-dir before comparing changes"
        )
    entries = document.get("corpora")
    if not isinstance(entries, dict) or not entries:
        raise HarnessError("baseline is missing corpus entries")
    for key, entry in entries.items():
        if len(key) != 64 or any(c not in "0123456789abcdef" for c in key):
            raise HarnessError("invalid corpus identity in baseline: %s" % key)
        try:
            problems = check_invariants(entry) + compare_with_baseline(entry, entry)
            performance_warnings(entry, entry)
        except (AttributeError, KeyError, TypeError, ValueError) as error:
            raise HarnessError("invalid baseline entry %s: %s" % (key, error)) from error
        if problems:
            raise HarnessError("invalid baseline entry %s: %s" % (key, problems[0]))
    return entries


def write_baseline(
    path: str, results: Dict[str, Any], previous: Optional[Dict[str, Any]] = None
) -> None:
    # Serialize the compare-and-replace only. Independent scans never share
    # reports or scratch files, and a stale writer cannot overwrite a newer run.
    lock = path + ".lock"
    try:
        handle = open(lock, "x", encoding="utf-8")
    except FileExistsError as error:
        raise HarnessError("baseline update already locked: %s" % lock) from error
    try:
        with handle:
            handle.write(str(os.getpid()))
        if read_baseline(path) != previous:
            raise HarnessError("baseline changed while scanning; rerun before updating")
        merged = dict(previous or {})
        merged.update(results)
        with tempfile.TemporaryDirectory(dir=os.path.dirname(path)) as staging:
            temp = os.path.join(staging, "baseline.json")
            with open(temp, "w", encoding="utf-8", newline="\n") as handle:
                json.dump({"format": "cc-uax-corpus-v2", "corpora": merged}, handle, indent=2)
                handle.write("\n")
                handle.flush()
                os.fsync(handle.fileno())
            if previous is None:
                os.link(temp, path)
            else:
                os.replace(temp, path)
    finally:
        os.remove(lock)


def build_release_binary() -> str:
    sys.stdout.flush()
    status = subprocess.call(
        ["cargo", "build", "--workspace", "--release", "--locked"], cwd=REPO_ROOT
    )
    if status != 0:
        raise HarnessError("cargo build failed with exit code %d" % status)
    # Honour a redirected target directory (CARGO_TARGET_DIR, config.toml).
    completed = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=REPO_ROOT,
        stdout=subprocess.PIPE,
        check=False,
    )
    if completed.returncode != 0:
        raise HarnessError("cargo metadata failed with exit code %d" % completed.returncode)
    metadata = json.loads(completed.stdout.decode("utf-8"))
    exe = "cc-uax.exe" if os.name == "nt" else "cc-uax"
    path = os.path.join(metadata["target_directory"], "release", exe)
    if not os.path.exists(path):
        raise HarnessError("release binary not found at %s" % path)
    return path


def _windows_peak_working_set(proc: "subprocess.Popen[Any]") -> Optional[int]:
    """`PeakWorkingSetSize` of an exited child, read from its still-open handle."""
    try:
        import ctypes
        from ctypes import wintypes

        names = (
            "PeakWorkingSetSize",
            "WorkingSetSize",
            "QuotaPeakPagedPoolUsage",
            "QuotaPagedPoolUsage",
            "QuotaPeakNonPagedPoolUsage",
            "QuotaNonPagedPoolUsage",
            "PagefileUsage",
            "PeakPagefileUsage",
        )

        class ProcessMemoryCounters(ctypes.Structure):
            _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
                (name, ctypes.c_size_t) for name in names
            ]

        counters = ProcessMemoryCounters()
        counters.cb = ctypes.sizeof(counters)
        read = ctypes.WinDLL("kernel32").K32GetProcessMemoryInfo
        read.argtypes = [
            wintypes.HANDLE,
            ctypes.POINTER(ProcessMemoryCounters),
            wintypes.DWORD,
        ]
        read.restype = wintypes.BOOL
        if not read(int(proc._handle), ctypes.byref(counters), counters.cb):  # type: ignore[attr-defined]
            return None
        return int(counters.PeakWorkingSetSize)
    except Exception:
        return None


def run_measured(command: Sequence[str]) -> "tuple[int, float, Optional[int]]":
    """Runs `command` and returns its exit code, wall time and peak resident memory
    in bytes. The memory is None wherever the platform cannot say; that is never an
    error."""
    sys.stdout.flush()
    started = time.monotonic()
    proc = subprocess.Popen(list(command))
    peak: Optional[int] = None
    if os.name == "nt":
        proc.wait()
        seconds = time.monotonic() - started
        peak = _windows_peak_working_set(proc)
        return proc.returncode, seconds, peak
    try:
        _, status, usage = os.wait4(proc.pid, 0)
        proc.returncode = os.waitstatus_to_exitcode(status)
        # Linux reports KiB, macOS bytes.
        peak = int(usage.ru_maxrss) * (1 if sys.platform == "darwin" else 1024)
    except Exception:
        proc.wait()
    return proc.returncode, time.monotonic() - started, peak


def _project_command(
    binary: str, target: str, cache_path: str, report_path: str
) -> List[str]:
    return [
        binary,
        "project",
        target,
        "--cache-file",
        cache_path,
        "--compact",
        "--output",
        report_path,
    ]


def _read_report(path: str, target: str, exit_code: int) -> Dict[str, Any]:
    if exit_code not in (0, 2):
        raise HarnessError("scan of %s failed (exit code %d)" % (target, exit_code))
    if not os.path.exists(path):
        raise HarnessError(
            "no report was written for %s (exit code %d)" % (target, exit_code)
        )
    with open(path, "r", encoding="utf-8-sig") as handle:
        return json.load(handle)


def measure_project(
    binary: str,
    target: str,
    report_path: str,
    scratch: str,
    warm_report_path: Optional[str],
    repeat: int = 1,
) -> "tuple[Dict[str, Any], List[str]]":
    """Scans `target` cold `repeat` times, each into a fresh cache file, keeping the
    best time and peak memory, and, unless `warm_report_path` is None, once more
    warm. Returns the measurement and the cold-repeat and warm-check problems."""
    problems: List[str] = []
    runs: List["tuple[float, Optional[int]]"] = []
    report: Dict[str, Any] = {}
    exit_code = 0
    for attempt in range(repeat):
        cache_path = os.path.join(scratch, "cold-%d.sqlite" % attempt)
        path = report_path if attempt == 0 else "%s.repeat%d" % (report_path, attempt)
        # Exit code 2 is an expected outcome (a hard scan failure still writes a
        # report), so only the invariant judges the exit code.
        run_exit, run_seconds, run_peak = run_measured(
            _project_command(binary, target, cache_path, path)
        )
        run_report = _read_report(path, target, run_exit)
        runs.append((run_seconds, run_peak))
        if attempt == 0:
            report, exit_code = run_report, run_exit
            continue
        os.remove(path)
        if run_exit != exit_code:
            problems.append(
                "cold repeat %d exit code %s differs from the first run %s"
                % (attempt + 1, run_exit, exit_code)
            )
        difference = first_report_difference(report, run_report)
        if difference is not None:
            problems.append(
                "cold repeat %d report differs from the first run at %s"
                % (attempt + 1, difference)
            )
    seconds, peak = best_cold_measurement(runs)
    try:
        result = measure_report(
            report, exit_code, seconds, os.path.getsize(report_path), peak
        )
    except HarnessError as error:
        raise HarnessError("%s (target %s)" % (error, target))

    if warm_report_path is not None:
        warm_exit, _, _ = run_measured(
            _project_command(binary, target, cache_path, warm_report_path)
        )
        warm = _read_report(warm_report_path, target, warm_exit)
        if warm_exit != exit_code:
            problems.append(
                "warm-cache exit code %s differs from the cold one %s"
                % (warm_exit, exit_code)
            )
        difference = first_report_difference(report, warm)
        if difference is not None:
            problems.append(
                "warm-cache report differs from the cold one at %s" % difference
            )
        misses = _number(warm.get("stats"), "cache_misses")
        if misses != 0:
            problems.append("warm-cache run had %s cache miss(es), expected 0" % misses)
    return result, problems


def _sorted_distribution(distribution: Dict[str, Any]) -> str:
    return " ".join(
        "%s=%s" % (key, distribution[key]) for key in sorted(distribution, key=int)
    )


def print_summary(name: str, result: Dict[str, Any]) -> None:
    print(
        "  exit=%s status=%s indexed=%s unsupported=%s failed=%s opaque_regions=%s "
        "report=%s bytes  (%ss)"
        % (
            result["exit_code"],
            result["status"],
            result["indexed"],
            result["unsupported_assets"],
            result["failed"],
            result["known_opaque_regions"],
            result["report_bytes"],
            result["seconds"],
        )
    )
    # Version coverage is corpus evidence in its own right: it records which gates
    # this run exercised, and by omission which remain untested by any real asset.
    print(
        "  mounts=%s FileVersionUE5: %s"
        % (result["mounts"], _sorted_distribution(result["file_version_ue5"]))
    )
    # Says whether `partial` means missing evidence on this corpus, and how much
    # of the reference graph rests on value-level rather than linker-table edges.
    print(
        "  partial=%s (compiled-payload-only=%s)  value_only_packages=%s across %s "
        "asset(s)  value_reachable=%s  unreachable=%s"
        % (
            result["partial_assets"],
            result["compiled_payload_only_partials"],
            result["reference_value_only"],
            result["reference_assets_with_value_only"],
            result["value_only_reachable"],
            result["unreachable_assets"],
        )
    )
    print(
        "  ue4_packages=%s (FileVersionUE4: %s)  bytes_read=%s of bytes_total=%s"
        % (
            result["ue4_packages"],
            _sorted_distribution(result["file_version_ue4"]),
            result["bytes_read"],
            result["bytes_total"],
        )
    )
    peak = result.get("peak_memory_bytes")
    releases = result["engine_releases"]
    print(
        "  peak=%s GB  isolated=%s  editor_only_reachable=%s  engine releases: %s  "
        "unknown=%s"
        % (
            "n/a" if peak is None else "%.2f" % (peak / 2**30),
            result["isolated_assets"],
            result["editor_only_reachable"],
            ", ".join(
                "%s=%s" % (key, releases[key])
                for key in sorted(
                    releases, key=lambda release: tuple(int(p) for p in release.split("."))
                )
            ),
            result["engine_release_unknown"],
        )
    )


def _positive_int(text: str) -> int:
    value = int(text)
    if value < 1:
        raise argparse.ArgumentTypeError("must be at least 1")
    return value


def parse_args(argv: Optional[Sequence[str]]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Real-corpus acceptance harness for cc-uax."
    )
    parser.add_argument(
        "project",
        nargs="+",
        metavar="PROJECT",
        help="UE project root, .uproject file, or Content directory",
    )
    parser.add_argument(
        "--output-dir",
        default=os.path.join(tempfile.gettempdir(), "cc-uax-corpus"),
        help="where reports and the baseline are written (default: %(default)s)",
    )
    parser.add_argument(
        "--update-baseline",
        action="store_true",
        help="update the selected baseline entries instead of comparing",
    )
    parser.add_argument(
        "--repeat",
        type=_positive_int,
        default=1,
        metavar="N",
        help="run each cold scan N times and keep the minimum time and peak memory "
        "(default: %(default)s)",
    )
    parser.add_argument(
        "--no-warm-check",
        action="store_true",
        help="skip the second, warm-cache run that must reproduce the cold report",
    )
    return parser.parse_args(argv)


def run(args: argparse.Namespace) -> int:
    os.makedirs(args.output_dir, exist_ok=True)
    baseline_path = os.path.join(args.output_dir, "baseline.json")
    baseline = read_baseline(baseline_path)
    targets = {}
    for target in args.project:
        if not os.path.exists(target):
            raise HarnessError("corpus not found: %s" % target)
        name = corpus_name(target)
        if name in targets:
            raise HarnessError("duplicate corpus: %s" % target)
        targets[name] = target
    binary = build_release_binary()
    run_dir = tempfile.mkdtemp(prefix="run-", dir=args.output_dir)
    print("cc-uax: %s" % binary)
    print("output: %s" % run_dir)
    print("")

    results: Dict[str, Dict[str, Any]] = {}
    warm_problems: Dict[str, List[str]] = {}
    for name, target in targets.items():
        directory = os.path.join(run_dir, name)
        os.mkdir(directory)
        report_path = os.path.join(directory, "cold.json")
        warm_path = None if args.no_warm_check else os.path.join(directory, "warm.json")
        print("scanning %s (%s) ..." % (target, name))
        with tempfile.TemporaryDirectory(prefix="cache-", dir=directory) as scratch:
            result, warm_problems[name] = measure_project(
                binary, target, report_path, scratch, warm_path, args.repeat
            )
        results[name] = result
        print_summary(name, result)

    print("")
    ok = True
    for name, result in results.items():
        problems = check_invariants(result) + warm_problems[name]
        for problem in problems:
            print("  INVARIANT  %s : %s" % (name, problem))
        if problems:
            ok = False

    if args.update_baseline or baseline is None:
        if not ok:
            raise HarnessError("refusing to record a baseline that violates an invariant")
        write_baseline(baseline_path, results, baseline)
        print("baseline recorded at %s" % baseline_path)
        return 0

    for name, result in results.items():
        if name not in baseline:
            print(
                "  NEW        %s : not in the baseline; rerun with --update-baseline "
                "to record it" % name
            )
            continue
        try:
            problems = compare_with_baseline(result, baseline[name])
        except KeyError as error:
            raise HarnessError(
                "baseline entry %s is missing required field %s" % (name, error)
            )
        for problem in problems:
            print("  REGRESSION %s : %s" % (name, problem))
        if problems:
            ok = False
        for warning in performance_warnings(result, baseline[name]):
            print("  PERF       %s : %s" % (name, warning))

    if not ok:
        print("")
        print("corpus acceptance FAILED")
        return 1
    print("corpus acceptance passed")
    return 0


def main(argv: Optional[Sequence[str]] = None) -> int:
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(errors="backslashreplace")
    args = parse_args(argv)
    try:
        return run(args)
    except (HarnessError, OSError, ValueError) as error:
        sys.stdout.flush()
        print("error: %s" % error, file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
