#!/usr/bin/env python3
import copy
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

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
        self.assertEqual(result["ue4_packages"], 1)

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

    def test_new_fields_are_absent_tolerant(self):
        result = measure()
        self.assertIsNone(result["peak_memory_bytes"])
        self.assertEqual(result["isolated_assets"], 0)
        self.assertEqual(result["editor_only_reachable"], 0)
        self.assertEqual(result["engine_releases"], {})
        self.assertEqual(result["engine_release_unknown"], 0)

    def test_new_fields_are_read(self):
        report = sparse_report()
        report["reachability"] = {
            "isolated_project_assets": ["/A", {"@elided": 4}],
            "editor_only_reachable": ["/B"],
        }
        report["analysis"]["engine_releases"] = {"4.27": 2, "5.7": 3}
        report["analysis"]["engine_release_unknown"] = 6
        result = harness.measure_report(report, 0, 1.0, 10, 2048)

        self.assertEqual(result["peak_memory_bytes"], 2048)
        self.assertEqual(result["isolated_assets"], 5)
        self.assertEqual(result["editor_only_reachable"], 1)
        self.assertEqual(result["engine_releases"], {"4.27": 2, "5.7": 3})
        self.assertEqual(result["engine_release_unknown"], 6)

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
        problems = self.violation(file_version_ue5={}, file_version_ue4={})
        self.assertEqual(len(problems), 1)
        self.assertIn("no FileVersionUE4 or FileVersionUE5 distribution", problems[0])

    def test_each_supported_generation_and_mixed_corpus(self):
        for ue4, ue5 in (({"451": 8}, {}), ({}, {"1018": 8}), ({"451": 3}, {"1018": 5})):
            with self.subTest(ue4=ue4, ue5=ue5):
                self.assertEqual(self.violation(file_version_ue4=ue4, file_version_ue5=ue5), [])

    def test_empty_and_all_unsupported_corpora_need_no_parsed_version(self):
        for assets in (0, 9):
            with self.subTest(assets=assets):
                self.assertEqual(self.violation(
                    discovered=assets, indexed=assets, failed=0, assets=assets,
                    complete_assets=0, partial_assets=0, unsupported_assets=assets,
                    capabilities={}, file_version_ue4={}, file_version_ue5={},
                ), [])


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
        for key in ("ue4_packages", "capabilities", "file_version_ue4", "file_version_ue5"):
            del self.baseline[key]
        self.assertEqual(self.compare(), [])

    def test_ue4_version_replaced_with_same_total_loses_coverage(self):
        self.baseline["file_version_ue4"] = {"451": 1}
        self.result["file_version_ue4"] = {"518": 1}
        self.assertEqual(self.compare(), ["FileVersionUE4 451 coverage fell: 1 -> 0 package(s)"])

    def test_ue4_packages_fall(self):
        self.result["ue4_packages"] = 0
        self.assertEqual(
            self.compare(),
            ["UE4-format packages analysed fell: 1 -> 0"],
        )

    def test_engine_release_coverage_falls(self):
        self.baseline["engine_releases"] = {"5.7": 4, "5.8": 2}
        self.result["engine_releases"] = {"5.7": 5, "5.8": 1}
        self.assertEqual(
            self.compare(), ["engine release 5.8 coverage fell: 2 -> 1 package(s)"]
        )
        self.result["engine_releases"] = {"5.7": 4}
        self.assertEqual(
            self.compare(), ["engine release 5.8 coverage fell: 2 -> 0 package(s)"]
        )

    def test_baseline_without_engine_releases_is_ignored(self):
        self.baseline.pop("engine_releases", None)
        self.result["engine_releases"] = {}
        self.assertEqual(self.compare(), [])

    def test_missing_required_baseline_key_raises(self):
        del self.baseline["mounts"]
        with self.assertRaises(KeyError):
            self.compare()


class PerformanceWarningTests(unittest.TestCase):
    GIB = 2**30

    def warnings(self, result, baseline):
        return harness.performance_warnings(result, baseline)

    def test_within_the_threshold_is_quiet(self):
        self.assertEqual(
            self.warnings(
                {"seconds": 12.5, "peak_memory_bytes": 5 * self.GIB},
                {"seconds": 10.0, "peak_memory_bytes": 4 * self.GIB},
            ),
            [],
        )

    def test_time_and_memory_above_the_threshold_warn_with_ratio(self):
        found = self.warnings(
            {"seconds": 20.0, "peak_memory_bytes": 8 * self.GIB},
            {"seconds": 10.0, "peak_memory_bytes": 4 * self.GIB},
        )
        self.assertEqual(
            found,
            [
                "scan time 10.0s -> 20.0s (x2.00)",
                "peak memory 4.00 GB -> 8.00 GB (x2.00)",
            ],
        )

    def test_missing_values_are_ignored(self):
        self.assertEqual(
            self.warnings(
                {"seconds": 99.0, "peak_memory_bytes": None},
                {"seconds": 10.0, "peak_memory_bytes": 1},
            )[1:],
            [],
        )
        self.assertEqual(self.warnings({"seconds": 50.0}, {"seconds": 10.0}), [
            "scan time 10.0s -> 50.0s (x5.00)"
        ])
        self.assertEqual(
            self.warnings({"peak_memory_bytes": 9 * self.GIB}, {"seconds": 10.0}), []
        )

    def test_short_baseline_runs_are_ignored(self):
        self.assertEqual(self.warnings({"seconds": 40.0}, {"seconds": 4.9}), [])

    def test_small_memory_peaks_and_rises_do_not_warn(self):
        for old, new in ((0.06, 0.15), (1.5, 1.9)):
            self.assertEqual(
                self.warnings(
                    {"peak_memory_bytes": int(new * self.GIB)},
                    {"peak_memory_bytes": int(old * self.GIB)},
                ),
                [],
                (old, new),
            )

    def test_a_large_memory_rise_warns(self):
        self.assertEqual(
            self.warnings(
                {"peak_memory_bytes": int(4.24 * self.GIB)},
                {"peak_memory_bytes": int(2.44 * self.GIB)},
            ),
            ["peak memory 2.44 GB -> 4.24 GB (x1.74)"],
        )


class BestColdMeasurementTests(unittest.TestCase):
    def test_minimum_time_and_minimum_known_peak_are_kept(self):
        self.assertEqual(
            harness.best_cold_measurement([(5.0, 300), (4.0, None), (6.0, 200)]),
            (4.0, 200),
        )

    def test_no_known_peak_stays_unknown(self):
        self.assertEqual(
            harness.best_cold_measurement([(2.0, None), (1.0, None)]), (1.0, None)
        )


class ReportDifferenceTests(unittest.TestCase):
    def test_equal_reports_have_no_difference(self):
        report = {"status": "ok", "stats": {"cache_hits": 0}, "a": [1, {"b": 2}]}
        self.assertIsNone(harness.first_report_difference(report, copy.deepcopy(report)))

    def test_top_level_stats_is_ignored(self):
        cold = {"stats": {"cache_misses": 3}, "a": 1}
        warm = {"stats": {"cache_misses": 0}, "a": 1}
        self.assertIsNone(harness.first_report_difference(cold, warm))

    def test_nested_difference_names_its_path(self):
        cold = {"a": [{"x": 1}, {"y": {"z": 1}}]}
        warm = {"a": [{"x": 1}, {"y": {"z": 2}}]}
        self.assertEqual(harness.first_report_difference(cold, warm), "$.a[1].y.z")

    def test_missing_keys_and_lengths_are_named(self):
        self.assertEqual(
            harness.first_report_difference({"a": 1}, {"a": 1, "b": 2}),
            "$.b (only in the warm report)",
        )
        self.assertEqual(
            harness.first_report_difference({"a": [1, 2]}, {"a": [1]}),
            "$.a (length 2 != 1)",
        )

    def test_a_nested_stats_key_is_not_ignored(self):
        self.assertEqual(
            harness.first_report_difference(
                {"x": {"stats": 1}}, {"x": {"stats": 2}}
            ),
            "$.x.stats",
        )


class RunMeasuredTests(unittest.TestCase):
    def test_reports_exit_code_time_and_optional_memory(self):
        code, seconds, peak = harness.run_measured([sys.executable, "-c", "pass"])

        self.assertEqual(code, 0)
        self.assertGreaterEqual(seconds, 0.0)
        self.assertTrue(peak is None or isinstance(peak, int))

    def test_nonzero_exit_code_is_returned(self):
        code, _, _ = harness.run_measured(
            [sys.executable, "-c", "import sys; sys.exit(3)"]
        )
        self.assertEqual(code, 3)


class CorpusNameTests(unittest.TestCase):
    @mock.patch.object(harness, "build_release_binary", return_value="cc-uax")
    def test_independent_invocations_and_reserved_names(self, _build):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            targets = [root / "A/Content", root / "B/Content", root / "baseline.uproject"]
            for target in targets:
                target.mkdir(parents=True)
            unrelated = [root / ("Content.cache.sqlite" + suffix) for suffix in ("", "-wal", "-shm")]
            unrelated.append(root / "Content.json")
            for file in unrelated:
                file.write_bytes(b"unowned")
            seen = set()

            def scan(cmd):
                path = Path(cmd[cmd.index("--output") + 1])
                self.assertNotIn(path, seen)
                seen.add(path)
                cache = Path(cmd[cmd.index("--cache-file") + 1])
                self.assertEqual(cache.exists(), path.name == "warm.json")
                cache.touch()
                with path.open("x") as handle:
                    json.dump(sparse_report(), handle)
                return 0, 1.0, None

            def run(paths, *extra):
                args = ["--output-dir", directory, "--repeat", "2", *extra, *map(str, paths)]
                with mock.patch.object(harness, "run_measured", side_effect=scan):
                    self.assertEqual(harness.run(harness.parse_args(args)), 0)

            run(targets)
            path = str(root / "baseline.json")
            baseline = harness.read_baseline(path)
            self.assertEqual(set(baseline), {harness.corpus_name(str(p)) for p in targets})
            run(reversed(targets))
            run(targets[:1], "--update-baseline")
            self.assertEqual(harness.read_baseline(path), baseline)
            self.assertFalse(list(root.glob("run-*/*/cache-*")))
            self.assertTrue(all(p.read_bytes() == b"unowned" for p in unrelated))
            with self.assertRaisesRegex(harness.HarnessError, "duplicate"):
                run([targets[0], str(targets[0]) + "/"])

    def test_case_matches_platform_identity(self):
        self.assertEqual(harness.corpus_name("a") == harness.corpus_name("A"), os.name == "nt")

    def test_failed_process_never_consumes_a_stale_report(self):
        with mock.patch("builtins.open") as reader:
            with self.assertRaisesRegex(harness.HarnessError, "exit code 1"):
                harness._read_report("old-report.json", "project", 1)
            reader.assert_not_called()


class BaselineFileTests(unittest.TestCase):
    def test_legacy_or_invalid_baseline_stops_before_build_even_for_update(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "baseline.json"
            for old in (b'{"Content":{}}', b'{"x":1,"x":2}', b'{"format":"cc-uax-corpus-v2"}', b"{"):
                path.write_bytes(old)
                with mock.patch.object(harness, "build_release_binary") as build:
                    with self.assertRaises(harness.HarnessError):
                        harness.run(harness.parse_args(
                            [directory, "--output-dir", directory, "--update-baseline"]
                        ))
                    build.assert_not_called()
                self.assertEqual(path.read_bytes(), old)

    def test_stale_or_interrupted_update_cannot_replace_another_baseline(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "baseline.json"
            first = {"a" * 64: good_result()}
            harness.write_baseline(str(path), first)
            snapshot = path.read_bytes()
            with self.assertRaisesRegex(harness.HarnessError, "changed while scanning"):
                harness.write_baseline(str(path), {"b" * 64: good_result()})
            with mock.patch.object(os, "replace", side_effect=KeyboardInterrupt):
                with self.assertRaises(KeyboardInterrupt):
                    harness.write_baseline(str(path), {"c" * 64: good_result()}, first)
            self.assertEqual(path.read_bytes(), snapshot)
            self.assertEqual(list(Path(directory).iterdir()), [path])

    def test_reads_utf8_bom(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "baseline.json")
            results = {"b" * 64: good_result()}
            with open(path, "wb") as handle:
                document = {"format": "cc-uax-corpus-v2", "corpora": results}
                handle.write(json.dumps(document).encode("utf-8-sig"))
            self.assertEqual(harness.read_baseline(path), results)

    def test_written_baseline_has_no_bom_and_round_trips(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "baseline.json")
            results = {"a" * 64: good_result()}
            harness.write_baseline(path, results)
            with open(path, "rb") as handle:
                raw = handle.read()
            self.assertFalse(raw.startswith(b"\xef\xbb\xbf"))
            self.assertTrue(raw.endswith(b"\n"))
            self.assertEqual(harness.read_baseline(path), results)


if __name__ == "__main__":
    unittest.main()
