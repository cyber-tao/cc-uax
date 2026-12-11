use crate::cache::{CacheEntry, CachedParse, ProjectCache};
use crate::entry_points::load_project_entry_points;
use crate::isolation::catch_decoder_panic;
use crate::package_file::{PackageBytes, read_package_file};
use crate::{
    Adjacency, AssetAnalysisSummary, AssetKind, AssetOwnership, AssetRecord, CachePathPolicy,
    ExternalPackageKind, MountTable, ProjectAnalysisSummary, ProjectEntryPoints, ProjectIndex,
    ProjectLayout, ProjectReachability, ProjectReachabilityRoot, RootResolution, ScanDiagnostic,
    ScanFailure, ScanFailureStage, ScanStats, package_path_from_relative, strip_asset_extension,
};
use rayon::prelude::*;

use cc_uax_core::{AnalysisStatus, AssetAnalysis, PackageView, collect_package_paths_from_value};
use std::collections::VecDeque;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

// Run options are inputs, never part of a report or a cache row, so they carry
// no serde derives; adding one back would quietly widen the JSON contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScanMode {
    #[default]
    Strict,
    AllowPartial,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScanOptions {
    pub mode: ScanMode,
    pub cache: CachePathPolicy,
}

#[derive(Debug, Clone)]
pub struct ProjectScanner {
    layout: ProjectLayout,
    mounts: MountTable,
}

impl ProjectScanner {
    /// A scanner over the default mount set; production callers resolve their
    /// mounts explicitly through [`Self::with_mounts`].
    #[cfg(test)]
    pub(crate) fn new(layout: ProjectLayout) -> Self {
        let mounts = MountTable::default_for(&layout);
        Self { layout, mounts }
    }

    pub fn with_mounts(layout: ProjectLayout, mounts: MountTable) -> Self {
        Self { layout, mounts }
    }

    pub fn scan(&self, options: ScanOptions) -> Result<ProjectIndex, ProjectScanError> {
        let mut failures = self.mounts.discovery_failures().to_vec();
        let (entry_points, mut diagnostics) = load_project_entry_points(&self.layout);
        let (mut files, skipped_symlinks) =
            collect_mounted_files(&self.mounts, &mut failures, &mut diagnostics);
        files.sort_by(|left, right| {
            left.package_root
                .cmp(&right.package_root)
                .then_with(|| normalized_path(&left.path).cmp(&normalized_path(&right.path)))
        });

        let discovered = files.len();
        let cache_open = open_cache(
            &options.cache,
            &self.layout,
            &mut failures,
            &mut diagnostics,
        );
        let mut cache = cache_open.cache;
        let mut fatal_cache_error = cache_open.fatal_error;
        let mut current_cache = HashMap::<String, CacheEntry>::new();
        let mut cache_hits = 0usize;
        let mut cache_misses = 0usize;
        let mut cached_parse_failures = 0usize;
        let mut bytes_read = 0u64;
        let mut records = Vec::new();
        let mut seen_packages = HashMap::<String, PathBuf>::new();

        // Three passes, because reading and analyzing a package is the only
        // expensive part and the only one that is independent per file.
        //
        // 1. Plan, in order: package path, duplicate rejection, extension, stat
        //    and cache lookup. All cheap, and all order-dependent — duplicate
        //    rejection in particular must keep the first file in scan order.
        // 2. Read and analyze the leftovers in parallel.
        // 3. Fold the results back in the original order, so the index is
        //    byte-identical to a serial scan.
        let mut steps = Vec::with_capacity(files.len());
        for file in files {
            let package_path =
                match package_path_from_relative(&file.relative_path, &file.package_root) {
                    Ok(package_path) => package_path,
                    Err(error) => {
                        steps.push(ScanStep::settled(SettledStep::failure(ScanFailure::new(
                            &file.path,
                            ScanFailureStage::Index,
                            error.to_string(),
                        ))));
                        continue;
                    }
                };
            let duplicate_key = package_path.to_ascii_lowercase();
            if let Some(previous) = seen_packages.get(&duplicate_key) {
                steps.push(ScanStep::settled(SettledStep::failure(ScanFailure::new(
                    &file.path,
                    ScanFailureStage::Index,
                    format!(
                        "duplicate package path {package_path}; first seen at {}",
                        previous.display()
                    ),
                ))));
                continue;
            }
            seen_packages.insert(duplicate_key, file.path.clone());

            let Some(asset_kind) = asset_kind(&file.path) else {
                steps.push(ScanStep::settled(SettledStep::failure(ScanFailure::new(
                    &file.path,
                    ScanFailureStage::Index,
                    "mapped file has no supported asset extension",
                ))));
                continue;
            };
            let (mtime, size) = match file_stamp(&file.path) {
                Ok(stamp) => stamp,
                Err(error) => {
                    steps.push(ScanStep::settled(SettledStep::failure(ScanFailure::new(
                        &file.path,
                        ScanFailureStage::Read,
                        error,
                    ))));
                    continue;
                }
            };
            let cache_key = normalized_path(&file.path);
            let cached = cache
                .as_ref()
                .and_then(|cache| cache.lookup(&cache_key, mtime, size))
                .cloned();
            if let Some(entry) = cached {
                // Counted per branch, not up front: a fresh `Ok` entry with no
                // stored analysis still needs a full re-read, and calling that
                // a hit made warm-cache stats claim work that did not happen.
                match entry.parse {
                    CachedParse::Ok => {
                        if let Some(analysis) = &entry.analysis {
                            let record = ScanRecord {
                                package_path,
                                mount_root: file.package_root,
                                file_path: file.path,
                                relative_path: file.relative_path.clone(),
                                asset_kind,
                                ownership: classify_ownership(&file.relative_path),
                                forward_references: entry.references.iter().cloned().collect(),
                                value_references: analysis.value_only_packages(),
                                owned_sublevels: entry.owned_sublevels.iter().cloned().collect(),
                                editor_only_references: entry
                                    .editor_only_references
                                    .iter()
                                    .cloned()
                                    .collect(),
                                analysis: Arc::clone(analysis),
                            };
                            steps.push(ScanStep::settled(
                                SettledStep::record(record)
                                    .with_cache(cache_key, entry)
                                    .with_cache_hit(),
                            ));
                            continue;
                        }
                    }
                    CachedParse::Unsupported => {
                        // A row that carries its summary replays exactly what the
                        // cold scan recorded; one without falls back to the reason.
                        let analysis = entry.analysis.clone().unwrap_or_else(|| {
                            Arc::new(AssetAnalysisSummary::unsupported(
                                entry
                                    .reason
                                    .clone()
                                    .unwrap_or_else(unsupported_package_fallback_reason),
                            ))
                        });
                        let record = ScanRecord {
                            package_path,
                            mount_root: file.package_root,
                            file_path: file.path,
                            relative_path: file.relative_path.clone(),
                            asset_kind,
                            ownership: classify_ownership(&file.relative_path),
                            forward_references: entry.references.iter().cloned().collect(),
                            value_references: BTreeSet::new(),
                            owned_sublevels: BTreeSet::new(),
                            editor_only_references: BTreeSet::new(),
                            analysis,
                        };
                        steps.push(ScanStep::settled(
                            SettledStep::record(record)
                                .with_cache(cache_key, entry)
                                .with_cache_hit(),
                        ));
                        continue;
                    }
                    CachedParse::Failed => {
                        let failure = ScanFailure::new(
                            &file.path,
                            ScanFailureStage::Parse,
                            entry
                                .reason
                                .clone()
                                .unwrap_or_else(|| "cached package parse failure".to_string()),
                        );
                        steps.push(ScanStep::settled(
                            SettledStep::failure(failure)
                                .with_cache(cache_key, entry)
                                .with_cache_hit()
                                .with_cached_parse_failure(),
                        ));
                        continue;
                    }
                }
                // Fresh entry that carried no analysis: fall through to re-read it.
            }
            if cache.is_some() {
                cache_misses += 1;
            }
            steps.push(ScanStep::Pending(PendingRead {
                file,
                package_path,
                asset_kind,
                mtime,
                size,
                cache_key,
            }));
        }

        let parsed_assets = read_pending_assets(&steps);

        let caching = cache.is_some();
        let mut parsed_assets = parsed_assets.into_iter();
        for step in steps {
            let pending = match step {
                ScanStep::Settled(settled) => {
                    if settled.cache_hit {
                        cache_hits += 1;
                    }
                    if settled.cached_parse_failure {
                        cached_parse_failures += 1;
                    }
                    if let Some((key, entry)) = settled.cache {
                        current_cache.insert(key, entry);
                    }
                    records.extend(settled.record);
                    failures.extend(settled.failure);
                    continue;
                }
                ScanStep::Pending(pending) => pending,
            };
            let ReadOutcome {
                bytes_read: read,
                result: parsed,
            } = parsed_assets
                .next()
                .expect("one parse result per pending read");
            bytes_read += read;
            let PendingRead {
                file,
                package_path,
                asset_kind,
                mtime,
                size,
                cache_key,
            } = pending;
            let parsed = match parsed {
                Ok(parsed) => parsed,
                Err(ParseFileError::Read(message)) => {
                    failures.push(ScanFailure::new(
                        &file.path,
                        ScanFailureStage::Read,
                        message,
                    ));
                    continue;
                }
                Err(ParseFileError::Parse(message)) => {
                    failures.push(ScanFailure::new(
                        &file.path,
                        ScanFailureStage::Parse,
                        &message,
                    ));
                    if caching {
                        current_cache.insert(
                            cache_key,
                            CacheEntry {
                                mtime,
                                size,
                                parse: CachedParse::Failed,
                                references: Vec::new(),
                                owned_sublevels: Vec::new(),
                                editor_only_references: Vec::new(),
                                analysis: None,
                                reason: Some(message),
                            },
                        );
                    }
                    continue;
                }
                // A package the parser deliberately does not target is truthful
                // `unsupported` evidence about a real asset, not a scan failure,
                // so it is indexed instead of aborting a strict scan.
                Err(ParseFileError::Unsupported { reason }) => {
                    let analysis = Arc::new(AssetAnalysisSummary::unsupported(reason.clone()));
                    if caching {
                        current_cache.insert(
                            cache_key.clone(),
                            CacheEntry {
                                mtime,
                                size,
                                parse: CachedParse::Unsupported,
                                references: Vec::new(),
                                owned_sublevels: Vec::new(),
                                editor_only_references: Vec::new(),
                                analysis: Some(Arc::clone(&analysis)),
                                reason: Some(reason),
                            },
                        );
                    }
                    records.push(ScanRecord {
                        package_path,
                        mount_root: file.package_root,
                        file_path: file.path,
                        relative_path: file.relative_path.clone(),
                        asset_kind,
                        ownership: classify_ownership(&file.relative_path),
                        forward_references: BTreeSet::new(),
                        value_references: BTreeSet::new(),
                        owned_sublevels: BTreeSet::new(),
                        editor_only_references: BTreeSet::new(),
                        analysis,
                    });
                    continue;
                }
            };
            let analysis = Arc::new(parsed.analysis);
            if caching {
                current_cache.insert(
                    cache_key,
                    CacheEntry {
                        mtime,
                        size,
                        parse: CachedParse::Ok,
                        references: parsed.references.clone(),
                        owned_sublevels: parsed.owned_sublevels.iter().cloned().collect(),
                        editor_only_references: parsed.editor_only_references.clone(),
                        analysis: Some(Arc::clone(&analysis)),
                        reason: None,
                    },
                );
            }
            records.push(ScanRecord {
                package_path,
                mount_root: file.package_root,
                file_path: file.path,
                relative_path: file.relative_path.clone(),
                asset_kind,
                ownership: classify_ownership(&file.relative_path),
                forward_references: parsed.references.into_iter().collect(),
                value_references: analysis.value_only_packages(),
                owned_sublevels: parsed.owned_sublevels,
                editor_only_references: parsed.editor_only_references.into_iter().collect(),
                analysis,
            });
        }

        if let Some(cache) = cache.as_mut()
            && let Err(message) = cache.store(&current_cache)
        {
            fatal_cache_error |= record_cache_issue(
                &options.cache,
                self.layout.project_root(),
                message,
                &mut failures,
                &mut diagnostics,
            );
        }

        drop(cache);
        drop(current_cache);
        let records = records.into_iter().map(ScanRecord::into_record).collect();
        let mut index = build_project_index(
            self.layout.clone(),
            self.mounts.clone(),
            entry_points,
            records,
            failures,
            diagnostics,
            discovered,
        );
        index.stats.skipped_symlinks = skipped_symlinks;
        index.stats.cache_hits = cache_hits;
        index.stats.cache_misses = cache_misses;
        index.stats.cached_parse_failures = cached_parse_failures;
        index.stats.bytes_read = bytes_read;
        if let CachePathPolicy::CustomFile(path) = &options.cache {
            index.cache_file = Some(path.clone());
        }
        let hard_failure = index.failures.iter().any(|failure| failure.stage.is_hard());
        if options.mode == ScanMode::Strict && (fatal_cache_error || hard_failure) {
            return Err(ProjectScanError {
                index: Box::new(index),
            });
        }
        Ok(index)
    }
}

/// A mapped file after the ordered, cheap part of the scan has run.
enum ScanStep {
    Settled(Box<SettledStep>),
    Pending(PendingRead),
}

impl ScanStep {
    fn settled(settled: SettledStep) -> Self {
        Self::Settled(Box::new(settled))
    }
}

/// A file resolved without reading it: rejected during indexing, or served whole
/// from the cache.
#[derive(Default)]
struct SettledStep {
    record: Option<ScanRecord>,
    failure: Option<ScanFailure>,
    cache: Option<(String, CacheEntry)>,
    cache_hit: bool,
    cached_parse_failure: bool,
}

impl SettledStep {
    fn record(record: ScanRecord) -> Self {
        Self {
            record: Some(record),
            ..Self::default()
        }
    }

    fn failure(failure: ScanFailure) -> Self {
        Self {
            failure: Some(failure),
            ..Self::default()
        }
    }

    fn with_cache(mut self, key: String, entry: CacheEntry) -> Self {
        self.cache = Some((key, entry));
        self
    }

    fn with_cache_hit(mut self) -> Self {
        self.cache_hit = true;
        self
    }

    fn with_cached_parse_failure(mut self) -> Self {
        self.cached_parse_failure = true;
        self
    }
}

struct ScanRecord {
    package_path: String,
    mount_root: String,
    file_path: PathBuf,
    relative_path: String,
    asset_kind: AssetKind,
    ownership: AssetOwnership,
    forward_references: BTreeSet<String>,
    value_references: BTreeSet<String>,
    owned_sublevels: BTreeSet<String>,
    editor_only_references: BTreeSet<String>,
    analysis: Arc<AssetAnalysisSummary>,
}

impl ScanRecord {
    fn into_record(self) -> AssetRecord {
        AssetRecord {
            package_path: self.package_path,
            mount_root: self.mount_root,
            file_path: self.file_path,
            relative_path: self.relative_path,
            asset_kind: self.asset_kind,
            ownership: self.ownership,
            forward_references: self.forward_references,
            value_references: self.value_references,
            owned_sublevels: self.owned_sublevels,
            editor_only_references: self.editor_only_references,
            analysis: Arc::unwrap_or_clone(self.analysis),
        }
    }
}

/// A file this large can decode into a value tree many times its size (a 115 MB
/// ChaosCache package needed over 10 GB), so such files are throttled separately
/// from ordinary assets.
const LARGE_PACKAGE_FILE_BYTES: i64 = 16 * 1024 * 1024;

/// Heavy decodes allowed in memory at once. Each can hold gigabytes, so the cap
/// bounds the peak while the small files keep every global worker busy.
const LARGE_PACKAGE_CONCURRENCY: usize = 2;

/// A file that still has to be read, parsed and analyzed.
struct PendingRead {
    file: MountedFile,
    package_path: String,
    asset_kind: AssetKind,
    mtime: i64,
    size: i64,
    cache_key: String,
}

/// Reads and analyzes every pending file, in parallel, returning one result per
/// pending step in step order.
///
/// This is the whole cost of a cold scan — on a 10,000-asset project the serial
/// version spent minutes here — and each file is independent: it is read from
/// disk, parsed and analyzed with no shared state. Ordering is restored by the
/// caller, which folds these results back in step order, so the index does not
/// depend on how the work was scheduled.
///
/// Decode time and memory grow with file size, and a few huge packages sit next
/// to each other in scan order. Work is started largest first, one item per
/// task, so rayon never leaves a run of heavy files to a single worker, and the
/// large ones run on a small dedicated pool so only a couple are in memory at
/// once without occupying the global workers the small files need.
fn read_pending_assets(steps: &[ScanStep]) -> Vec<ReadOutcome> {
    let mut pending: Vec<(usize, &PendingRead)> = steps
        .iter()
        .filter_map(|step| match step {
            ScanStep::Pending(pending) => Some(pending),
            ScanStep::Settled(_) => None,
        })
        .enumerate()
        .collect();
    pending.sort_by_key(|&(index, pending)| (std::cmp::Reverse(pending.size), index));
    let split = pending.partition_point(|(_, pending)| pending.size >= LARGE_PACKAGE_FILE_BYTES);
    let (large, small) = pending.split_at(split);
    let read_all = |items: &[(usize, &PendingRead)]| -> Vec<(usize, ReadOutcome)> {
        items
            .par_iter()
            .with_max_len(1)
            .map(|&(index, pending)| (index, read_asset(&pending.file.path)))
            .collect()
    };
    let mut outcomes = match rayon::ThreadPoolBuilder::new()
        .num_threads(LARGE_PACKAGE_CONCURRENCY)
        .build()
    {
        Ok(large_pool) => std::thread::scope(|scope| {
            let large_outcomes = scope.spawn(|| large_pool.install(|| read_all(large)));
            let mut outcomes = read_all(small);
            match large_outcomes.join() {
                Ok(large_outcomes) => outcomes.extend(large_outcomes),
                Err(payload) => std::panic::resume_unwind(payload),
            }
            outcomes
        }),
        Err(_) => {
            let mut outcomes = read_all(small);
            outcomes.extend(read_all(large));
            outcomes
        }
    };
    outcomes.sort_unstable_by_key(|&(index, _)| index);
    outcomes.into_iter().map(|(_, outcome)| outcome).collect()
}

#[derive(Debug)]
pub struct ProjectScanError {
    index: Box<ProjectIndex>,
}

impl ProjectScanError {
    pub fn index(&self) -> &ProjectIndex {
        &self.index
    }

    pub fn into_index(self) -> ProjectIndex {
        *self.index
    }
}

impl fmt::Display for ProjectScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "project scan failed with {} failure(s) across {} discovered asset(s)",
            self.index.failures.len(),
            self.index.stats.discovered
        )
    }
}

impl std::error::Error for ProjectScanError {}

pub(crate) fn build_project_index(
    layout: ProjectLayout,
    mounts: MountTable,
    entry_points: ProjectEntryPoints,
    mut records: Vec<AssetRecord>,
    mut failures: Vec<ScanFailure>,
    diagnostics: Vec<ScanDiagnostic>,
    discovered: usize,
) -> ProjectIndex {
    let mut canonical = records
        .iter()
        .map(|record| {
            (
                record.package_path.to_ascii_lowercase(),
                record.package_path.clone(),
            )
        })
        .collect::<HashMap<_, _>>();
    // Normalize repeated external references (no project record) to their first-seen
    // casing so one target does not appear under multiple cases in adjacency.
    for record in &records {
        for reference in &record.forward_references {
            canonical
                .entry(reference.to_ascii_lowercase())
                .or_insert_with(|| reference.clone());
        }
    }
    for record in &mut records {
        // UE writes a package's own name into SoftPackageReferences (e.g. a
        // Blueprint's GeneratedClass). That is not a cross-package edge, so drop
        // the self-reference here; the asset-level `references.soft` still keeps
        // the serialized fact.
        let self_key = record.package_path.to_ascii_lowercase();
        record.forward_references = record
            .forward_references
            .iter()
            .filter(|reference| reference.to_ascii_lowercase() != self_key)
            .map(|reference| {
                canonical
                    .get(&reference.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| reference.clone())
            })
            .collect();
        // Value-level edges are only useful where they name something the scan
        // actually indexed: a path typed into a pin can be a stale or external
        // name, and seeding `canonical` from it would invent a target.
        record.value_references = record
            .value_references
            .iter()
            .filter(|reference| reference.to_ascii_lowercase() != self_key)
            .filter_map(|reference| canonical.get(&reference.to_ascii_lowercase()).cloned())
            .collect();
        // A subset of the forward edges, so it is canonicalized the same way and
        // an edge that did not survive there does not survive here.
        record.editor_only_references = record
            .editor_only_references
            .iter()
            .filter(|reference| reference.to_ascii_lowercase() != self_key)
            .map(|reference| {
                canonical
                    .get(&reference.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| reference.clone())
            })
            .filter(|reference| record.forward_references.contains(reference))
            .collect();
    }

    resolve_external_ownership(&mut records, &mut failures);
    let mut assets = BTreeMap::new();
    for record in records {
        assets.insert(record.package_path.clone(), record);
    }

    let mut forward = Adjacency::new();
    let mut reverse = Adjacency::new();
    let mut value_references = Adjacency::new();
    let mut editor_only_references = Adjacency::new();
    let mut ownership = BTreeMap::<String, BTreeSet<String>>::new();
    let mut stats = ScanStats {
        discovered,
        indexed: assets.len(),
        ..ScanStats::default()
    };
    for record in assets.values() {
        forward.insert(
            record.package_path.clone(),
            record.forward_references.clone(),
        );
        for reference in &record.forward_references {
            reverse
                .entry(reference.clone())
                .or_default()
                .insert(record.package_path.clone());
        }
        if !record.value_references.is_empty() {
            value_references.insert(record.package_path.clone(), record.value_references.clone());
        }
        if !record.editor_only_references.is_empty() {
            editor_only_references.insert(
                record.package_path.clone(),
                record.editor_only_references.clone(),
            );
        }
        if let AssetOwnership::External {
            external_kind,
            owner_package,
        } = &record.ownership
        {
            match external_kind {
                ExternalPackageKind::Actor => stats.external_actors += 1,
                ExternalPackageKind::Object => stats.external_objects += 1,
            }
            if let Some(owner) = owner_package {
                stats.owned_external_packages += 1;
                ownership
                    .entry(owner.clone())
                    .or_default()
                    .insert(record.package_path.clone());
            } else {
                stats.unowned_external_packages += 1;
            }
        }
    }
    let failed_asset_count = failures
        .iter()
        .filter(|failure| {
            matches!(
                failure.stage,
                ScanFailureStage::Read | ScanFailureStage::Parse | ScanFailureStage::Index
            )
        })
        .map(|failure| normalized_path(&failure.path))
        .collect::<BTreeSet<_>>()
        .len();
    let mut ownership_closure = build_ownership_closure(&assets, &ownership);
    attach_sublevel_ownership(&assets, &mut ownership_closure);
    let reachability = build_project_reachability(
        &entry_points,
        &assets,
        &ReachabilityGraphs {
            forward: &forward,
            reverse: &reverse,
            value_references: &value_references,
            editor_only_references: &editor_only_references,
            ownership_closure: &ownership_closure,
            canonical: &canonical,
        },
        failed_asset_count,
    );
    // `stats.failed` counts asset-level failures (read/parse/index of a discovered
    // asset) so the accounting `discovered == indexed + failed` holds — and can
    // fail: a discovered file the planning passes neither indexed nor recorded a
    // failure for shows up as a mismatch, which a remainder counter used to hide.
    // Infrastructure failures (mount/discovery/ownership/cache) are about the scan,
    // not a discovered asset; they stay visible in `failures` and `analysis.scan_failures`.
    stats.failed = failed_asset_count;
    debug_assert_eq!(
        discovered,
        assets.len() + failed_asset_count,
        "every discovered file must be indexed or recorded as a failure"
    );
    let analysis = ProjectAnalysisSummary::aggregate(
        assets.values().map(|record| &record.analysis),
        failures.len(),
    );
    let dependency_resolutions =
        crate::resolution::dependency_resolutions(&assets, &mounts, &failures);

    ProjectIndex {
        layout,
        mounts,
        entry_points,
        analysis,
        assets,
        forward,
        reverse,
        value_references,
        editor_only_references,
        dependency_resolutions,
        ownership,
        ownership_closure,
        reachability,
        stats,
        failures,
        diagnostics,
        cache_file: None,
        canonical_lookup: HashMap::new(),
    }
    .with_canonical_lookup()
}

/// The graphs reachability is computed over. `forward`, `value_references` and
/// `ownership_closure` are traversed; `reverse` only answers whether an
/// unreachable asset is also isolated, and `editor_only_references` marks the
/// `forward` edges to leave out when asking what a runtime build reaches.
struct ReachabilityGraphs<'a> {
    forward: &'a Adjacency,
    reverse: &'a Adjacency,
    value_references: &'a Adjacency,
    editor_only_references: &'a Adjacency,
    ownership_closure: &'a BTreeMap<String, BTreeSet<String>>,
    canonical: &'a HashMap<String, String>,
}

fn build_project_reachability(
    entry_points: &ProjectEntryPoints,
    assets: &BTreeMap<String, AssetRecord>,
    graphs: &ReachabilityGraphs<'_>,
    failed_assets: usize,
) -> ProjectReachability {
    let ReachabilityGraphs {
        forward,
        reverse,
        value_references,
        editor_only_references,
        ownership_closure,
        canonical,
    } = *graphs;
    let (configured_roots, roots) = configured_roots(entry_points, assets, canonical);

    let (reachable_runtime_packages, ownership_closure_members) = walk_reachable(
        &roots,
        forward,
        Some(value_references),
        ownership_closure,
        canonical,
    );
    // Walked a second time without the value-level edges so the difference is
    // reported rather than asserted: it is the measured size of what a
    // linker-table-only reference graph misses.
    let value_reference_only_reachable = if value_references.is_empty() {
        BTreeSet::new()
    } else {
        let (table_reachable, _) =
            walk_reachable(&roots, forward, None, ownership_closure, canonical);
        reachable_runtime_packages
            .difference(&table_reachable)
            .cloned()
            .collect()
    };

    // What stays reachable once every edge UE recorded as editor-only is dropped
    // (same roots, ownership closure and value-level edges); what this loses is
    // reachable only through build-time dependencies.
    let editor_only_reachable = if editor_only_references.is_empty() {
        BTreeSet::new()
    } else {
        let game_forward: Adjacency = forward
            .iter()
            .map(|(package, targets)| {
                let targets = match editor_only_references.get(package) {
                    Some(editor_only) => targets.difference(editor_only).cloned().collect(),
                    None => targets.clone(),
                };
                (package.clone(), targets)
            })
            .collect();
        let (game_reachable, _) = walk_reachable(
            &roots,
            &game_forward,
            Some(value_references),
            ownership_closure,
            canonical,
        );
        reachable_runtime_packages
            .difference(&game_reachable)
            .cloned()
            .collect()
    };

    let mut unreachable_project_assets = BTreeSet::new();
    let mut isolated_project_assets = BTreeSet::new();
    let mut partial_packages = BTreeSet::new();
    let mut unsupported_packages = BTreeSet::new();
    let value_referenced = value_references.values().flatten().collect::<BTreeSet<_>>();
    for (package, record) in assets {
        match record.analysis.status {
            AnalysisStatus::Partial => {
                partial_packages.insert(package.clone());
            }
            AnalysisStatus::Unsupported => {
                unsupported_packages.insert(package.clone());
            }
            AnalysisStatus::Complete => {}
        }
        if matches!(record.ownership, AssetOwnership::ProjectAsset)
            && !reachable_runtime_packages.contains(package)
        {
            unreachable_project_assets.insert(package.clone());
            // `/Script` modules and packages outside every mount are not indexed
            // assets, and every real package imports some of them, so only an edge
            // to an indexed package counts. `value_references` targets are indexed
            // by construction.
            let no_forward = forward.get(package).is_none_or(|targets| {
                targets
                    .iter()
                    .all(|target| target == package || !assets.contains_key(target))
            }) && value_references.get(package).is_none_or(BTreeSet::is_empty);
            // `reverse` and `value_referenced` only hold indexed referencers.
            let no_reverse = reverse.get(package).is_none_or(BTreeSet::is_empty)
                && !value_referenced.contains(package);
            if no_forward && no_reverse {
                isolated_project_assets.insert(package.clone());
            }
        }
    }

    ProjectReachability {
        configured_roots,
        reachable_runtime_packages,
        ownership_closure_members,
        value_reference_only_reachable,
        editor_only_reachable,
        unreachable_project_assets,
        isolated_project_assets,
        partial_packages,
        unsupported_packages,
        failed_assets,
    }
}

/// Breadth-first walk from the configured roots, following ownership closures,
/// linker-table edges, and optionally the value-level edges.
///
/// Returns the reachable packages and the closure members pulled in along the
/// way. `value_references` is a parameter rather than a fixed input so the same
/// walk can measure reachability with and without that evidence.
fn walk_reachable(
    roots: &[String],
    forward: &Adjacency,
    value_references: Option<&Adjacency>,
    ownership_closure: &BTreeMap<String, BTreeSet<String>>,
    canonical: &HashMap<String, String>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut reachable = BTreeSet::new();
    let mut closure_members = BTreeSet::new();
    let mut queue = roots.iter().cloned().collect::<VecDeque<_>>();
    while let Some(package) = queue.pop_front() {
        if !reachable.insert(package.clone()) {
            continue;
        }
        if let Some(closure) = ownership_closure.get(&package) {
            for member in closure {
                if member != &package {
                    closure_members.insert(member.clone());
                }
                if !reachable.contains(member) {
                    queue.push_back(member.clone());
                }
            }
        }
        let edges = std::iter::once(forward.get(&package))
            .chain(std::iter::once(
                value_references.and_then(|edges| edges.get(&package)),
            ))
            .flatten()
            .flatten();
        for reference in edges {
            if let Some(resolved) = canonical_package(canonical, reference)
                && !reachable.contains(&resolved)
            {
                queue.push_back(resolved);
            }
        }
    }
    (reachable, closure_members)
}

/// The configured roots to report, and the packages the reachability walk starts
/// from. They differ because a cook directory is one reported root that seeds
/// every indexed package beneath it: listing each of those packages as a root made
/// the report skeleton, which the output budget never trims, as large as the
/// project.
fn configured_roots(
    entry_points: &ProjectEntryPoints,
    assets: &BTreeMap<String, AssetRecord>,
    canonical: &HashMap<String, String>,
) -> (Vec<ProjectReachabilityRoot>, Vec<String>) {
    let mut roots = Vec::new();
    for reference in entry_points.defaults.values() {
        roots.push(reachability_root(None, reference, assets, canonical));
    }
    for (platform, references) in &entry_points.platforms {
        for reference in references.values() {
            roots.push(reachability_root(
                Some(platform),
                reference,
                assets,
                canonical,
            ));
        }
    }
    // Cook roots are what a build actually ships, so they are roots in their own
    // right. `GameDefaultMap` is frequently a developer map, which left the real
    // shipped maps looking unreachable.
    for reference in &entry_points.cook_roots {
        roots.push(reachability_root(None, reference, assets, canonical));
    }
    let mut seeds = roots
        .iter()
        .filter_map(|root| root.resolved_package.clone())
        .collect::<Vec<_>>();
    for reference in &entry_points.cook_directories {
        let directory = reference.package_path.trim_end_matches('/');
        let prefix = format!("{directory}/").to_ascii_lowercase();
        let matched = assets
            .keys()
            .filter(|package| package.to_ascii_lowercase().starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        // A directory is not a package name, so it can be neither resolved to one
        // nor merely referenced.
        roots.push(ProjectReachabilityRoot {
            key: reference.key.clone(),
            platform: None,
            source: reference.source.clone(),
            object_path: reference.object_path.clone(),
            package_path: directory.to_string(),
            resolved_package: None,
            resolution: if matched.is_empty() {
                RootResolution::Unresolved
            } else {
                RootResolution::Indexed
            },
            matched_packages: matched.len(),
        });
        seeds.extend(matched);
    }
    (roots, seeds)
}

fn reachability_root(
    platform: Option<&String>,
    reference: &crate::ConfigReference,
    assets: &BTreeMap<String, AssetRecord>,
    canonical: &HashMap<String, String>,
) -> ProjectReachabilityRoot {
    let resolved_package = canonical_package(canonical, &reference.package_path);
    // `canonical` also holds every reference *target*, including packages under no
    // scanned mount, so a resolved name alone never proved the root exists here.
    let resolution = match &resolved_package {
        Some(package) if assets.contains_key(package) => RootResolution::Indexed,
        Some(_) => RootResolution::ReferencedOnly,
        None => RootResolution::Unresolved,
    };
    ProjectReachabilityRoot {
        key: reference.key.clone(),
        platform: platform.cloned(),
        source: reference.source.clone(),
        object_path: reference.object_path.clone(),
        package_path: reference.package_path.clone(),
        resolved_package,
        resolution,
        matched_packages: 0,
    }
}

fn canonical_package(canonical: &HashMap<String, String>, package: &str) -> Option<String> {
    canonical.get(&package.to_ascii_lowercase()).cloned()
}

#[derive(Debug)]
struct MountedFile {
    path: PathBuf,
    package_root: String,
    relative_path: String,
}

fn collect_mounted_files(
    mounts: &MountTable,
    failures: &mut Vec<ScanFailure>,
    diagnostics: &mut Vec<ScanDiagnostic>,
) -> (Vec<MountedFile>, usize) {
    let mut files = Vec::new();
    let mut skipped_symlinks = 0usize;
    let mut seen_mounts = HashMap::<String, PathBuf>::new();
    let mut seen_roots = HashMap::<String, String>::new();
    let mut seen_files = HashMap::<String, String>::new();
    for mount in mounts.mounts() {
        let package_key = mount.package_root().to_ascii_lowercase();
        if let Some(previous) = seen_mounts.get(&package_key) {
            failures.push(ScanFailure::new(
                mount.disk_root(),
                ScanFailureStage::Mount,
                format!(
                    "duplicate mount package root {}; first mapped to {}",
                    mount.package_root(),
                    previous.display()
                ),
            ));
            continue;
        }
        let disk_key = normalized_path(mount.disk_root());
        if let Some(previous) = seen_roots.get(&disk_key) {
            failures.push(ScanFailure::new(
                mount.disk_root(),
                ScanFailureStage::Mount,
                format!(
                    "duplicate mount disk root {}; first mapped to {previous}",
                    mount.disk_root().display()
                ),
            ));
            continue;
        }
        seen_mounts.insert(package_key, mount.disk_root().to_path_buf());
        seen_roots.insert(disk_key, mount.package_root().to_string());

        let mut mounted_paths = Vec::new();
        collect_asset_files(
            mount.disk_root(),
            &mut mounted_paths,
            failures,
            diagnostics,
            &mut skipped_symlinks,
        );
        for path in mounted_paths {
            let file_key = normalized_path(&path);
            if let Some(previous) = seen_files.get(&file_key) {
                failures.push(ScanFailure::new(
                    &path,
                    ScanFailureStage::Mount,
                    format!(
                        "asset is covered by multiple mounts: {previous} and {}",
                        mount.package_root()
                    ),
                ));
                continue;
            }
            let relative = match path.strip_prefix(mount.disk_root()) {
                Ok(relative) => relative,
                Err(error) => {
                    failures.push(ScanFailure::new(
                        &path,
                        ScanFailureStage::Mount,
                        format!("asset is outside mapped disk root: {error}"),
                    ));
                    continue;
                }
            };
            let relative_path = relative.to_string_lossy().replace('\\', "/");
            seen_files.insert(file_key, mount.package_root().to_string());
            files.push(MountedFile {
                path,
                package_root: mount.package_root().to_string(),
                relative_path,
            });
        }
    }
    (files, skipped_symlinks)
}

fn collect_asset_files(
    root: &Path,
    files: &mut Vec<PathBuf>,
    failures: &mut Vec<ScanFailure>,
    diagnostics: &mut Vec<ScanDiagnostic>,
    skipped_symlinks: &mut usize,
) {
    // Iterative walk with an explicit stack so deeply nested trees cannot overflow the stack.
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                failures.push(ScanFailure::new(
                    &dir,
                    ScanFailureStage::Discovery,
                    error.to_string(),
                ));
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    failures.push(ScanFailure::new(
                        &dir,
                        ScanFailureStage::Discovery,
                        error.to_string(),
                    ));
                    continue;
                }
            };
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    failures.push(ScanFailure::new(
                        &path,
                        ScanFailureStage::Discovery,
                        error.to_string(),
                    ));
                    continue;
                }
            };
            if file_type.is_symlink() {
                // Not followed (avoids cycles), but the skipped gap is surfaced.
                *skipped_symlinks += 1;
                diagnostics.push(ScanDiagnostic::warning(
                    &path,
                    ScanFailureStage::Discovery,
                    "symbolic link skipped; not followed during discovery",
                ));
                continue;
            }
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file() && asset_kind(&path).is_some() {
                files.push(path);
            }
        }
    }
}

struct CacheOpenResult {
    cache: Option<ProjectCache>,
    fatal_error: bool,
}

fn open_cache(
    policy: &CachePathPolicy,
    layout: &ProjectLayout,
    failures: &mut Vec<ScanFailure>,
    diagnostics: &mut Vec<ScanDiagnostic>,
) -> CacheOpenResult {
    let path = match policy.resolve(layout) {
        Ok(Some(path)) => path,
        Ok(None) => {
            return CacheOpenResult {
                cache: None,
                fatal_error: false,
            };
        }
        Err(error) => {
            let fatal_error = record_cache_issue(
                policy,
                layout.project_root(),
                error.to_string(),
                failures,
                diagnostics,
            );
            return CacheOpenResult {
                cache: None,
                fatal_error,
            };
        }
    };
    match ProjectCache::open(&path) {
        Ok(cache) => {
            if let Some(reason) = cache.reset_reason() {
                diagnostics.push(ScanDiagnostic::info(
                    path.clone(),
                    ScanFailureStage::Cache,
                    reason.to_string(),
                ));
            }
            CacheOpenResult {
                cache: Some(cache),
                fatal_error: false,
            }
        }
        Err(message) => {
            let fatal_error = record_cache_issue(policy, path, message, failures, diagnostics);
            CacheOpenResult {
                cache: None,
                fatal_error,
            }
        }
    }
}

fn record_cache_issue(
    policy: &CachePathPolicy,
    path: impl Into<PathBuf>,
    message: impl Into<String>,
    failures: &mut Vec<ScanFailure>,
    diagnostics: &mut Vec<ScanDiagnostic>,
) -> bool {
    let path = path.into();
    let message = message.into();
    if matches!(policy, CachePathPolicy::CustomFile(_)) {
        failures.push(ScanFailure::new(path, ScanFailureStage::Cache, message));
        true
    } else {
        diagnostics.push(ScanDiagnostic::warning(
            path,
            ScanFailureStage::Cache,
            message,
        ));
        false
    }
}

fn file_stamp(path: &Path) -> Result<(i64, i64), String> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    let size = i64::try_from(metadata.len()).map_err(|_| "file size exceeds i64".to_string())?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_nanos()).ok())
        .unwrap_or(crate::cache::UNKNOWN_MTIME);
    Ok((mtime, size))
}

enum ParseFileError {
    Read(String),
    Parse(String),
    /// A readable package the parser deliberately does not target. Not a failure:
    /// the asset is indexed as `unsupported` evidence.
    Unsupported {
        reason: String,
    },
}

struct ParsedAsset {
    references: Vec<String>,
    owned_sublevels: BTreeSet<String>,
    editor_only_references: Vec<String>,
    analysis: AssetAnalysisSummary,
}

/// Used only when a cache row records an unsupported package without its
/// original explanation, which a hand-edited or truncated database could produce.
fn unsupported_package_fallback_reason() -> String {
    "package is outside the supported UE4.0–5.9 editor package range".to_string()
}

/// What reading one package cost and produced.
struct ReadOutcome {
    /// Bytes actually read from the file, whatever the result.
    bytes_read: u64,
    result: Result<ParsedAsset, ParseFileError>,
}

fn read_asset(path: &Path) -> ReadOutcome {
    // Only the header tables and the export data are read: what follows the last
    // export is most of a large file and nothing here parses it.
    let package = match read_package_file(path) {
        Ok(package) => package,
        Err(error) => {
            return ReadOutcome {
                bytes_read: 0,
                result: Err(ParseFileError::Read(error.to_string())),
            };
        }
    };
    let result = catch_decoder_panic(|| analyze_package_bytes(&package))
        .unwrap_or_else(|message| Err(ParseFileError::Parse(message)));
    ReadOutcome {
        bytes_read: package.bytes.len() as u64,
        result,
    }
}

fn analyze_package_bytes(package: &PackageBytes) -> Result<ParsedAsset, ParseFileError> {
    let view = match PackageView::parse_prefix(&package.bytes, package.file_len) {
        Ok(view) => view,
        Err(error) => {
            let reason = error.to_string();
            if !error.is_out_of_scope() {
                return Err(ParseFileError::Parse(reason));
            }
            return Err(ParseFileError::Unsupported { reason });
        }
    };
    let asset_references = view.references();
    let editor_only_references = asset_references.editor_only.clone();
    let references = flatten_references(asset_references);
    let analysis = view.analyze_for_index();
    let owned_sublevels = collect_owned_sublevels(&analysis);
    Ok(ParsedAsset {
        references,
        owned_sublevels,
        editor_only_references,
        analysis: AssetAnalysisSummary::from_analysis(&analysis),
    })
}

/// Every package a package names, as one sorted, unique list.
fn flatten_references(references: cc_uax_core::AssetReferences) -> Vec<String> {
    references
        .assets
        .into_iter()
        .chain(references.scripts)
        .chain(references.soft)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn collect_owned_sublevels(analysis: &AssetAnalysis) -> BTreeSet<String> {
    let mut owned = BTreeSet::new();
    for export in &analysis.exports {
        if !is_level_instance_or_packed_level_actor(&export.class) {
            continue;
        }
        for property in &export.properties {
            if !is_world_asset_property(&property.name) {
                continue;
            }
            collect_package_paths_from_value(&property.value, &mut owned);
        }
    }
    owned
}

fn is_level_instance_or_packed_level_actor(class_full: &str) -> bool {
    class_full.rsplit(['.', '/']).next().is_some_and(|simple| {
        matches!(
            simple,
            "LevelInstance" | "PackedLevelActor" | "PackedLevelActorDesc"
        )
    })
}

fn is_world_asset_property(name: &str) -> bool {
    matches!(
        name,
        "WorldAsset" | "PackedWorldAsset" | "OverrideWorldAsset"
    )
}

fn asset_kind(path: &Path) -> Option<AssetKind> {
    let extension = path.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("uasset") {
        Some(AssetKind::Asset)
    } else if extension.eq_ignore_ascii_case("umap") {
        Some(AssetKind::Map)
    } else {
        None
    }
}

fn classify_ownership(relative_path: &str) -> AssetOwnership {
    let first = relative_path.split('/').next().unwrap_or_default();
    if first.eq_ignore_ascii_case("__ExternalActors__") {
        AssetOwnership::External {
            external_kind: ExternalPackageKind::Actor,
            owner_package: None,
        }
    } else if first.eq_ignore_ascii_case("__ExternalObjects__") {
        AssetOwnership::External {
            external_kind: ExternalPackageKind::Object,
            owner_package: None,
        }
    } else {
        AssetOwnership::ProjectAsset
    }
}

/// Attaches each World Partition external package to the asset that owns it: the
/// longest scanned path in the same mount that is a path-prefix of the external's
/// own path.
///
/// Found by shortening the external's path one segment at a time and looking each
/// candidate up, rather than by scanning every record in the mount. The scan
/// comparison was quadratic — a map with a few thousand `__ExternalActors__`
/// entries made it tens of millions of prefix comparisons after the parse work
/// was already done.
fn resolve_external_ownership(records: &mut [AssetRecord], failures: &mut Vec<ScanFailure>) {
    // Keyed by mount and lower-cased path so lookup is case-insensitive the way
    // the prefix comparison was. Later records overwrite earlier ones, which is
    // the tie-break the previous `max_by_key` had for equal-length matches.
    let mut owner_index: HashMap<(String, String), String> = HashMap::new();
    for record in records.iter() {
        let key = (
            record.mount_root.to_ascii_lowercase(),
            strip_asset_extension(&record.relative_path).to_ascii_lowercase(),
        );
        owner_index.insert(key, record.package_path.clone());
    }

    for record in records.iter_mut().filter(|record| record.is_external()) {
        let tail = record
            .relative_path
            .split_once('/')
            .map(|(_, tail)| tail)
            .unwrap_or_default();
        let mount_key = record.mount_root.to_ascii_lowercase();
        let mut owner = None;
        let mut candidate = strip_asset_extension(tail);
        loop {
            if let Some(package) =
                owner_index.get(&(mount_key.clone(), candidate.to_ascii_lowercase()))
                && !package.eq_ignore_ascii_case(&record.package_path)
            {
                owner = Some(package.clone());
                break;
            }
            let Some((shorter, _)) = candidate.rsplit_once('/') else {
                break;
            };
            candidate = shorter;
        }
        let AssetOwnership::External { owner_package, .. } = &mut record.ownership else {
            continue;
        };
        if owner.is_none() {
            failures.push(ScanFailure::new(
                &record.file_path,
                ScanFailureStage::Ownership,
                format!(
                    "could not resolve World Partition owner for {}",
                    record.package_path
                ),
            ));
        }
        *owner_package = owner;
    }
}

fn build_ownership_closure(
    assets: &BTreeMap<String, AssetRecord>,
    ownership: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut closures = BTreeMap::<String, BTreeSet<String>>::new();
    for package in assets.keys() {
        let mut root = package.as_str();
        let mut visited = HashSet::new();
        while visited.insert(root.to_ascii_lowercase()) {
            let Some(owner) = assets.get(root).and_then(AssetRecord::owner_package) else {
                break;
            };
            root = owner;
        }
        if root != package || ownership.contains_key(package) {
            closures
                .entry(root.to_string())
                .or_default()
                .insert(package.clone());
        }
    }
    for (root, closure) in &mut closures {
        closure.insert(root.clone());
    }
    closures
}

fn attach_sublevel_ownership(
    assets: &BTreeMap<String, AssetRecord>,
    closures: &mut BTreeMap<String, BTreeSet<String>>,
) {
    // Built once: the case-insensitive fallback used to re-scan every scanned
    // package for each sub-level reference.
    let by_lowercase: HashMap<String, &String> = assets
        .keys()
        .map(|package| (package.to_ascii_lowercase(), package))
        .collect();
    let owner_roots: HashMap<_, _> = closures
        .iter()
        .flat_map(|(root, members)| {
            members
                .iter()
                .map(move |member| (member.clone(), root.clone()))
        })
        .collect();
    let mut direct = std::mem::take(closures);
    for record in assets.values() {
        if record.owned_sublevels.is_empty() {
            continue;
        }
        let root = owner_roots
            .get(&record.package_path)
            .unwrap_or(&record.package_path)
            .clone();
        let entry = direct.entry(root.clone()).or_default();
        entry.insert(root);
        for sublevel in &record.owned_sublevels {
            let Some(resolved) = resolve_scanned_package(sublevel, assets, &by_lowercase) else {
                continue;
            };
            entry.insert(resolved.clone());
        }
    }
    for root in direct.keys() {
        let mut closure = BTreeSet::new();
        let mut pending = vec![root.clone()];
        while let Some(package) = pending.pop() {
            if closure.insert(package.clone())
                && let Some(members) = direct.get(&package)
            {
                pending.extend(
                    members
                        .iter()
                        .filter(|member| !closure.contains(*member))
                        .cloned(),
                );
            }
        }
        closures.insert(root.clone(), closure);
    }
}

fn resolve_scanned_package(
    package: &str,
    assets: &BTreeMap<String, AssetRecord>,
    by_lowercase: &HashMap<String, &String>,
) -> Option<String> {
    if assets.contains_key(package) {
        return Some(package.to_string());
    }
    by_lowercase
        .get(&package.to_ascii_lowercase())
        .map(|package| (*package).clone())
}

fn normalized_path(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    if cfg!(target_os = "windows") {
        value.to_ascii_lowercase()
    } else {
        value
    }
}
