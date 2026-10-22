use crate::{
    AssetAnalysisSummary, MountTable, ProjectAnalysisSummary, ProjectEntryPoints, ProjectLayout,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

pub type Adjacency = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Asset,
    Map,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalPackageKind {
    Actor,
    Object,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssetOwnership {
    ProjectAsset,
    External {
        external_kind: ExternalPackageKind,
        owner_package: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetRecord {
    pub package_path: String,
    pub mount_root: String,
    pub file_path: PathBuf,
    pub relative_path: String,
    pub asset_kind: AssetKind,
    pub ownership: AssetOwnership,
    pub forward_references: BTreeSet<String>,
    /// Packages this asset names in a decoded value but that neither linker table
    /// records, resolved against the scanned mounts. Kept apart from
    /// `forward_references` so table-level and value-level evidence stay
    /// distinguishable.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub value_references: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub owned_sublevels: BTreeSet<String>,
    /// The subset of `forward_references` UE recorded as not used in game (see
    /// `AssetReferences::editor_only`). Empty when the package carries no flags,
    /// where every dependency counts as used in game.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub editor_only_references: BTreeSet<String>,
    pub analysis: AssetAnalysisSummary,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectReachability {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub configured_roots: Vec<ProjectReachabilityRoot>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub reachable_runtime_packages: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub ownership_closure_members: BTreeSet<String>,
    /// Packages that only the value-level edges reach: dropping `value_references`
    /// would move every one of these into `unreachable_project_assets`.
    ///
    /// This is the auditable size of the gap a linker-table-only reference graph
    /// leaves, and the set an "unreferenced, safe to delete" claim must clear.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub value_reference_only_reachable: BTreeSet<String>,
    /// Packages in `reachable_runtime_packages` that stop being reachable once every
    /// `editor_only_references` edge is dropped: what only build-time dependencies
    /// (editor-only imports and soft references) pull in. The runtime set itself is
    /// unchanged. Empty when no package carries dependency flags.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub editor_only_reachable: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unreachable_project_assets: BTreeSet<String>,
    /// Unreachable project assets with no linker-table or value-level edge to or
    /// from any other indexed package. Edges to `/Script` modules and to packages
    /// outside the scanned mounts do not count.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub isolated_project_assets: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub partial_packages: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unsupported_packages: BTreeSet<String>,
    pub failed_assets: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectReachabilityRoot {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub source: String,
    pub object_path: String,
    pub package_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_package: Option<String>,
    pub resolution: RootResolution,
    /// For a cook-directory root, the number of indexed packages beneath it, all
    /// of which seed reachability. Zero for every other root.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub matched_packages: usize,
}

fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

/// Whether a configured root exists in this scan.
///
/// `resolved_package` alone never answered that: the canonical map is seeded from
/// every reference target too, so a root pointing at an unmounted package
/// (`/Engine/Maps/Entry`, `/Script/Engine`) resolved to a name and looked as real
/// as an indexed asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootResolution {
    /// The root is an asset this scan indexed.
    Indexed,
    /// The name is referenced by scanned assets but lies outside every mount, so
    /// it was never parsed. Common for `/Engine` and `/Script` paths.
    ReferencedOnly,
    /// Nothing in the scan knows this name.
    Unresolved,
}

impl AssetRecord {
    pub fn is_external(&self) -> bool {
        matches!(self.ownership, AssetOwnership::External { .. })
    }

    pub fn owner_package(&self) -> Option<&str> {
        match &self.ownership {
            AssetOwnership::External { owner_package, .. } => owner_package.as_deref(),
            AssetOwnership::ProjectAsset => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanFailureStage {
    Mount,
    Config,
    Discovery,
    Read,
    Parse,
    Index,
    Ownership,
    Cache,
    Focus,
}

impl ScanFailureStage {
    /// Whether a failure at this stage means the scan did not do what it was
    /// asked to do, and so must fail the process in strict mode.
    ///
    /// The split exists because "any failure is fatal" made two recoverable
    /// conditions abort an otherwise complete scan. A `Discovery` error means one
    /// directory entry could not be read; an `Ownership` error means a World
    /// Partition external package outlived the map that owned it — common after a
    /// map is renamed or deleted, and already reported as
    /// `stats.unowned_external_packages`. In both cases every asset the scan could
    /// reach is still indexed, so the evidence is reported and the run succeeds.
    pub fn is_hard(self) -> bool {
        match self {
            Self::Mount | Self::Read | Self::Parse | Self::Index | Self::Cache | Self::Focus => {
                true
            }
            Self::Config | Self::Discovery | Self::Ownership => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanDiagnosticSeverity {
    Info,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanDiagnostic {
    pub severity: ScanDiagnosticSeverity,
    pub stage: ScanFailureStage,
    pub path: PathBuf,
    pub message: String,
}

impl ScanDiagnostic {
    pub(crate) fn warning(
        path: impl Into<PathBuf>,
        stage: ScanFailureStage,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: ScanDiagnosticSeverity::Warning,
            stage,
            path: path.into(),
            message: message.into(),
        }
    }

    pub(crate) fn info(
        path: impl Into<PathBuf>,
        stage: ScanFailureStage,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: ScanDiagnosticSeverity::Info,
            stage,
            path: path.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanFailure {
    pub path: PathBuf,
    pub stage: ScanFailureStage,
    pub message: String,
}

impl ScanFailure {
    pub(crate) fn new(
        path: impl Into<PathBuf>,
        stage: ScanFailureStage,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            stage,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanStats {
    /// Mapped `.uasset`/`.umap` files found under the mounts. Every one of them
    /// is either indexed or an asset-level failure, so
    /// `discovered == indexed + failed` is a real invariant: a file that fell
    /// through the planning passes would break it rather than hide in a
    /// remainder counter.
    pub discovered: usize,
    pub indexed: usize,
    pub failed: usize,
    /// Symbolic links met during discovery and not followed. These are directory
    /// entries, not discovered files, so they sit outside the equation above.
    pub skipped_symlinks: usize,
    pub external_actors: usize,
    pub external_objects: usize,
    pub owned_external_packages: usize,
    pub unowned_external_packages: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
    pub cached_parse_failures: usize,
    /// Bytes actually read from package files by this scan. A package is read up to
    /// the end of its last export, not to the end of the file, and a cache hit reads
    /// nothing.
    pub bytes_read: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectIndex {
    pub layout: ProjectLayout,
    pub mounts: MountTable,
    pub entry_points: ProjectEntryPoints,
    pub analysis: ProjectAnalysisSummary,
    pub assets: BTreeMap<String, AssetRecord>,
    pub forward: Adjacency,
    pub reverse: Adjacency,
    /// Value-level edges, kept out of `forward`/`reverse` so those stay exactly
    /// what the engine's linker tables recorded.
    pub value_references: Adjacency,
    /// The `forward` edges UE recorded as not used in game (`AssetReferences::editor_only`),
    /// kept inside `forward` and repeated here so the build-only subset is visible.
    pub editor_only_references: Adjacency,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependency_resolutions: Vec<crate::DependencyResolution>,
    pub ownership: BTreeMap<String, BTreeSet<String>>,
    pub ownership_closure: BTreeMap<String, BTreeSet<String>>,
    pub reachability: ProjectReachability,
    pub stats: ScanStats,
    pub failures: Vec<ScanFailure>,
    pub diagnostics: Vec<ScanDiagnostic>,
    /// The cache file the caller named with `--cache-file`, when any. The only
    /// path outside the project a scan can mention, and the only one a renderer
    /// may echo: the default cache lives under the user's profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_file: Option<PathBuf>,
    #[serde(skip)]
    pub(crate) canonical_lookup: HashMap<String, String>,
}

impl ProjectIndex {
    pub fn asset(&self, package_path: &str) -> Option<&AssetRecord> {
        let key = self.canonical_package(package_path)?;
        self.assets.get(key)
    }

    pub fn forward_references(&self, package_path: &str) -> Option<&BTreeSet<String>> {
        let key = self.canonical_package(package_path)?;
        self.forward.get(key)
    }

    pub fn reverse_referencers(&self, package_path: &str) -> Option<&BTreeSet<String>> {
        let key = self.canonical_package(package_path)?;
        self.reverse.get(key)
    }

    pub fn ownership_root<'a>(&'a self, package_path: &'a str) -> Option<&'a str> {
        let mut current = self.canonical_package(package_path)?;
        let mut visited = BTreeSet::new();
        while visited.insert(current.to_ascii_lowercase()) {
            let record = self.assets.get(current)?;
            let Some(owner) = record.owner_package() else {
                return Some(current);
            };
            current = self.canonical_package(owner)?;
        }
        // Ownership formed a cycle (a data anomaly); treat the re-encountered
        // package as its own root instead of dropping it.
        Some(current)
    }

    pub fn closure_for(&self, package_path: &str) -> Option<BTreeSet<String>> {
        let root = self.ownership_root(package_path)?;
        Some(
            self.ownership_closure
                .get(root)
                .cloned()
                .unwrap_or_else(|| BTreeSet::from([root.to_string()])),
        )
    }

    pub(crate) fn canonical_package(&self, package_path: &str) -> Option<&str> {
        self.canonical_lookup
            .get(&package_path.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub(crate) fn with_canonical_lookup(mut self) -> Self {
        self.canonical_lookup = self
            .assets
            .keys()
            .map(|key| (key.to_ascii_lowercase(), key.clone()))
            .collect();
        self
    }
}
