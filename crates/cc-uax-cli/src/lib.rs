pub mod args;
mod budget;
mod output;

use crate::args::{AssetArgs, AssetViewArg, Cli, Command, ProjectArgs};
use anyhow::{Context, Result};
use cc_uax_core::{AnalysisStatus, AssetAnalysis, AssetView, PackageView};
use cc_uax_project::{
    AssetKind, AssetOwnership, CachePathPolicy, MountTable, ProjectIndex, ProjectLayout,
    ProjectScanner, ScanDiagnosticSeverity, ScanFailureStage, ScanMode, ScanOptions,
    catch_decoder_panic, read_package_file, strip_asset_extension,
};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

/// Bumped to 22 for FText coverage, argument layouts and saved StateTree indices.
/// Bumped to 21 for bounded package headers and corrected version and evidence classification.
/// Bumped to 20 for external-package dependency ownership and corrected focused values.
/// Bumped to 19 for corrected reachability, default-field and coverage semantics.
/// Bumped to 18 for bounded default queries with Focus failures, independent cook
/// configurations, transitive ownership and plugin discovery failure evidence.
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
/// the 5.7–5.9 releases apart (all 1018) or 5.2 from 5.3 (both 1009).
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
pub const PROJECT_REPORT_SCHEMA_VERSION: u32 = 22;

pub fn run(cli: Cli) -> ExitCode {
    let result = match &cli.command {
        Command::Asset(args) => {
            if let Err(error) = output::validate(&cli, &args.file, None) {
                return fail(&cli, error, false);
            }
            analyze_asset(args)
                .and_then(|asset| render_report(asset, &cli))
                .map(|text| (text, ExitCode::SUCCESS))
        }
        Command::Project(args) => {
            let layout = ProjectLayout::discover(&args.root).with_context(|| {
                format!("failed to discover project from {}", args.root.display())
            });
            let policy = cache_policy(args);
            let cache = match &policy {
                CachePathPolicy::CustomFile(path) => Some(path.clone()),
                _ => layout
                    .as_ref()
                    .ok()
                    .and_then(|layout| policy.resolve(layout).ok().flatten()),
            };
            if let Err(error) = output::validate(&cli, &args.root, cache.as_deref()) {
                return fail(&cli, error, false);
            }
            layout
                .and_then(|layout| analyze_project(args, layout, policy))
                .and_then(|(report, failed)| {
                    let exit = if failed {
                        ExitCode::from(2)
                    } else {
                        ExitCode::SUCCESS
                    };
                    Ok((render_report(report, &cli)?, exit))
                })
        }
    };
    let (text, exit) = match result {
        Ok(result) => result,
        Err(error) => return fail(&cli, error, true),
    };
    match output::write(&cli, &text) {
        Ok(()) => exit,
        Err(error) => fail(&cli, error, false),
    }
}

// Never try a second write after an output refusal or a failed publish.
fn fail(cli: &Cli, error: anyhow::Error, write_document: bool) -> ExitCode {
    let schema_version = match &cli.command {
        Command::Asset(_) => cc_uax_core::ASSET_ANALYSIS_SCHEMA_VERSION,
        Command::Project(_) => PROJECT_REPORT_SCHEMA_VERSION,
    };
    let mut failure = CommandFailure {
        schema_version,
        status: "error",
        message: format!("{error:#}"),
    };
    let mut text = render_json(&failure, cli.compact).expect("error documents are serializable");
    if write_document
        && cli.output.is_some()
        && let Err(write_error) = output::write(cli, &text)
    {
        failure.message.push_str(&format!("; {write_error:#}"));
        text = render_json(&failure, cli.compact).expect("error documents are serializable");
    }
    let _ = writeln!(io::stderr().lock(), "{text}");
    ExitCode::FAILURE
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

fn analyze_project(
    args: &ProjectArgs,
    layout: ProjectLayout,
    cache: CachePathPolicy,
) -> Result<(ProjectReport, bool)> {
    let mounts = project_mounts(&layout, &args.mount)?;
    let scanner = ProjectScanner::with_mounts(layout, mounts);
    let options = ScanOptions {
        mode: if args.allow_partial {
            ScanMode::AllowPartial
        } else {
            ScanMode::Strict
        },
        cache,
    };
    // Strict exit 2 is reserved for hard scan failures (read/parse/index/mount/
    // cache). Inherent partial evidence — e.g. known-opaque compiled RigVM
    // bytecode or an unsupported package version — keeps a truthful non-complete
    // status but is not a process failure.
    let (index, hard_failure) = match scanner.scan(options) {
        Ok(index) => (index, false),
        Err(error) => (error.into_index(), true),
    };
    let (focused, mut focus_issues) = analyze_focused_assets(&index, &args.focus);
    let focused_defaults = match focused_defaults(&index, &focused) {
        Ok(defaults) => defaults,
        Err(error) => {
            focus_issues.push(FocusIssue {
                path: error.class().to_owned(),
                message: error.to_string(),
            });
            BTreeMap::new()
        }
    };
    // A focus failure is a hard failure under strict mode, but the report is
    // still produced so the caller never reads a stale --output as success.
    let focus_failure = !focus_issues.is_empty() && !args.allow_partial;
    let report = ProjectReport::from_index(index, focused, focused_defaults, focus_issues);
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
        let matches = package_matcher(pattern);
        for package in index.assets.keys() {
            if matches(package) {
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
    let selected: Vec<String> = selected.into_iter().collect();
    let outcomes = match rayon::ThreadPoolBuilder::new()
        .num_threads(focus_analysis_threads())
        .build()
    {
        Ok(pool) => pool.install(|| {
            selected
                .par_iter()
                .map(|package| analyze_focused_package(index, package))
                .collect::<Vec<_>>()
        }),
        Err(_) => selected
            .iter()
            .map(|package| analyze_focused_package(index, package))
            .collect(),
    };
    for (package, outcome) in selected.into_iter().zip(outcomes) {
        match outcome {
            FocusOutcome::Analyzed(analysis) => {
                analyses.insert(package, *analysis);
            }
            FocusOutcome::Skipped => {}
            FocusOutcome::Issue(issue) => issues.push(issue),
        }
    }
    (analyses, issues)
}

/// Most threads the focused analysis uses. Every focused analysis is kept for the
/// report anyway; the bound limits the transient decode memory of the packages
/// being analyzed at the same time.
const FOCUS_ANALYSIS_THREADS: usize = 8;

fn focus_analysis_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(FOCUS_ANALYSIS_THREADS)
}

enum FocusOutcome {
    Analyzed(Box<AssetAnalysis>),
    Skipped,
    Issue(FocusIssue),
}

fn analyze_focused_package(index: &ProjectIndex, package: &str) -> FocusOutcome {
    let record = &index.assets[package];
    let issue = |message: String| {
        FocusOutcome::Issue(FocusIssue {
            path: package.to_owned(),
            message,
        })
    };
    match read_package_file(&record.file_path) {
        Ok(read) => match catch_decoder_panic(|| {
            PackageView::parse_prefix(&read.bytes, read.file_len)
                .map(|view| view.analyze(AssetView::Full))
        }) {
            Ok(Ok(analysis)) => FocusOutcome::Analyzed(Box::new(analysis)),
            // A focused package the parser deliberately does not target has no
            // full analysis to attach; the inventory record already reports it
            // as `unsupported`, so this is not a focus failure.
            Ok(Err(error)) if error.is_out_of_scope() => FocusOutcome::Skipped,
            Ok(Err(error)) => issue(format!(
                "failed to parse focused package {package}: {error}"
            )),
            Err(message) => issue(format!(
                "failed to analyze focused package {package}: {message}"
            )),
        },
        Err(error) => issue(format!("failed to read focused package {package}: {error}")),
    }
}

fn package_matcher(pattern: &str) -> impl Fn(&str) -> bool + '_ {
    let pattern = strip_object_name(strip_asset_extension(pattern));
    let glob = pattern.contains(['*', '?']).then(|| glob_tokens(pattern));
    move |package| match &glob {
        Some(tokens) => glob_match(tokens, package),
        None => pattern.eq_ignore_ascii_case(package),
    }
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
    Literal(char),
}

fn glob_tokens(pattern: &str) -> Vec<GlobToken> {
    let mut tokens = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        tokens.push(match c {
            '*' if chars.next_if_eq(&'*').is_some() => {
                while chars.next_if_eq(&'*').is_some() {}
                GlobToken::GlobStar
            }
            '*' => GlobToken::Star,
            '?' => GlobToken::AnyChar,
            c => GlobToken::Literal(c),
        });
    }
    tokens
}

fn glob_match(tokens: &[GlobToken], value: &str) -> bool {
    // matches[i] tracks the first i tokens. A star can either consume the
    // current character or match nothing after the preceding token.
    let mut matches = vec![false; tokens.len() + 1];
    matches[0] = true;
    for (i, token) in tokens.iter().enumerate() {
        matches[i + 1] = matches[i] && matches!(token, GlobToken::Star | GlobToken::GlobStar);
    }
    for c in value.chars() {
        let mut diagonal = matches[0];
        matches[0] = false;
        for (i, token) in tokens.iter().enumerate() {
            let previous = matches[i + 1];
            matches[i + 1] = match token {
                GlobToken::Star => matches[i] || (previous && c != '/'),
                GlobToken::GlobStar => matches[i] || previous,
                GlobToken::AnyChar => diagonal && c != '/',
                GlobToken::Literal(literal) => diagonal && c.eq_ignore_ascii_case(literal),
            };
            diagonal = previous;
        }
    }
    matches[tokens.len()]
}

fn render_report<T: budget::BudgetSource>(value: T, cli: &Cli) -> Result<String> {
    match cli.max_output_bytes {
        Some(budget) => budget::render_within_budget(value, budget, cli.compact),
        None => render_json(&value, cli.compact),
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
        index: ProjectIndex,
        focused: BTreeMap<String, AssetAnalysis>,
        focused_defaults: BTreeMap<String, Vec<cc_uax_project::DefaultValueResolution>>,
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
                path: issue_path(&index, failure.stage, &failure.path),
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
                path: issue_path(&index, diagnostic.stage, &diagnostic.path),
                severity: Some(diagnostic.severity),
                message: diagnostic.message.clone(),
            })
            .collect();
        let macro_closures = index.focused_macro_closures(&focused);
        Self {
            schema_version: PROJECT_REPORT_SCHEMA_VERSION,
            status,
            layout: ProjectLayoutReport::from_index(&index),
            mounts: index
                .mounts
                .mounts()
                .iter()
                .map(|mount| ProjectMountReport {
                    package_root: mount.package_root().to_string(),
                    relative_path: project_relative_path(&index, mount.disk_root()),
                })
                .collect(),
            entry_points: index.entry_points,
            reachability: index.reachability,
            analysis: index.analysis,
            stats: index.stats,
            inventory,
            forward: index.forward,
            reverse: index.reverse,
            value_references: index.value_references,
            editor_only_references: index.editor_only_references,
            ownership_closure: index.ownership_closure,
            dependency_resolutions: index.dependency_resolutions,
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
) -> Result<
    BTreeMap<String, Vec<cc_uax_project::DefaultValueResolution>>,
    cc_uax_project::DefaultFieldError,
> {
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

const SYSTEM_CACHE_PATH_LABEL: &str = "<system cache directory>";

fn issue_path(index: &ProjectIndex, stage: ScanFailureStage, path: &Path) -> String {
    // A system cache can be redirected inside the project or a mount. Only
    // --cache-file opts into showing the path, regardless of its location.
    if stage == ScanFailureStage::Cache && index.cache_file.is_none() {
        return SYSTEM_CACHE_PATH_LABEL.to_owned();
    }
    project_relative_path(index, path)
}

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
        let asset = cc_uax_core::ASSET_ANALYSIS_SCHEMA_VERSION;
        let project = PROJECT_REPORT_SCHEMA_VERSION;
        let index = cc_uax_project::PROJECT_INDEX_SCHEMA_VERSION;
        let contract = include_str!("../../../skills/cc-uax/references/report-contract.md");
        let versions =
            format!("asset schema {asset}, project schema {project}, index schema {index}");
        for document in [
            contract,
            include_str!("../../../website/docs/guide/cli.md"),
            include_str!("../../../website/docs/zh/guide/cli.md"),
        ] {
            assert!(document.contains(&versions), "missing {versions}");
        }
        assert!(contract.contains(&format!("Asset reports use schema version `{asset}`")));
        assert!(contract.contains(&format!("Project reports use schema version `{project}`")));
        for (guide, labels) in [
            (
                include_str!("../../../website/docs/guide/architecture.md"),
                ["Asset", "project", "index"],
            ),
            (
                include_str!("../../../website/docs/zh/guide/architecture.md"),
                ["资产", "项目", "索引"],
            ),
        ] {
            for (label, version) in labels.into_iter().zip([asset, project, index]) {
                let expected = format!("{label} schema {version}");
                assert!(guide.contains(&expected), "missing {expected}");
            }
        }
    }

    #[test]
    fn glob_matching_is_case_insensitive_and_supports_wildcards() {
        let matches = |pattern: &str, value: &str| package_matcher(pattern)(value);
        assert!(matches("/Game/**/BP_*", "/game/Actors/BP_Player"));
        assert!(matches("/Game/Map?", "/Game/Map1"));
        assert!(!matches("/Game/Map?", "/Game/Map12"));
        assert!(matches("/Game/BP_?", "/Game/BP_猫"));
        assert!(!matches("/Game/BP_???", "/Game/BP_猫"));
        assert!(!matches("/Game/?", "/Game//"));
        assert!(matches("/Game/Blueprints/*", "/Game/Blueprints/BP_Player"));
        assert!(!matches(
            "/Game/Blueprints/*",
            "/Game/Blueprints/Sub/BP_Player"
        ));
        assert!(matches(
            "/Game/Blueprints/**",
            "/Game/Blueprints/Sub/BP_Player"
        ));
    }

    #[test]
    fn exact_package_match_is_supported() {
        for pattern in [
            "/Game/Actors/BP_Player",
            "/Game/Actors/BP_Player.BP_Player_C",
        ] {
            assert!(package_matcher(pattern)("/game/Actors/BP_Player"));
        }
    }
}
