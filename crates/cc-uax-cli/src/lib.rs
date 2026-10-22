pub mod args;
mod budget;

use crate::args::{AssetArgs, AssetViewArg, Cli, Command, ProjectArgs};
use anyhow::{Context, Result};
use cc_uax_core::{
    AnalysisStatus, AssetAnalysis, AssetView, BlueprintSemantics, PackageView,
    package_path_from_object_path,
};
use cc_uax_project::{
    AssetKind, AssetOwnership, CachePathPolicy, MountTable, ProjectIndex, ProjectLayout,
    ProjectScanner, ScanDiagnosticSeverity, ScanFailureStage, ScanMode, ScanOptions,
    catch_decoder_panic, read_package_file, strip_asset_extension,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Bumped to 17: `focused_defaults` gained the `declared_default_omitted` source, so
/// omitted Blueprint-declared fields no longer report `native_default_unknown`.
///
/// Bumped to 16 for dependency resolutions, focused default provenance and
/// explicit saved macro-body closures.
///
/// Bumped to 15: the report gained `editor_only_references`, the `forward` edges UE
/// recorded as not used in game, and `reachability.editor_only_reachable`, the
/// packages only those edges keep in `reachable_runtime_packages`.
///
/// Bumped to 14: `analysis` gained `engine_releases` and `engine_release_unknown`
/// and each inventory entry `engine_release`, because `FileVersionUE5` cannot tell
/// 5.7 from 5.8 (both 1018) or 5.2 from 5.3 (both 1009).
///
/// Bumped to 13: `reachability.isolated_project_assets` ignores edges to
/// `/Script` modules and unscanned packages, so it is no longer always empty on
/// real projects and is not comparable with earlier reports.
///
/// Bumped to 12: UE4-format packages are analysed, so `file_version_ue4` and
/// `analysis.ue4_file_versions` describe analysed packages, which are no longer
/// counted as unsupported.
///
/// Bumped to 11 alongside asset schema 10: the per-asset `known_opaque` summary
/// splits `bytes` (export-level regions) from the new `value_bytes` (value-level
/// regions), the project summary gained `grouped_opaque_value_bytes`, and value
/// regions are grouped under the fixed `OpaqueReason` sentences, so opaque byte
/// totals and group reasons are not comparable with earlier reports.
///
/// Bumped to 10 alongside asset schema 9: the per-asset `known_opaque` summary
/// gained the `class_payloads`/`decoder_gaps` kinds, `coverage` gained
/// `property_exports_native_only`, and the tagged-property capability and
/// status now account for opaque property values, so inventory statuses and
/// capability histograms are not comparable with earlier reports.
///
/// Public so tests assert against the constant rather than a copied literal.
pub const PROJECT_REPORT_SCHEMA_VERSION: u32 = 17;

pub fn run(cli: Cli) -> ExitCode {
    match execute(&cli) {
        Ok(exit) => exit,
        Err(error) => {
            // Error documents use the schema of the command that produced them, so an
            // asset failure is not mislabeled with the project report schema.
            let schema_version = match &cli.command {
                Command::Asset(_) => cc_uax_core::ASSET_ANALYSIS_SCHEMA_VERSION,
                Command::Project(_) => PROJECT_REPORT_SCHEMA_VERSION,
            };
            let failure = CommandFailure {
                schema_version,
                status: "error",
                message: format!("{error:#}"),
            };
            let text = render_json(&failure, cli.compact)
                .unwrap_or_else(|_| "{\"status\":\"error\"}".to_string());
            // Overwrite --output with the error document so a stale prior report
            // is never left behind to be read as a fresh success.
            if let Some(path) = cli.output.as_deref() {
                let _ = fs::write(path, format!("{text}\n"));
            }
            let _ = writeln!(io::stderr().lock(), "{text}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: &Cli) -> Result<ExitCode> {
    match &cli.command {
        Command::Asset(args) => {
            let analysis = analyze_asset(args)?;
            write_json(
                &analysis,
                cli.compact,
                cli.max_output_bytes,
                cli.output.as_deref(),
            )?;
            // A produced report exits 0. `status` carries evidence completeness;
            // inherent partial/unsupported evidence is not a process failure. Only
            // an unreadable or unparseable file (the `?` above) exits nonzero.
            Ok(ExitCode::SUCCESS)
        }
        Command::Project(args) => {
            let (report, hard_failure) = analyze_project(args)?;
            write_json(
                &report,
                cli.compact,
                cli.max_output_bytes,
                cli.output.as_deref(),
            )?;
            Ok(if hard_failure {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            })
        }
    }
}

fn analyze_asset(args: &AssetArgs) -> Result<AssetAnalysis> {
    let read = read_package_file(&args.file)
        .with_context(|| format!("failed to read {}", args.file.display()))?;
    catch_decoder_panic(|| {
        let package = PackageView::parse_prefix(&read.bytes, read.file_len)
            .with_context(|| format!("failed to parse {}", args.file.display()))?;
        Ok(package.analyze(args.view.into()))
    })
    .map_err(|message| anyhow::anyhow!("failed to analyze {}: {message}", args.file.display()))?
}

fn analyze_project(args: &ProjectArgs) -> Result<(ProjectReport, bool)> {
    let layout = ProjectLayout::discover(&args.root)
        .with_context(|| format!("failed to discover project from {}", args.root.display()))?;
    let mounts = project_mounts(&layout, &args.mount)?;
    let scanner = ProjectScanner::with_mounts(layout.clone(), mounts);
    let options = ScanOptions {
        mode: if args.allow_partial {
            ScanMode::AllowPartial
        } else {
            ScanMode::Strict
        },
        cache: cache_policy(args),
    };
    // Strict exit 2 is reserved for hard scan failures (read/parse/index/mount/
    // cache). Inherent partial evidence — e.g. known-opaque compiled RigVM
    // bytecode or an unsupported package version — keeps a truthful non-complete
    // status but is not a process failure.
    let (index, hard_failure) = match scanner.scan(options) {
        Ok(index) => (index, false),
        Err(error) => (error.into_index(), true),
    };
    let (focused, focus_issues) = analyze_focused_assets(&index, &args.focus);
    // A focus failure is a hard failure under strict mode, but the report is
    // still produced so the caller never reads a stale --output as success.
    let focus_failure = !focus_issues.is_empty() && !args.allow_partial;
    let report = ProjectReport::from_index(&index, focused, focus_issues);
    Ok((report, hard_failure || focus_failure))
}

fn project_mounts(layout: &ProjectLayout, requested: &[String]) -> Result<MountTable> {
    MountTable::resolve(layout, requested).context("invalid --mount mapping")
}

fn cache_policy(args: &ProjectArgs) -> CachePathPolicy {
    if args.no_cache {
        CachePathPolicy::Disabled
    } else if let Some(path) = &args.cache_file {
        CachePathPolicy::CustomFile(path.clone())
    } else {
        CachePathPolicy::System
    }
}

/// A focus selection failure recorded in the report instead of aborting the
/// command, so the whole project scan is never discarded over one bad pattern.
struct FocusIssue {
    path: String,
    message: String,
}

fn analyze_focused_assets(
    index: &ProjectIndex,
    focus: &[String],
) -> (BTreeMap<String, AssetAnalysis>, Vec<FocusIssue>) {
    let mut analyses = BTreeMap::new();
    let mut issues = Vec::new();
    if focus.is_empty() {
        return (analyses, issues);
    }
    let mut selected = BTreeSet::new();
    for pattern in focus {
        let mut matched = false;
        for package in index.assets.keys() {
            if package_matches(pattern, package) {
                matched = true;
                selected.insert(package.clone());
            }
        }
        if !matched {
            issues.push(FocusIssue {
                path: pattern.clone(),
                message: format!("--focus pattern matched no indexed package: {pattern}"),
            });
        }
    }
    for package in selected {
        let record = &index.assets[&package];
        match read_package_file(&record.file_path) {
            Ok(read) => match catch_decoder_panic(|| {
                PackageView::parse_prefix(&read.bytes, read.file_len)
                    .map(|view| view.analyze(AssetView::Full))
            }) {
                Ok(Ok(analysis)) => {
                    analyses.insert(package, analysis);
                }
                // A focused package the parser deliberately does not target has no
                // full analysis to attach; the inventory record already reports it
                // as `unsupported`, so this is not a focus failure.
                Ok(Err(error)) if error.is_out_of_scope() => {}
                Ok(Err(error)) => issues.push(FocusIssue {
                    path: package.clone(),
                    message: format!("failed to parse focused package {package}: {error}"),
                }),
                Err(message) => issues.push(FocusIssue {
                    path: package.clone(),
                    message: format!("failed to analyze focused package {package}: {message}"),
                }),
            },
            Err(error) => issues.push(FocusIssue {
                path: package.clone(),
                message: format!("failed to read focused package {package}: {error}"),
            }),
        }
    }
    (analyses, issues)
}

fn package_matches(pattern: &str, package: &str) -> bool {
    let pattern = strip_asset_extension(pattern);
    let pattern = strip_object_name(pattern);
    glob_match(pattern, package)
}

fn strip_object_name(value: &str) -> &str {
    let slash = value.rfind('/').unwrap_or(0);
    match value[slash..].find('.') {
        Some(relative) => &value[..slash + relative],
        None => value,
    }
}

/// A glob token. `*` matches within a path segment; `**` matches across `/`.
enum GlobToken {
    Star,
    GlobStar,
    AnyChar,
    Literal(u8),
}

fn glob_tokens(pattern: &str) -> Vec<GlobToken> {
    let bytes = pattern.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'*' => {
                if bytes.get(i + 1) == Some(&b'*') {
                    tokens.push(GlobToken::GlobStar);
                    i += 2;
                    while bytes.get(i) == Some(&b'*') {
                        i += 1;
                    }
                } else {
                    tokens.push(GlobToken::Star);
                    i += 1;
                }
            }
            b'?' => {
                tokens.push(GlobToken::AnyChar);
                i += 1;
            }
            byte => {
                tokens.push(GlobToken::Literal(byte));
                i += 1;
            }
        }
    }
    tokens
}

fn glob_match(pattern: &str, value: &str) -> bool {
    let value = value.as_bytes();
    let value_len = value.len();
    let mut prev = vec![false; value_len + 1];
    let mut curr = vec![false; value_len + 1];
    prev[0] = true;
    for token in glob_tokens(pattern) {
        curr.iter_mut().for_each(|slot| *slot = false);
        match token {
            // `*` extends the match only over non-separator characters.
            GlobToken::Star => {
                curr[0] = prev[0];
                for index in 1..=value_len {
                    curr[index] = prev[index] || (curr[index - 1] && value[index - 1] != b'/');
                }
            }
            // `**` extends the match over any characters, separators included.
            GlobToken::GlobStar => {
                curr[0] = prev[0];
                for index in 1..=value_len {
                    curr[index] = prev[index] || curr[index - 1];
                }
            }
            GlobToken::AnyChar => {
                for index in 1..=value_len {
                    curr[index] = prev[index - 1] && value[index - 1] != b'/';
                }
            }
            GlobToken::Literal(byte) => {
                for index in 1..=value_len {
                    curr[index] = prev[index - 1] && byte.eq_ignore_ascii_case(&value[index - 1]);
                }
            }
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[value_len]
}

fn write_json<T: Serialize>(
    value: &T,
    compact: bool,
    max_output_bytes: Option<usize>,
    output: Option<&Path>,
) -> Result<()> {
    let text = match max_output_bytes {
        Some(budget) => budget::render_within_budget(value, budget, compact)?,
        None => render_json(value, compact)?,
    };
    match output {
        Some(path) => {
            // Write atomically: render to a sibling temp file, then rename it over the
            // target, so an interrupted run never leaves a truncated report that a
            // caller could read as a successful one. The sibling carries the process
            // id so two runs writing the same `-o` cannot race on one temp file.
            let mut tmp = path.as_os_str().to_os_string();
            tmp.push(format!(".{}.tmp", std::process::id()));
            let tmp = PathBuf::from(tmp);
            // A failure of either step must not leave the sibling behind: it is named
            // by process id, so nothing would ever reuse or clean it.
            if let Err(error) = fs::write(&tmp, format!("{text}\n")) {
                let _ = fs::remove_file(&tmp);
                return Err(error).with_context(|| format!("failed to write {}", tmp.display()));
            }
            if let Err(error) = fs::rename(&tmp, path) {
                let _ = fs::remove_file(&tmp);
                return Err(error).with_context(|| format!("failed to write {}", path.display()));
            }
            Ok(())
        }
        None => {
            let mut stdout = io::stdout().lock();
            stdout.write_all(text.as_bytes())?;
            stdout.write_all(b"\n")?;
            Ok(())
        }
    }
}

fn render_json<T: Serialize>(value: &T, compact: bool) -> Result<String> {
    if compact {
        serde_json::to_string(value).context("failed to render JSON")
    } else {
        serde_json::to_string_pretty(value).context("failed to render JSON")
    }
}

impl From<AssetViewArg> for AssetView {
    fn from(value: AssetViewArg) -> Self {
        match value {
            AssetViewArg::Summary => Self::Summary,
            AssetViewArg::Logic => Self::Logic,
            AssetViewArg::Properties => Self::Properties,
            AssetViewArg::References => Self::References,
            AssetViewArg::Full => Self::Full,
        }
    }
}

#[derive(Debug, Serialize)]
struct CommandFailure {
    schema_version: u32,
    status: &'static str,
    message: String,
}

#[derive(Debug, Serialize)]
struct ProjectReport {
    schema_version: u32,
    status: AnalysisStatus,
    layout: ProjectLayoutReport,
    mounts: Vec<ProjectMountReport>,
    entry_points: cc_uax_project::ProjectEntryPoints,
    reachability: cc_uax_project::ProjectReachability,
    analysis: cc_uax_project::ProjectAnalysisSummary,
    stats: cc_uax_project::ScanStats,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    inventory: Vec<ProjectAsset>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    forward: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    reverse: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    value_references: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    editor_only_references: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    ownership_closure: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    dependency_resolutions: Vec<cc_uax_project::DependencyResolution>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    focused_defaults: BTreeMap<String, Vec<cc_uax_project::DefaultValueResolution>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    macro_closures: BTreeMap<String, cc_uax_project::MacroClosure>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failures: Vec<ProjectIssue>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    diagnostics: Vec<ProjectIssue>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    focused: BTreeMap<String, AssetAnalysis>,
}

impl ProjectReport {
    fn from_index(
        index: &ProjectIndex,
        focused: BTreeMap<String, AssetAnalysis>,
        focus_issues: Vec<FocusIssue>,
    ) -> Self {
        let evidence_diagnostic = index
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.stage != ScanFailureStage::Cache);
        let has_hard_failure =
            !index.failures.is_empty() || !focus_issues.is_empty() || evidence_diagnostic;
        let status = if has_hard_failure {
            AnalysisStatus::Partial
        } else if index.analysis.status == AnalysisStatus::Unsupported {
            // Every scanned asset is unsupported (e.g. all future-version packages) and
            // nothing failed to scan; reflect that honestly instead of flattening to
            // partial, which the contract lists as a distinct status.
            AnalysisStatus::Unsupported
        } else if index.analysis.status == AnalysisStatus::Complete
            && focused
                .values()
                .all(|analysis| analysis.status == AnalysisStatus::Complete)
        {
            AnalysisStatus::Complete
        } else {
            AnalysisStatus::Partial
        };
        let inventory = index
            .assets
            .values()
            .map(ProjectAsset::from_record)
            .collect();
        let mut failures: Vec<ProjectIssue> = index
            .failures
            .iter()
            .map(|failure| ProjectIssue {
                stage: failure.stage,
                path: project_relative_path(index, &failure.path),
                severity: None,
                message: failure.message.clone(),
            })
            .collect();
        for issue in focus_issues {
            failures.push(ProjectIssue {
                stage: ScanFailureStage::Focus,
                path: issue.path,
                severity: None,
                message: issue.message,
            });
        }
        let diagnostics = index
            .diagnostics
            .iter()
            .map(|diagnostic| ProjectIssue {
                stage: diagnostic.stage,
                path: project_relative_path(index, &diagnostic.path),
                severity: Some(diagnostic.severity),
                message: diagnostic.message.clone(),
            })
            .collect();
        let focused_defaults = focused_defaults(index, &focused);
        let (catalogs, macro_issues) = macro_catalogs(index, &focused);
        let macro_closures = focused
            .iter()
            .filter_map(|(package, analysis)| {
                let semantic = analysis.blueprint_semantics.as_ref()?;
                (!semantic.macros.is_empty()).then(|| {
                    (package.clone(), {
                        let mut closure =
                            cc_uax_project::resolve_macro_closure(package, semantic, &catalogs);
                        for target in &closure.unresolved_targets {
                            if let Some(dependency) = package_path_from_object_path(target)
                                && let Some(issue) = macro_issues.get(&dependency)
                            {
                                closure.dependency_issues.insert(dependency, issue.clone());
                            }
                        }
                        closure
                    })
                })
            })
            .collect();
        Self {
            schema_version: PROJECT_REPORT_SCHEMA_VERSION,
            status,
            layout: ProjectLayoutReport::from_index(index),
            mounts: index
                .mounts
                .mounts()
                .iter()
                .map(|mount| ProjectMountReport {
                    package_root: mount.package_root().to_string(),
                    relative_path: project_relative_path(index, mount.disk_root()),
                })
                .collect(),
            entry_points: index.entry_points.clone(),
            reachability: index.reachability.clone(),
            analysis: index.analysis.clone(),
            stats: index.stats.clone(),
            inventory,
            forward: index.forward.clone(),
            reverse: index.reverse.clone(),
            value_references: index.value_references.clone(),
            editor_only_references: index.editor_only_references.clone(),
            ownership_closure: index.ownership_closure.clone(),
            dependency_resolutions: index.dependency_resolutions.clone(),
            focused_defaults,
            macro_closures,
            failures,
            diagnostics,
            focused,
        }
    }
}

fn focused_defaults(
    index: &ProjectIndex,
    focused: &BTreeMap<String, AssetAnalysis>,
) -> BTreeMap<String, Vec<cc_uax_project::DefaultValueResolution>> {
    let mut classes = Vec::new();
    for package in focused.keys() {
        let Some(record) = index.assets.get(package) else {
            continue;
        };
        for class in &record.analysis.resolution.classes {
            let class_path = if class.class.starts_with('/') {
                class.class.clone()
            } else {
                format!("{package}.{}", class.class)
            };
            classes.push(class_path);
        }
    }
    index.resolve_class_default_fields(&classes)
}

fn macro_catalogs(
    index: &ProjectIndex,
    focused: &BTreeMap<String, AssetAnalysis>,
) -> (
    BTreeMap<String, BlueprintSemantics>,
    BTreeMap<String, String>,
) {
    let mut issues = BTreeMap::new();
    let mut catalogs: BTreeMap<_, _> = focused
        .iter()
        .filter_map(|(p, a)| {
            a.blueprint_semantics
                .as_ref()
                .map(|s| (p.clone(), s.clone()))
        })
        .collect();
    let mut visited: BTreeSet<_> = focused.keys().cloned().collect();
    let mut queue: Vec<_> = catalogs
        .values()
        .flat_map(|s| s.macros.iter())
        .filter_map(|m| m.target_graph.as_deref())
        .filter_map(package_path_from_object_path)
        .collect();
    while let Some(package) = queue.pop() {
        if !visited.insert(package.clone()) {
            continue;
        }
        let Some(record) = index.assets.get(&package) else {
            issues.insert(
                package,
                "Macro dependency is not indexed in the supplied mounts".to_owned(),
            );
            continue;
        };
        let path = &record.file_path;
        let analysis = (|| -> std::result::Result<AssetAnalysis, String> {
            let bytes = read_package_file(path)
                .map_err(|e| format!("Failed to read macro dependency: {e}"))?;
            let view = PackageView::parse_prefix(&bytes.bytes, bytes.file_len)
                .map_err(|e| format!("Failed to parse macro dependency: {e}"))?;
            catch_decoder_panic(|| view.analyze(AssetView::Logic))
                .map_err(|e| format!("Failed to analyze macro dependency: {e}"))
        })();
        let semantic = match analysis {
            Ok(analysis) => match analysis.blueprint_semantics {
                Some(semantic) => semantic,
                None => {
                    issues.insert(
                        package,
                        "Dependency has no saved Blueprint semantic catalog".to_owned(),
                    );
                    continue;
                }
            },
            Err(error) => {
                issues.insert(package, error);
                continue;
            }
        };
        queue.extend(
            semantic
                .macros
                .iter()
                .filter_map(|m| m.target_graph.as_deref())
                .filter_map(package_path_from_object_path),
        );
        catalogs.insert(package, semantic);
    }
    (catalogs, issues)
}

#[derive(Debug, Serialize)]
struct ProjectLayoutReport {
    project_root: String,
    content_root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_file: Option<String>,
}

impl ProjectLayoutReport {
    fn from_index(index: &ProjectIndex) -> Self {
        Self {
            project_root: project_relative_path(index, index.layout.project_root()),
            content_root: project_relative_path(index, index.layout.content_root()),
            project_file: index
                .layout
                .project_file()
                .map(|path| project_relative_path(index, path)),
        }
    }
}

#[derive(Debug, Serialize)]
struct ProjectMountReport {
    package_root: String,
    relative_path: String,
}

#[derive(Debug, Serialize)]
struct ProjectAsset {
    package: String,
    relative_path: String,
    kind: AssetKind,
    ownership: AssetOwnership,
    analysis: cc_uax_project::AssetAnalysisSummary,
}

impl ProjectAsset {
    fn from_record(record: &cc_uax_project::AssetRecord) -> Self {
        Self {
            package: record.package_path.clone(),
            relative_path: record.relative_path.clone(),
            kind: record.asset_kind,
            ownership: record.ownership.clone(),
            analysis: record.analysis.inventory_summary(),
        }
    }
}

#[derive(Debug, Serialize)]
struct ProjectIssue {
    stage: ScanFailureStage,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    severity: Option<ScanDiagnosticSeverity>,
    message: String,
}

/// Placeholder for a path outside the project that the report must not print:
/// the default cache lives under the user's profile, and a report is shared.
const SYSTEM_CACHE_PATH_LABEL: &str = "<system cache directory>";

fn project_relative_path(index: &ProjectIndex, path: &Path) -> String {
    let Ok(relative) = path.strip_prefix(index.layout.project_root()) else {
        // Outside the project root there are only the cache file and mounts the
        // caller pointed elsewhere (a plugin listed in `AdditionalPluginDirectories`).
        // A `--cache-file` was named by the caller and can be echoed; a mount is
        // named by its package root instead of the absolute directory, and the
        // default cache lives under the user's profile and must not be printed.
        if index.cache_file.as_deref() == Some(path) {
            return path.to_string_lossy().replace('\\', "/");
        }
        let external_mount = index
            .mounts
            .mounts()
            .iter()
            .filter(|mount| !mount.disk_root().starts_with(index.layout.project_root()))
            .filter_map(|mount| Some((mount, path.strip_prefix(mount.disk_root()).ok()?)))
            .max_by_key(|(mount, _)| mount.disk_root().components().count());
        if let Some((mount, inside)) = external_mount {
            let label = format!("<mount {}>", mount.package_root());
            let inside = inside.to_string_lossy().replace('\\', "/");
            let inside = inside.trim_matches('/');
            return if inside.is_empty() {
                label
            } else {
                format!("{label}/{inside}")
            };
        }
        return SYSTEM_CACHE_PATH_LABEL.to_string();
    };
    let relative = relative
        .to_string_lossy()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    if relative.is_empty() {
        ".".to_string()
    } else {
        relative
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_contract_declares_the_code_schema_versions() {
        // report-contract.md is the single source of truth for schema numbers,
        // so the versions it declares must equal the constants the code emits.
        let contract = include_str!("../../../skills/cc-uax/references/report-contract.md");
        let marker = "schema version `";
        let declared: std::collections::BTreeSet<u32> = contract
            .match_indices(marker)
            .filter_map(|(index, _)| {
                let rest = &contract[index + marker.len()..];
                rest[..rest.find('`')?].parse::<u32>().ok()
            })
            .collect();
        assert!(
            !declared.is_empty(),
            "no schema versions declared in report-contract.md"
        );
        let expected: std::collections::BTreeSet<u32> = [
            cc_uax_core::ASSET_ANALYSIS_SCHEMA_VERSION,
            PROJECT_REPORT_SCHEMA_VERSION,
        ]
        .into();
        assert_eq!(
            declared, expected,
            "report-contract.md schema numbers drifted from the code constants"
        );
    }

    #[test]
    fn glob_matching_is_case_insensitive_and_supports_wildcards() {
        assert!(glob_match("/Game/**/BP_*", "/game/Actors/BP_Player"));
        assert!(glob_match("/Game/Map?", "/Game/Map1"));
        assert!(!glob_match("/Game/Map?", "/Game/Map12"));
        // `*` stays within a path segment; `**` crosses separators.
        assert!(glob_match(
            "/Game/Blueprints/*",
            "/Game/Blueprints/BP_Player"
        ));
        assert!(!glob_match(
            "/Game/Blueprints/*",
            "/Game/Blueprints/Sub/BP_Player"
        ));
        assert!(glob_match(
            "/Game/Blueprints/**",
            "/Game/Blueprints/Sub/BP_Player"
        ));
    }

    #[test]
    fn exact_package_match_is_supported() {
        assert!(package_matches(
            "/Game/Actors/BP_Player",
            "/Game/Actors/BP_Player"
        ));
        assert!(package_matches(
            "/Game/Actors/BP_Player.BP_Player_C",
            "/Game/Actors/BP_Player"
        ));
    }
}
