#!/usr/bin/env python3
"""Real-corpus acceptance harness for cc-uax.

Scans real UE projects with a release build of cc-uax and records the numbers that
ordinary workspace tests cannot cover: exit code, report status, scan accounting,
unsupported-package counts, opaque-region totals and their attribution, byte
conservation, whether every partial asset explains itself, the mount count, the
FileVersionUE5 distribution the scan actually covered, and rendered report size.

The version distribution is read from the report rather than by walking Content,
so it reflects exactly what was scanned, including auto-mounted plugin roots.

Reports are rendered with --max-output-bytes: the harness only reads aggregate
numbers. The top-level skeleton that budgeting always preserves is exactly what is
measured here.

The first run writes a baseline. Later runs compare against it and fail on any
regression, so a decoder change that silently loses evidence or reclassifies
packages is caught against real assets.

This is deliberately not a Cargo workspace member (see CLAUDE.md): corpora live
outside the repository, so corpus paths are arguments and every generated report
and baseline is written to --output-dir, which defaults to a directory under the
OS temp dir. Nothing corpus-specific is written into the repository.

Usage:
    python tools/corpus_acceptance.py PROJECT [PROJECT ...] [--output-dir DIR]
                                      [--update-baseline]

PROJECT is a UE project root, a .uproject file, or a Content directory.
--output-dir is where reports and the baseline are written (default
<temp>/cc-uax-corpus). --update-baseline overwrites the baseline with this run's
numbers instead of comparing against it.

Examples:
    python tools/corpus_acceptance.py D:/Work/StackOBot D:/Work/Vehicle_58
    python tools/corpus_acceptance.py D:/Work/StackOBot --update-baseline

Exit status: 0 when the run passed or a baseline was recorded, 1 on an invariant
or regression failure or a fatal error.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import time
from typing import Any, Dict, List, Optional, Sequence

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# The harness reads aggregate numbers only, so it renders with a budget: the
# top-level skeleton (status, stats, analysis, coverage) is always preserved while
# the per-asset inventory is elided.
#
# The per-asset reconciliation is not lost: the report publishes the grouped opaque
# totals and the unexplained-partial count in `analysis`.
METRICS_BUDGET_BYTES = 1000000

ELIDED = "@elided"
STATUS_RANK = {"complete": 0, "partial": 1, "unsupported": 2}


class HarnessError(Exception):
    pass


def _is_elided(item: Any) -> bool:
    return isinstance(item, dict) and ELIDED in item


def count_json_array(value: Any) -> int:
    """A budgeted array keeps its leading entries followed by an `{"@elided": N}`
    marker, so a raw element count understates the real total.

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
    report: Dict[str, Any], exit_code: int, seconds: float, report_bytes: int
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

    # The version distribution comes from the report, so it covers exactly what was
    # scanned -- including auto-mounted plugin content, which a Content-directory
    # walk would miss.
    versions = dict(analysis.get("file_versions") or {})
    # UE4-format packages stay unsupported but contribute their linker reference
    # tables; this distribution says how many of them did.
    ue4_versions = dict(analysis.get("ue4_file_versions") or {})
    ue4_reference_packages = sum(ue4_versions.values())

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
        "reachability_sets_complete": sets_complete,
        "reachability_overlap": overlap,
        "file_version_ue5": versions,
        "file_version_ue4": ue4_versions,
        "ue4_reference_packages": ue4_reference_packages,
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
    # Reference tables are only read for packages the analysis does not target.
    if result["ue4_reference_packages"] > result["unsupported_assets"]:
        problems.append(
            "%s UE4-format packages report reference tables, more than the %s "
            "unsupported assets"
            % (result["ue4_reference_packages"], result["unsupported_assets"])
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
    if len(result["file_version_ue5"]) == 0 and result["assets"] > 0:
        problems.append(
            "no FileVersionUE5 distribution reported; the scan cannot state which "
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
    # A UE4-format package whose tables stop being read loses all of its edges.
    if (
        "ue4_reference_packages" in baseline
        and result["ue4_reference_packages"] < baseline["ue4_reference_packages"]
    ):
        problems.append(
            "UE4-format packages with reference tables fell: %s -> %s"
            % (baseline["ue4_reference_packages"], result["ue4_reference_packages"])
        )
    # A capability disappearing from the histogram means a whole class of evidence
    # stopped being reported, even if every other count holds.
    for kind in baseline.get("capabilities") or {}:
        if kind not in result["capabilities"]:
            problems.append("capability %s is no longer reported by any asset" % kind)
    # Version coverage is the only statement of which gates real assets exercise,
    # so a version disappearing from the distribution is lost coverage even if
    # every other count improves.
    for version, before_count in (baseline.get("file_version_ue5") or {}).items():
        now = result["file_version_ue5"].get(version, 0)
        if now < before_count:
            problems.append(
                "FileVersionUE5 %s coverage fell: %s -> %s package(s)"
                % (version, before_count, now)
            )
    return problems


def _split_path(path: str):
    stripped = path.rstrip("/\\")
    return os.path.split(stripped)


def corpus_name(target: str, taken: Any) -> str:
    """Names key the baseline and the report files, so a leaf like `trunk` shared
    by two corpora must not silently overwrite the other. Qualify with parent
    directories until the name is unique."""
    parent, leaf = _split_path(target)
    parts = [os.path.splitext(leaf)[0]]
    while "-".join(parts) in taken and parent:
        parent, leaf = _split_path(parent)
        if not leaf:
            break
        parts.insert(0, leaf)
    name = "-".join(parts)
    if name in taken:
        raise HarnessError("cannot derive a unique name for %s" % target)
    return name


def read_baseline(path: str) -> Dict[str, Any]:
    with open(path, "r", encoding="utf-8-sig") as handle:
        return json.load(handle)


def write_baseline(path: str, results: Dict[str, Any]) -> None:
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        json.dump(results, handle, indent=2)
        handle.write("\n")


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


def measure_project(binary: str, target: str, report_path: str) -> Dict[str, Any]:
    started = time.monotonic()
    # Exit code 2 is an expected outcome (a hard scan failure still writes a
    # report), so only the invariant judges the exit code.
    sys.stdout.flush()
    exit_code = subprocess.call(
        [
            binary,
            "project",
            target,
            "--no-cache",
            "--compact",
            "--max-output-bytes",
            str(METRICS_BUDGET_BYTES),
            "--output",
            report_path,
        ]
    )
    seconds = time.monotonic() - started

    if not os.path.exists(report_path):
        raise HarnessError(
            "no report was written for %s (exit code %d)" % (target, exit_code)
        )
    with open(report_path, "r", encoding="utf-8-sig") as handle:
        report = json.load(handle)
    try:
        return measure_report(report, exit_code, seconds, os.path.getsize(report_path))
    except HarnessError as error:
        raise HarnessError("%s (target %s)" % (error, target))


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
        "  ue4_reference_packages=%s (FileVersionUE4: %s)  bytes_read=%s of bytes_total=%s"
        % (
            result["ue4_reference_packages"],
            _sorted_distribution(result["file_version_ue4"]),
            result["bytes_read"],
            result["bytes_total"],
        )
    )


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
        help="overwrite the baseline with this run's numbers instead of comparing",
    )
    return parser.parse_args(argv)


def run(args: argparse.Namespace) -> int:
    binary = build_release_binary()
    os.makedirs(args.output_dir, exist_ok=True)
    baseline_path = os.path.join(args.output_dir, "baseline.json")
    print("cc-uax: %s" % binary)
    print("output: %s" % args.output_dir)
    print("")

    results: Dict[str, Dict[str, Any]] = {}
    for target in args.project:
        if not os.path.exists(target):
            raise HarnessError("corpus not found: %s" % target)
        name = corpus_name(target, results)
        report_path = os.path.join(args.output_dir, "%s.json" % name)
        print("scanning %s ..." % name)
        result = measure_project(binary, target, report_path)
        results[name] = result
        print_summary(name, result)

    print("")
    ok = True
    for name, result in results.items():
        problems = check_invariants(result)
        for problem in problems:
            print("  INVARIANT  %s : %s" % (name, problem))
        if problems:
            ok = False

    if args.update_baseline or not os.path.exists(baseline_path):
        if not ok:
            raise HarnessError("refusing to record a baseline that violates an invariant")
        write_baseline(baseline_path, results)
        print("baseline recorded at %s" % baseline_path)
        return 0

    baseline = read_baseline(baseline_path)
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
    except HarnessError as error:
        sys.stdout.flush()
        print("error: %s" % error, file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
