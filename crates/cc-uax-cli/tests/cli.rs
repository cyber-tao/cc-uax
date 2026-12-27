use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Assert against the constants rather than copied literals, so a schema bump
/// cannot leave these tests pinning a version the CLI no longer emits.
fn asset_schema() -> serde_json::Value {
    cc_uax_core::ASSET_ANALYSIS_SCHEMA_VERSION.into()
}

fn project_schema() -> serde_json::Value {
    cc_uax_cli::PROJECT_REPORT_SCHEMA_VERSION.into()
}

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cc-uax"))
}

fn temp_dir(label: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("cc-uax-cli-{label}-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn write_package(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, minimal_package()).unwrap();
}

// The report is written to a sibling temp file and renamed over `-o`. When the
// rename cannot succeed the run fails, and the sibling must not be left behind: it
// is named by process id, so nothing would ever reuse or clean it.
#[test]
fn a_failed_output_write_leaves_no_temp_file_behind() {
    let root = temp_dir("output-failure");
    write_package(&root.join("Content/Good.uasset"));
    let output = root.join("report.json");
    // A directory cannot be replaced by a file, so the rename fails.
    std::fs::create_dir_all(&output).unwrap();

    let result = bin()
        .args([
            "asset",
            root.join("Content/Good.uasset").to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(result.status.code(), Some(1));
    let leftovers: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "left behind: {leftovers:?}");

    std::fs::remove_dir_all(root).unwrap();
}
// The exit code answers "did the run hold together", not "is the evidence
// complete". Pin every boundary so the two cannot be conflated again: a partial or
// unsupported report is still a successful run, only a project scan failure is 2,
// and 1 is reserved for not producing a report at all.
#[test]
fn exit_codes_separate_run_failure_from_evidence_gaps() {
    let root = temp_dir("exitcodes");
    let content = root.join("Content");
    write_package(&content.join("Good.uasset"));
    let project = root.to_str().unwrap().to_string();

    let code = |args: &[&str]| {
        bin()
            .args(args)
            .output()
            .unwrap()
            .status
            .code()
            .expect("the process must exit normally")
    };

    // 0: a report was produced and nothing the run was asked to do failed.
    assert_eq!(
        code(&["asset", content.join("Good.uasset").to_str().unwrap()]),
        0
    );
    assert_eq!(code(&["project", &project, "--no-cache"]), 0);

    // 0: an out-of-scope package is unsupported evidence, not a failure.
    std::fs::write(content.join("Legacy.uasset"), too_old_ue4_package()).unwrap();
    let mut below_floor = minimal_package();
    below_floor[12..16].copy_from_slice(&213i32.to_le_bytes());
    below_floor.truncate(24); // no later field may be read
    let path = content.join("OldVersionPair.uasset");
    std::fs::write(&path, below_floor).unwrap();
    assert_eq!(code(&["asset", path.to_str().unwrap()]), 1);
    let output = bin()
        .args(["project", &project, "--no-cache"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "partial");
    assert_eq!(report["analysis"]["unsupported_assets"], 2);
    assert!(report.get("failures").is_none(), "{report}");

    // 2: a mapped package that is not readable at all is a hard scan failure, and
    // --allow-partial is the explicit override back to 0.
    std::fs::write(content.join("Broken.uasset"), b"not a package").unwrap();
    assert_eq!(code(&["project", &project, "--no-cache"]), 2);
    assert_eq!(
        code(&["project", &project, "--no-cache", "--allow-partial"]),
        0
    );
    std::fs::remove_file(content.join("Broken.uasset")).unwrap();

    // 2: a --focus pattern that selects nothing is a hard failure too.
    assert_eq!(
        code(&[
            "project",
            &project,
            "--no-cache",
            "--focus",
            "/Game/Nope/**"
        ]),
        2
    );

    // 1: no report could be produced. Each of these fails before analysis.
    assert_eq!(
        code(&["asset", root.join("Missing.uasset").to_str().unwrap()]),
        1
    );
    assert_eq!(
        code(&["project", root.join("NoSuchProject").to_str().unwrap()]),
        1
    );
    assert_eq!(
        code(&[
            "project",
            &project,
            "--no-cache",
            "--mount",
            "not-a-mapping"
        ]),
        1
    );

    // The exit-1 document is the only place `status` is "error"; it is not a report.
    let output = bin()
        .args(["asset", root.join("Missing.uasset").to_str().unwrap()])
        .output()
        .unwrap();
    let failure: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(failure["status"], "error");
    assert!(failure["message"].is_string());
    assert!(failure.get("coverage").is_none());

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn ue59_packed_summary_is_analyzed_in_asset_and_project_commands() {
    let root = temp_dir("ue59-offset-table");
    let content = root.join("Content");
    std::fs::create_dir_all(&content).unwrap();
    let path = content.join("Packed.uasset");
    let mut bytes = build_minimal_package(0);
    // The empty name map follows a minimal SPOT header. Summary field positions
    // come from the 1018 layout written by build_minimal_package.
    let offset = bytes.len().next_multiple_of(4);
    bytes.resize(offset, 0);
    bytes.extend_from_slice(b"SPOT\x01\x10\x00\x00");
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 16);
    let end = (bytes.len() as i32).to_le_bytes();
    bytes[4..8].copy_from_slice(&(0x8000_0000u32 | ((offset as u32) << 8) | 0xf7).to_le_bytes());
    bytes[44..48].copy_from_slice(&end); // TotalHeaderSize
    bytes[72..76].copy_from_slice(&end); // NameOffset
    bytes[162..164].copy_from_slice(&9_u16.to_le_bytes()); // SavedByEngineVersion.Minor
    std::fs::write(&path, bytes).unwrap();

    let asset = bin()
        .args(["asset", path.to_str().unwrap()])
        .output()
        .unwrap();
    let project = bin()
        .args(["project", root.to_str().unwrap(), "--no-cache"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert!(
        asset.status.success(),
        "{}",
        String::from_utf8_lossy(&asset.stdout)
    );
    let asset: serde_json::Value = serde_json::from_slice(&asset.stdout).unwrap();
    assert_eq!(asset["status"], "complete");
    assert_eq!(asset["summary"]["legacy_file_version"], -9);
    assert!(
        project.status.success(),
        "{}",
        String::from_utf8_lossy(&project.stdout)
    );
    let project: serde_json::Value = serde_json::from_slice(&project.stdout).unwrap();
    assert_eq!(project["status"], "complete");
    assert_eq!(project["stats"]["indexed"], 1);
    assert_eq!(project["analysis"]["engine_releases"]["5.9"], 1);
}

#[test]
fn asset_summary_uses_the_new_subcommand_and_typed_schema() {
    let root = temp_dir("asset");
    let package = root.join("Test.uasset");
    write_package(&package);
    let output = bin()
        .args(["asset", package.to_str().unwrap(), "--view", "summary"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], asset_schema());
    assert_eq!(report["view"], "summary");
    assert_eq!(report["status"], "complete");
    assert_eq!(report["summary"]["package_name"], "TestPkg");
}

// `--view` restricts what is decoded, not just what is rendered, so each view has
// to be exercised through the binary rather than only at the core boundary.
#[test]
fn each_asset_view_renders_its_own_sections() {
    let root = temp_dir("views");
    let package = root.join("Test.uasset");
    write_package(&package);
    let file = package.to_str().unwrap().to_string();

    let view = |name: &str| -> serde_json::Value {
        let output = bin()
            .args(["asset", &file, "--view", name])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "view {name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };

    for name in ["summary", "logic", "properties", "references", "full"] {
        let report = view(name);
        assert_eq!(report["view"], name);
        assert_eq!(report["schema_version"], asset_schema());
        assert!(
            report["summary"]["package_name"] == "TestPkg",
            "view {name}"
        );
    }
    // Only `full` carries export byte placement; the focused views omit it.
    assert!(view("full")["summary"].is_object());
    assert!(view("summary").get("exports").is_none());

    std::fs::remove_dir_all(&root).unwrap();
}

// The documented glob rules, exercised through the binary: `*` stays inside one
// path segment, `**` crosses separators, matching is case-insensitive, and an
// asset/object suffix is stripped.
#[test]
fn focus_glob_rules_hold_through_the_binary() {
    let root = temp_dir("focusglob");
    let content = root.join("Content");
    write_package(&content.join("Blueprints/BP_Top.uasset"));
    write_package(&content.join("Blueprints/Nested/BP_Deep.uasset"));
    write_package(&content.join("Maps/L_Main.umap"));
    let project = root.to_str().unwrap().to_string();

    let focused = |pattern: &str| -> Vec<String> {
        let output = bin()
            .args(["project", &project, "--no-cache", "--focus", pattern])
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let mut keys = report["focused"]
            .as_object()
            .map(|map| map.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        keys.sort();
        keys
    };

    // `*` matches within one segment only.
    assert_eq!(focused("/Game/Blueprints/*"), ["/Game/Blueprints/BP_Top"]);
    // `**` crosses separators.
    assert_eq!(
        focused("/Game/Blueprints/**"),
        ["/Game/Blueprints/BP_Top", "/Game/Blueprints/Nested/BP_Deep"]
    );
    // Case-insensitive, and a `.uasset` suffix is stripped.
    assert_eq!(
        focused("/game/blueprints/bp_top.uasset"),
        ["/Game/Blueprints/BP_Top"]
    );
    // `.umap` too, and an object suffix after the package name.
    assert_eq!(focused("/Game/Maps/L_Main.umap"), ["/Game/Maps/L_Main"]);
    assert_eq!(focused("/Game/Maps/L_Main.L_Main"), ["/Game/Maps/L_Main"]);

    std::fs::remove_dir_all(&root).unwrap();
}

// A malformed command line is not a scan result. Exit 2 is reserved for a project
// hard scan failure that still wrote a report, so a usage error must not be
// mistaken for one. Invalid arguments must leave any previous file untouched.
#[test]
fn a_usage_error_is_not_a_scan_failure() {
    let root = temp_dir("usage");
    let out = root.join("stale.json");
    std::fs::write(&out, b"{\"status\":\"complete\"}").unwrap();

    let output = bin()
        .args([
            "asset",
            "--view",
            "not-a-view",
            "missing.uasset",
            "--output",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "usage errors must not share the project hard-failure code"
    );
    // No report was produced, so nothing should have been written.
    assert_eq!(
        std::fs::read_to_string(&out).unwrap().trim(),
        "{\"status\":\"complete\"}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

// A bare `cc-uax` prints help, but the caller did not ask for help: no report
// was produced, which the contract classes with the other exit-1 cases. Only an
// explicit `--help`/`--version` is a successful run.
#[test]
fn no_subcommand_is_a_usage_error_while_help_is_not() {
    let bare = bin().output().unwrap();
    assert_eq!(bare.status.code(), Some(1));
    let help = bin().arg("--help").output().unwrap();
    assert_eq!(help.status.code(), Some(0));
    let version = bin().arg("--version").output().unwrap();
    assert_eq!(version.status.code(), Some(0));
}

#[test]
fn version_names_the_build_and_the_schemas_it_writes() {
    let output = bin().arg("--version").output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
    assert!(text.contains("rev "), "{text}");
    for expected in [
        format!(
            "asset schema {}",
            cc_uax_core::ASSET_ANALYSIS_SCHEMA_VERSION
        ),
        format!(
            "project schema {}",
            cc_uax_cli::PROJECT_REPORT_SCHEMA_VERSION
        ),
        format!(
            "index schema {}",
            cc_uax_project::PROJECT_INDEX_SCHEMA_VERSION
        ),
    ] {
        assert!(text.contains(&expected), "{text}");
    }
}

#[test]
fn strict_project_scan_emits_a_partial_report_and_fails() {
    let root = temp_dir("strict");
    let content = root.join("Content");
    write_package(&content.join("Good.uasset"));
    std::fs::write(content.join("Broken.uasset"), b"not a package").unwrap();
    let output = bin()
        .args(["project", root.to_str().unwrap(), "--no-cache"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert_eq!(output.status.code(), Some(2));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], project_schema());
    assert_eq!(report["status"], "partial");
    assert_eq!(report["layout"]["project_root"], ".");
    assert_eq!(report["layout"]["content_root"], "Content");
    assert_eq!(report["mounts"][0]["package_root"], "/Game");
    assert_eq!(report["mounts"][0]["relative_path"], "Content");
    // `project_file` lives under `layout`, and this temp project has no
    // `.uproject`. Asserting the top level was tautological: nothing ever puts a
    // `project_file` key there.
    assert!(report["layout"].get("project_file").is_none());
    assert_eq!(report["reachability"]["failed_assets"], 1);
    assert!(
        report["reachability"]["isolated_project_assets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|package| package == "/Game/Good")
    );
    assert_eq!(report["stats"]["discovered"], 2);
    assert_eq!(report["stats"]["indexed"], 1);
    assert_eq!(report["stats"]["failed"], 1);
    let path = report["failures"][0]["path"].as_str().unwrap();
    assert!(!path.contains(root.to_str().unwrap()));
}

// A mount may point outside the project (a plugin from `AdditionalPluginDirectories`),
// but the report names it by package root and never prints the absolute directory.
#[test]
fn a_mount_outside_the_project_is_reported_by_package_root() {
    let root = temp_dir("external_mount_project");
    let extra = temp_dir("external_mount_dir");
    write_package(&root.join("Content/Good.uasset"));
    std::fs::write(extra.join("Broken.uasset"), b"not a package").unwrap();
    write_package(&extra.join("Same.uasset"));
    write_package(&extra.join("Same.umap"));
    let mount = format!("/Extra={}", extra.to_str().unwrap());
    let output = bin()
        .args([
            "project",
            root.to_str().unwrap(),
            "--no-cache",
            "--mount",
            &mount,
        ])
        .output()
        .unwrap();
    let extra_name = extra.file_name().unwrap().to_str().unwrap().to_string();
    let extra_path = extra.to_str().unwrap().to_string();
    let root_path = root.to_str().unwrap().to_string();
    std::fs::remove_dir_all(&root).unwrap();
    std::fs::remove_dir_all(&extra).unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let extra_mount = report["mounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|mount| mount["package_root"] == "/Extra")
        .expect("the external mount is listed");
    assert_eq!(extra_mount["relative_path"], "<mount /Extra>");
    assert_eq!(
        report["failures"][0]["path"],
        "<mount /Extra>/Broken.uasset"
    );
    assert!(report["failures"].as_array().unwrap().iter().any(|issue| {
        issue["message"]
            .as_str()
            .unwrap()
            .contains("duplicate package path")
    }));
    for private in [&extra_path, &root_path, &extra_name] {
        assert!(!stdout.contains(private.as_str()), "{private} leaked");
        assert!(
            !stdout.contains(&private.replace('\\', "\\\\")),
            "{private} leaked escaped"
        );
    }
}
#[test]
fn allow_partial_is_an_explicit_zero_exit_override() {
    let root = temp_dir("partial");
    let content = root.join("Content");
    std::fs::create_dir_all(&content).unwrap();
    std::fs::write(content.join("Broken.uasset"), b"not a package").unwrap();
    let output = bin()
        .args([
            "project",
            root.to_str().unwrap(),
            "--no-cache",
            "--allow-partial",
        ])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "partial");
    assert_eq!(report["stats"]["failed"], 1);
}

#[test]
fn strict_project_scan_without_hard_failures_exits_zero_despite_partial() {
    // A package that parses cleanly but reports a non-complete status (here an
    // unsupported future version) is inherent partial evidence, not a hard scan
    // failure. Strict mode must exit 0 and surface the truthful status — unsupported
    // when every scanned asset is unsupported.
    let root = temp_dir("inherent");
    let content = root.join("Content");
    write_future_package(&content.join("Future.uasset"));
    let output = bin()
        .args(["project", root.to_str().unwrap(), "--no-cache"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "unsupported");
    assert_eq!(report["stats"]["indexed"], 1);
    assert_eq!(report["stats"]["failed"], 0);
    assert!(
        report["failures"]
            .as_array()
            .is_none_or(|failures| failures.is_empty())
    );
}

#[test]
fn asset_with_inherent_partial_status_still_exits_zero() {
    // A package that parses cleanly but carries an evidence gap yields a truthful
    // non-complete status; producing that report is a success, not a process
    // failure. A package this tool refuses outright is the other case and exits 1.
    let root = temp_dir("asset_partial");
    let package = root.join("BrokenRefs.uasset");
    std::fs::write(&package, broken_soft_path_table_package()).unwrap();
    let output = bin()
        .args(["asset", package.to_str().unwrap(), "--view", "references"])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "partial", "{report}");

    // A file version past the highest known layout is out of scope, not partial:
    // UE itself stops reading such a package, so no report is produced.
    let future = root.join("Future.uasset");
    write_future_package(&future);
    let output = bin()
        .args(["asset", future.to_str().unwrap(), "--view", "summary"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert_eq!(output.status.code(), Some(1));
    let failure: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(failure["status"], "error");
    assert!(
        failure["message"]
            .as_str()
            .is_some_and(|message| message.contains("newer than this parser understands")),
        "{failure}"
    );
}

#[test]
fn max_output_bytes_adds_output_block_and_respects_budget() {
    let root = temp_dir("budget");
    let package = root.join("Test.uasset");
    write_package(&package);
    let output = bin()
        .args([
            "asset",
            package.to_str().unwrap(),
            "--view",
            "summary",
            "--compact",
            "--max-output-bytes",
            "100000",
        ])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.len() <= 100_000 + 1);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    // Opting into a budget adds the truncation block; the skeleton is intact.
    assert_eq!(report["status"], "complete");
    assert_eq!(report["summary"]["package_name"], "TestPkg");
    assert_eq!(report["output"]["truncated"], false);
}

#[test]
fn max_output_bytes_below_skeleton_still_emits_valid_json() {
    // A budget too small for even the skeleton must never produce invalid JSON.
    let root = temp_dir("budget_tiny");
    let package = root.join("Test.uasset");
    write_package(&package);
    let output = bin()
        .args([
            "asset",
            package.to_str().unwrap(),
            "--view",
            "full",
            "--compact",
            "--max-output-bytes",
            "20",
        ])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["output"]["truncated"], true);
    assert_eq!(report["schema_version"], asset_schema());
    assert!(report["status"].is_string());
    assert!(report["coverage"].is_object());
    assert!(report["summary"].is_object());
}

#[test]
fn focus_miss_records_a_failure_but_still_writes_the_report() {
    let root = temp_dir("focus-miss");
    let content = root.join("Content");
    write_package(&content.join("Good.uasset"));
    let out_path = root.join("focus.json");
    let output = bin()
        .args([
            "project",
            root.to_str().unwrap(),
            "--no-cache",
            "--compact",
            "--focus",
            "/Game/Good",
            "--focus",
            "/Game/Typo/DoesNotExist",
            "--output",
            out_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&out_path).unwrap()).unwrap();
    let exit = output.status.code();
    std::fs::remove_dir_all(&root).unwrap();

    // A bad pattern is a strict hard failure, but the full scan is still written.
    assert_eq!(exit, Some(2));
    assert_eq!(report["status"], "partial");
    assert!(!report["inventory"].as_array().unwrap().is_empty());
    assert!(report["focused"]["/Game/Good"].is_object());
    assert!(
        report["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| failure["stage"] == "focus")
    );
}

#[test]
fn focus_miss_with_allow_partial_exits_zero() {
    let root = temp_dir("focus-allow");
    let content = root.join("Content");
    write_package(&content.join("Good.uasset"));
    let out_path = root.join("focus.json");
    let output = bin()
        .args([
            "project",
            root.to_str().unwrap(),
            "--no-cache",
            "--compact",
            "--allow-partial",
            "--focus",
            "/Game/Typo/DoesNotExist",
            "--output",
            out_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&out_path).unwrap()).unwrap();
    let exit = output.status.code();
    std::fs::remove_dir_all(&root).unwrap();

    assert_eq!(exit, Some(0));
    assert!(
        report["failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| failure["stage"] == "focus")
    );
}

#[test]
fn failed_run_only_replaces_a_prior_report_with_explicit_overwrite() {
    let root = temp_dir("stale");
    let content = root.join("Content");
    write_package(&content.join("Good.uasset"));
    let out_path = root.join("report.json");

    // A successful scan writes a full report to --output.
    let ok = bin()
        .args([
            "project",
            root.to_str().unwrap(),
            "--no-cache",
            "--compact",
            "--output",
            out_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(ok.status.success());
    let first = std::fs::read_to_string(&out_path).unwrap();
    assert!(first.contains("\"layout\""));

    // A failed analysis must not bypass the same output policy.
    let refused = bin()
        .arg("asset")
        .arg(root.join("Nope.uasset"))
        .arg("-o")
        .arg(&out_path)
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--overwrite"));
    assert_eq!(std::fs::read_to_string(&out_path).unwrap(), first);

    // With explicit overwrite an error document replaces stale success.
    let missing = root.join("Nope.uasset");
    let fail = bin()
        .args([
            "asset",
            missing.to_str().unwrap(),
            "--overwrite",
            "--view",
            "summary",
            "--compact",
            "--output",
            out_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let second = std::fs::read_to_string(&out_path).unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    assert!(!fail.status.success());
    assert!(second.contains("\"status\":\"error\""));
    assert!(!second.contains("\"layout\""));
}

fn push_u16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_i32(bytes: &mut Vec<u8>, value: i32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_i64(bytes: &mut Vec<u8>, value: i64) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_fstring(bytes: &mut Vec<u8>, value: &str) {
    if value.is_empty() {
        push_i32(bytes, 0);
    } else {
        push_i32(bytes, (value.len() + 1) as i32);
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
    }
}

fn minimal_package() -> Vec<u8> {
    build_minimal_package(0)
}

/// A package that parses cleanly but whose soft-object-path table cannot be read,
/// which `analyze` reports as a `reference_tables` gap. That is inherent partial
/// evidence, distinct from a package this tool refuses outright.
fn broken_soft_path_table_package() -> Vec<u8> {
    build_minimal_package(1)
}

/// `soft_object_path_count` is the only knob: a non-zero count with a zero offset
/// is exactly the shape UE never writes, so the table read fails while every other
/// summary field stays valid.
fn build_minimal_package(soft_object_path_count: i32) -> Vec<u8> {
    let mut bytes = Vec::new();
    push_u32(&mut bytes, 0x9E2A_83C1);
    push_i32(&mut bytes, -8);
    push_i32(&mut bytes, 0);
    push_i32(&mut bytes, 522);
    push_i32(&mut bytes, 1018);
    push_i32(&mut bytes, 0);
    bytes.extend_from_slice(&[0; 20]);
    push_i32(&mut bytes, 0);
    push_i32(&mut bytes, 0);
    push_fstring(&mut bytes, "TestPkg");
    push_u32(&mut bytes, 0x8000_0000);
    push_i32(&mut bytes, 0); // name_count
    push_i32(&mut bytes, 0); // name_offset
    push_i32(&mut bytes, soft_object_path_count);
    push_i32(&mut bytes, 0); // soft_object_paths_offset
    for _ in 0..19 {
        push_i32(&mut bytes, 0);
    }
    push_u16(&mut bytes, 5);
    push_u16(&mut bytes, 7);
    push_u16(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_fstring(&mut bytes, "");
    push_u16(&mut bytes, 5);
    push_u16(&mut bytes, 7);
    push_u16(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_fstring(&mut bytes, "");
    push_u32(&mut bytes, 0);
    push_i32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    for _ in 0..2 {
        push_i32(&mut bytes, 0);
    }
    push_i64(&mut bytes, 0);
    for _ in 0..5 {
        push_i32(&mut bytes, 0);
    }
    push_i64(&mut bytes, 0);
    push_i32(&mut bytes, 0);
    let header_end = bytes.len() as i32;
    bytes[44..48].copy_from_slice(&header_end.to_le_bytes());
    bytes
}

/// The header start of a UE4-format package older than the oldest loadable
/// `FileVersionUE4`. Readable, deliberately out of scope, and therefore
/// `unsupported` evidence rather than a scan failure.
fn too_old_ue4_package() -> Vec<u8> {
    let mut bytes = Vec::new();
    push_u32(&mut bytes, 0x9E2A_83C1);
    push_i32(&mut bytes, -7); // legacy_file_version: no FileVersionUE5 field follows
    push_i32(&mut bytes, 0); // legacy ue3
    push_i32(&mut bytes, 213); // file_version_ue4
    push_i32(&mut bytes, 0); // licensee
    bytes
}

fn write_future_package(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, future_version_package()).unwrap();
}

fn future_version_package() -> Vec<u8> {
    // minimal_package targets the highest supported FileVersionUE5 (1018) at
    // bytes 16..20. Bumping it past the supported ceiling makes analysis report
    // `unsupported` while the package still parses cleanly (no hard failure).
    let mut bytes = minimal_package();
    bytes[16..20].copy_from_slice(&1019_i32.to_le_bytes());
    bytes
}

fn blueprint_with_array_dimension(array_dim: i32) -> Vec<u8> {
    const NAME_COUNT_OFFSET: usize = 68;
    const NAME_OFFSET_OFFSET: usize = 72;
    const EXPORT_COUNT_OFFSET: usize = 92;
    const EXPORT_OFFSET_OFFSET: usize = 96;
    const IMPORT_COUNT_OFFSET: usize = 100;
    const IMPORT_OFFSET_OFFSET: usize = 104;
    const TOTAL_HEADER_SIZE_OFFSET: usize = 44;
    const EXPORT_ROW_BYTES: usize = 112;
    const TAGGED_NONE_BYTES: usize = 9;
    const RF_CLASS_DEFAULT_OBJECT: u32 = 0x10;
    let set_i32 = |bytes: &mut Vec<u8>, offset: usize, value: i32| {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    };
    let push_name = |bytes: &mut Vec<u8>, index: i32| {
        push_i32(bytes, index);
        push_i32(bytes, 0);
    };
    let mut bytes = minimal_package();
    let names = [
        "None",
        "Package",
        "Class",
        "/Script/CoreUObject",
        "/Script/Engine",
        "BlueprintGeneratedClass",
        "IntProperty",
        "BP_Budget_C",
        "Count",
        "Default__BP_Budget_C",
    ];
    let name_offset = bytes.len() as i32;
    for name in names {
        push_fstring(&mut bytes, name);
        push_u32(&mut bytes, 0);
    }
    set_i32(&mut bytes, NAME_COUNT_OFFSET, names.len() as i32);
    set_i32(&mut bytes, NAME_OFFSET_OFFSET, name_offset);
    let import_offset = bytes.len() as i32;
    for (class, outer, name) in [(1, 0, 4), (2, -1, 5), (1, 0, 3), (2, -3, 6)] {
        push_name(&mut bytes, 3);
        push_name(&mut bytes, class);
        push_i32(&mut bytes, outer);
        push_name(&mut bytes, name);
        push_i32(&mut bytes, 0);
    }
    set_i32(&mut bytes, IMPORT_COUNT_OFFSET, 4);
    set_i32(&mut bytes, IMPORT_OFFSET_OFFSET, import_offset);

    // Missing FProperties/RemoveUField_Next custom versions select UProperty exports.
    let mut class = vec![0; TAGGED_NONE_BYTES];
    push_i32(&mut class, 0); // absent object GUID
    for value in [0, 0, 2, 0, 0, 0, 0, 0] {
        push_i32(&mut class, value); // Next, Super, Children, script sizes, FuncMap, flags, within
    }
    push_name(&mut class, 0);
    push_i32(&mut class, 1); // a saved generated-by object reference
    push_i32(&mut class, 0); // interfaces
    push_i32(&mut class, 0); // deprecated force order
    push_name(&mut class, 0);
    push_i32(&mut class, 0); // not cooked
    push_i32(&mut class, 3); // CDO

    let mut property = vec![0; TAGGED_NONE_BYTES];
    push_i32(&mut property, 0); // absent object GUID
    push_i32(&mut property, 0); // Next
    push_i32(&mut property, array_dim);
    property.extend_from_slice(&0u64.to_le_bytes());
    push_name(&mut property, 0);
    let cdo = vec![0; TAGGED_NONE_BYTES];

    let export_offset = bytes.len();
    set_i32(&mut bytes, EXPORT_COUNT_OFFSET, 3);
    set_i32(&mut bytes, EXPORT_OFFSET_OFFSET, export_offset as i32);
    bytes.resize(export_offset + 3 * EXPORT_ROW_BYTES, 0);
    let header_size = bytes.len() as i32;
    set_i32(&mut bytes, TOTAL_HEADER_SIZE_OFFSET, header_size);
    for (index, (class_index, outer, name, flags, payload)) in [
        (-2, 0, 7, 0, class),
        (-4, 1, 8, 0, property),
        (1, 0, 9, RF_CLASS_DEFAULT_OBJECT, cdo),
    ]
    .into_iter()
    .enumerate()
    {
        let row = export_offset + index * EXPORT_ROW_BYTES;
        set_i32(&mut bytes, row, class_index);
        set_i32(&mut bytes, row + 12, outer);
        set_i32(&mut bytes, row + 16, name);
        bytes[row + 24..row + 28].copy_from_slice(&flags.to_le_bytes());
        bytes[row + 28..row + 36].copy_from_slice(&(payload.len() as i64).to_le_bytes());
        let payload_offset = bytes.len() as i64;
        bytes[row + 36..row + 44].copy_from_slice(&payload_offset.to_le_bytes());
        bytes[row + 104..row + 112].copy_from_slice(&(TAGGED_NONE_BYTES as i64).to_le_bytes());
        bytes.extend_from_slice(&payload);
    }
    bytes
}

#[test]
fn default_field_budget_is_a_focus_failure_in_strict_and_allow_partial_modes() {
    let root = temp_dir("default-field-budget");
    std::fs::create_dir_all(root.join("Content")).unwrap();
    for array_dim in [3, 65_537, i32::MAX] {
        let bytes = blueprint_with_array_dimension(array_dim);
        let analysis = cc_uax_core::PackageView::parse(&bytes)
            .unwrap()
            .analyze(cc_uax_core::AssetView::Full);
        assert_eq!(
            analysis.status,
            cc_uax_core::AnalysisStatus::Complete,
            "{:#?}",
            analysis.diagnostics
        );
        assert_eq!(
            analysis.exports[0].script.as_ref().unwrap().properties[0].array_dim,
            array_dim
        );
        std::fs::write(root.join("Content/BP_Budget.uasset"), bytes).unwrap();
        for allow_partial in [false, true] {
            let mut command = Command::new(env!("CARGO_BIN_EXE_cc-uax"));
            command.arg("project").arg(&root).args([
                "--no-cache",
                "--compact",
                "--focus",
                "/Game/BP_Budget",
            ]);
            if allow_partial {
                command.arg("--allow-partial");
            }
            let output = command.output().unwrap();
            let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            if array_dim == 3 {
                assert!(output.status.success(), "{report}");
                assert_eq!(
                    report["focused_defaults"]["/Game/BP_Budget.BP_Budget_C"]
                        .as_array()
                        .unwrap_or_else(|| panic!("{report}"))
                        .len(),
                    3
                );
            } else {
                assert_eq!(
                    output.status.code(),
                    Some(if allow_partial { 0 } else { 2 }),
                    "{report}"
                );
                assert_eq!(report["status"], "partial");
                assert!(
                    report["failures"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|failure| failure["stage"] == "focus"
                            && failure["message"]
                                .as_str()
                                .unwrap()
                                .contains("default_field_budget_exceeded"))
                );
                assert!(report.get("focused_defaults").is_none());
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn output_protection_covers_inputs_aliases_and_cache_sidecars() {
    let root = temp_dir("protected");
    let asset = root.join("Content/Good.uasset");
    let bad = root.join("Content/Bad.uasset");
    let project = root.join("Example.uproject");
    let cache = root.join("custom.db");
    write_package(&asset);
    std::fs::write(&bad, b"broken").unwrap();
    std::fs::write(&project, b"{}").unwrap();
    let alias = root.join("report.json");
    std::fs::hard_link(&asset, &alias).unwrap();
    for (cmd, source, target) in [
        ("asset", &asset, &asset),
        ("asset", &bad, &bad),
        ("asset", &asset, &alias),
        ("project", &project, &project),
        ("project", &project, &asset),
    ] {
        let bytes = std::fs::read(target).unwrap();
        let out = bin()
            .arg(cmd)
            .arg(source)
            .arg("--overwrite")
            .arg("-o")
            .arg(target)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let doc: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(doc["status"], "error");
        assert_eq!(std::fs::read(target).unwrap(), bytes);
    }
    for name in [
        "custom.db",
        "custom.db-shm",
        "custom.db-wal",
        "custom.db-journal",
    ] {
        let out = bin()
            .arg("project")
            .arg(&project)
            .arg("--cache-file")
            .arg(&cache)
            .args(["--allow-partial", "--overwrite", "-o"])
            .arg(root.join(".").join(name))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(!cache.exists() && !root.join(name).exists());
    }
    assert_eq!(
        bin()
            .arg("asset")
            .arg(&asset)
            .arg("--overwrite")
            .output()
            .unwrap()
            .status
            .code(),
        Some(1)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_output_requires_exclusive_creation_and_explicit_replacement() {
    use std::process::Stdio;
    let root = temp_dir("publish");
    let asset = root.join("Content/Good.uasset");
    write_package(&asset);
    let path = root.join("report.json");
    let spawn = || {
        bin()
            .arg("asset")
            .arg(&asset)
            .arg("-o")
            .arg(&path)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut children = [spawn(), spawn()];
    let mut results = children
        .each_mut()
        .map(|child| child.wait().unwrap().code().unwrap());
    results.sort();
    assert_eq!(results, [0, 1]);
    let read =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(read()["status"], "complete");
    let out = bin()
        .arg("project")
        .arg(&root)
        .args([
            "--no-cache",
            "--focus",
            "/Game/Missing",
            "--overwrite",
            "-o",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(read()["status"], "partial");
    assert!(!root.read_dir().unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn cache_failures_preserve_the_exit_policy_and_hide_system_paths() {
    let root = temp_dir("cache_errors");
    write_package(&root.join("Content/BP_猫.uasset"));
    // Match the scanner's canonical root even on Windows and macOS. Otherwise
    // a different path prefix can make the cache appear outside the project.
    let private = root.canonicalize().unwrap().join("private-cache-directory");
    std::fs::write(&private, b"block directory").unwrap();
    let output = bin()
        .arg("project")
        .arg(&root)
        .args(["--focus", "/Game/BP_?"])
        .env("CC_UAX_CACHE_ROOT", &private)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["diagnostics"][0]["stage"], "cache");
    assert_eq!(doc["diagnostics"][0]["path"], "<system cache directory>");
    assert!(!doc.to_string().contains("private-cache-directory"));
    assert!(doc["focused"]["/Game/BP_猫"].is_object());
    for partial in [false, true] {
        let mut cmd = bin();
        cmd.arg("project")
            .arg(&root)
            .arg("--cache-file")
            .arg(&private);
        if partial {
            cmd.arg("--allow-partial");
        }
        let result = cmd.output().unwrap();
        assert_eq!(result.status.code(), Some(if partial { 0 } else { 2 }));
        let doc: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(doc["failures"][0]["stage"], "cache");
        assert_eq!(doc["failures"][0]["path"], "private-cache-directory");
        assert_eq!(doc["status"], "partial");
        assert_eq!(std::fs::read(&private).unwrap(), b"block directory");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn global_output_flags_can_straddle_the_subcommand() {
    let root = temp_dir("output_flags");
    let path = root.join("report.json");
    let asset = root.join("Good.uasset");
    write_package(&asset);
    std::fs::write(&path, b"replace").unwrap();
    let first = bin()
        .args(["--overwrite", "asset"])
        .arg(&asset)
        .arg("-o")
        .arg(&path)
        .output()
        .unwrap();
    assert!(first.status.success(), "{:?}", first.stderr);
    let second = bin()
        .arg("-o")
        .arg(&path)
        .arg("asset")
        .arg(&asset)
        .arg("--overwrite")
        .output()
        .unwrap();
    assert!(second.status.success(), "{:?}", second.stderr);
    std::fs::remove_dir_all(root).unwrap();
}
