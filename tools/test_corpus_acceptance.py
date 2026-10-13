#!/usr/bin/env python3
import copy
import json
import os
import tempfile
import unittest

import corpus_acceptance as harness


def sparse_report():
    return {
        "status": "partial",
        "inventory": [
            {
                "path": "/Game/A",
                "status": "complete",
                "analysis": {"diagnostics": [{"code": "nested"}] * 7},
            }
        ],
        "stats": {"discovered": 10, "indexed": 9, "failed": 1},
        "analysis": {
            "assets": 9,
            "complete_assets": 6,
            "partial_assets": 2,
            "unsupported_assets": 1,
            "scan_failures": 1,
            "grouped_opaque_regions": 0,
            "grouped_opaque_bytes": 0,
            "partial_assets_without_explanation": 0,
            "coverage": {},
            "capabilities": [
                {"kind": "reference_tables", "complete": 5, "partial": 1},
                {"status": "complete"},
            ],
            "file_versions": {"1018": 4, "1004": 2},
            "ue4_file_versions": {"522": 1},
        },
        "failures": [{"path": "/Game/Bad"}, {"@elided": 4}],
        "diagnostics": [{"code": "top"}],
        "mounts": [{"name": "Game"}, {"name": "Plug"}],
    }


def measure(report=None):
    return harness.measure_report(report or sparse_report(), 0, 1.26, 1234)


def good_result():
    result = measure()
    result["reference_value_only"] = 0
    return result


class CountingTests(unittest.TestCase):
    def test_none_is_zero_and_complete(self):
        self.assertEqual(harness.count_json_array(None), 0)
        self.assertTrue(harness.json_array_complete(None))

    def test_elided_marker_counts_its_total(self):
        value = ["a", {"@elided": 5}, "b"]
        self.assertEqual(harness.count_json_array(value), 7)
        self.assertFalse(harness.json_array_complete(value))
        self.assertTrue(harness.json_array_complete(["a", "b"]))

    def test_elided_dict_stands_for_whole_collection(self):
        self.assertEqual(harness.count_json_array({"@elided": 9}), 9)
        self.assertFalse(harness.json_array_complete({"@elided": 9}))


class MeasureReportTests(unittest.TestCase):
    def test_absent_counters_default_to_zero(self):
        result = measure()
        for key in (
            "export_bytes_total",
            "opaque_bytes",
            "unclassified_bytes",
            "diagnostic_errors",
            "grouped_value_bytes",
            "compiled_payload_only_partials",
            "reference_checked_assets",
            "unreachable_assets",
            "value_only_reachable",
            "bytes_read",
            "bytes_total",
        ):
            self.assertEqual(result[key], 0, key)

    def test_scalars_and_arrays(self):
        result = measure()
        self.assertEqual(result["status"], "partial")
        self.assertEqual(result["seconds"], 1.3)
        self.assertEqual(result["report_bytes"], 1234)
        self.assertEqual(result["failures"], 5)
        self.assertEqual(result["mounts"], 2)

    def test_nested_diagnostics_are_not_the_top_level_one(self):
        self.assertEqual(measure()["diagnostics"], 1)

    def test_capabilities_histogram(self):
        self.assertEqual(
            measure()["capabilities"],
            {"reference_tables": {"complete": 5, "partial": 1, "unsupported": 0}},
        )

    def test_file_versions(self):
        result = measure()
        self.assertEqual(result["file_version_ue5"], {"1018": 4, "1004": 2})
        self.assertEqual(result["file_version_ue4"], {"522": 1})
        self.assertEqual(result["ue4_reference_packages"], 1)

    def test_reachability_elided_and_overlap(self):
        report = sparse_report()
        report["reachability"] = {
            "unreachable_project_assets": ["/A", "/B", {"@elided": 3}],
            "value_reference_only_reachable": ["/B"],
        }
        result = measure(report)
        self.assertEqual(result["unreachable_assets"], 5)
        self.assertEqual(result["value_only_reachable"], 1)
        self.assertFalse(result["reachability_sets_complete"])
        self.assertEqual(result["reachability_overlap"], 0)

        report["reachability"]["unreachable_project_assets"] = ["/A", "/B"]
        result = measure(report)
        self.assertTrue(result["reachability_sets_complete"])
        self.assertEqual(result["reachability_overlap"], 1)

    def test_key_order_starts_with_run_metadata(self):
        keys = list(measure())
        self.assertEqual(keys[:4], ["exit_code", "status", "seconds", "report_bytes"])
        self.assertEqual(keys[-2:], ["bytes_read", "bytes_total"])

    def test_missing_required_field_is_named(self):
        report = sparse_report()
        del report["stats"]["failed"]
        with self.assertRaises(harness.HarnessError) as caught:
            measure(report)
        self.assertIn("stats.failed", str(caught.exception))


class InvariantTests(unittest.TestCase):
    def violation(self, **changes):
        result = good_result()
        result.update(changes)
        return harness.check_invariants(result)

    def test_clean_result_passes(self):
        self.assertEqual(harness.check_invariants(good_result()), [])

    def test_unclassified_bytes(self):
        problems = self.violation(unclassified_bytes=3)
        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith("unclassified_bytes is 3"))

    def test_scan_accounting(self):
        problems = self.violation(discovered=11)
        self.assertEqual(
            problems,
            ["scan accounting broken: discovered 11 != indexed 9 + failed 1"],
        )

    def test_grouped_bytes_mismatch(self):
        problems = self.violation(grouped_bytes=5)
        self.assertEqual(
            problems, ["grouped opaque bytes 5 != coverage.opaque_bytes 0"]
        )

    def test_exit_code(self):
        problems = self.violation(exit_code=3)
        self.assertEqual(
            problems, ["unexpected exit code 3; a scan should exit 0 or 2"]
        )
        self.assertEqual(self.violation(exit_code=2), [])

    def test_unexplained_partials(self):
        problems = self.violation(unexplained_partials=2)
        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith("2 partial asset(s)"))

    def test_capability_over_count(self):
        problems = self.violation(
            capabilities={"k": {"complete": 9, "partial": 1, "unsupported": 0}}
        )
        self.assertEqual(
            problems, ["capability k is reported by 10 assets, more than the 9 scanned"]
        )

    def test_reachability_overlap(self):
        problems = self.violation(
            reachability_sets_complete=True,
            reachability_overlap=2,
            value_only_reachable=0,
        )
        self.assertEqual(len(problems), 1)
        self.assertIn("both value-reachable and unreachable", problems[0])

    def test_overlap_ignored_when_sets_incomplete(self):
        self.assertEqual(
            self.violation(reachability_sets_complete=False, reachability_overlap=2), []
        )

    def test_missing_version_distribution(self):
        problems = self.violation(file_version_ue5={})
        self.assertEqual(len(problems), 1)
        self.assertIn("no FileVersionUE5 distribution", problems[0])


class BaselineTests(unittest.TestCase):
    def setUp(self):
        self.baseline = copy.deepcopy(good_result())
        self.result = copy.deepcopy(self.baseline)

    def compare(self):
        return harness.compare_with_baseline(self.result, self.baseline)

    def test_identical_passes(self):
        self.assertEqual(self.compare(), [])

    def test_status_degraded_fails(self):
        self.baseline["status"] = "complete"
        self.result["status"] = "partial"
        self.assertEqual(self.compare(), ["status degraded: complete -> partial"])

    def test_status_improved_passes(self):
        self.baseline["status"] = "partial"
        self.result["status"] = "complete"
        self.assertEqual(self.compare(), [])

    def test_unknown_status_fails(self):
        self.result["status"] = "weird"
        self.assertEqual(
            self.compare(), ["status is not a report status: partial -> weird"]
        )

    def test_failed_rises(self):
        self.result["failed"] = 2
        self.assertEqual(self.compare(), ["failed assets rose: 1 -> 2"])

    def test_complete_falls(self):
        self.result["complete_assets"] = 5
        self.assertEqual(self.compare(), ["complete assets fell: 6 -> 5"])

    def test_unattributed_tail_rises(self):
        self.result["unattributed_tail_bytes"] = 4
        self.assertEqual(
            self.compare(), ["unattributed tail bytes rose: 0 -> 4"]
        )

    def test_mounts_fall(self):
        self.result["mounts"] = 1
        self.assertEqual(self.compare(), ["mounts fell: 2 -> 1"])

    def test_capability_disappears(self):
        self.result["capabilities"] = {}
        self.assertEqual(
            self.compare(), ["capability reference_tables is no longer reported by any asset"]
        )

    def test_file_version_count_falls(self):
        self.result["file_version_ue5"] = {"1018": 3, "1004": 2}
        self.assertEqual(
            self.compare(), ["FileVersionUE5 1018 coverage fell: 4 -> 3 package(s)"]
        )

    def test_file_version_disappears(self):
        self.result["file_version_ue5"] = {"1018": 4}
        self.assertEqual(
            self.compare(), ["FileVersionUE5 1004 coverage fell: 2 -> 0 package(s)"]
        )

    def test_baseline_without_optional_keys_is_accepted(self):
        for key in ("ue4_reference_packages", "capabilities", "file_version_ue5"):
            del self.baseline[key]
        self.assertEqual(self.compare(), [])

    def test_ue4_reference_packages_fall(self):
        self.result["ue4_reference_packages"] = 0
        self.assertEqual(
            self.compare(),
            ["UE4-format packages with reference tables fell: 1 -> 0"],
        )

    def test_missing_required_baseline_key_raises(self):
        del self.baseline["mounts"]
        with self.assertRaises(KeyError):
            self.compare()


class CorpusNameTests(unittest.TestCase):
    def test_leaf_without_extension(self):
        self.assertEqual(harness.corpus_name("D:/Work/Foo.uproject", {}), "Foo")

    def test_shared_leaf_is_qualified_by_parent(self):
        taken = {}
        first = harness.corpus_name("/x/a/trunk", taken)
        taken[first] = {}
        second = harness.corpus_name("/x/b/trunk", taken)
        self.assertEqual((first, second), ("trunk", "b-trunk"))

    def test_trailing_separator_is_ignored(self):
        self.assertEqual(harness.corpus_name("/x/a/trunk/", {}), "trunk")

    def test_exhausted_parents_is_an_error(self):
        with self.assertRaises(harness.HarnessError):
            harness.corpus_name("trunk", {"trunk": {}})


class BaselineFileTests(unittest.TestCase):
    def test_reads_utf8_bom(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "baseline.json")
            with open(path, "wb") as handle:
                handle.write(b"\xef\xbb\xbf" + json.dumps({"a": {"x": 1}}).encode("utf-8"))
            self.assertEqual(harness.read_baseline(path), {"a": {"x": 1}})

    def test_written_baseline_has_no_bom_and_round_trips(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "baseline.json")
            results = {"a": good_result()}
            harness.write_baseline(path, results)
            with open(path, "rb") as handle:
                raw = handle.read()
            self.assertFalse(raw.startswith(b"\xef\xbb\xbf"))
            self.assertTrue(raw.endswith(b"\n"))
            self.assertEqual(harness.read_baseline(path), results)


if __name__ == "__main__":
    unittest.main()
