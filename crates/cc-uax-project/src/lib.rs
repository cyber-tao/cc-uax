mod analysis_summary;
mod cache;
mod defaults;
mod entry_points;
mod isolation;
mod layout;
mod macro_closure;
mod model;
mod mount;
mod package_file;
mod resolution;
mod scanner;
mod write_target;

/// Shape version of the scanned index and its per-asset summaries.
///
/// Distinct from the CLI's report schema: this one also gates cache reuse, so any
/// change to what a cached `AssetAnalysisSummary` means must bump it or a warm
/// scan will replay summaries built under the old meaning.
///
/// 36: FText generator and pin gaps, format arguments and StateTree editor
/// evidence change per-asset summaries and focused reports.
///
/// 35: stricter header, registry, property and FName checks change cached
/// package classifications, diagnostics and references.
///
/// 34: external import ownership, map replacements and legacy optionals change
/// cached edges, property values and coverage.
///
/// 33: property windows, reference validation, editor-only edges and graph
/// evidence changed. Old cache entries cannot establish the new classifications.
///
/// 32: UE5.9's packed legacy version can be parsed instead of indexed as unsupported.
///
/// 31: bounded core expansion and native container fixes change cached evidence;
/// table validation and field dimension checks invalidate previously accepted input.
///
/// 30: resolution evidence keeps a package's own export names as sorted 64-bit
/// hashes (`object_keys`) and only absolute names as strings (`external_objects`).
///
/// 29: non-finite saved floats are cached as `@float` markers instead of being
/// reparsed on every scan.
///
/// 28: sparse class data is decoded for every UBlueprintGeneratedClass subclass's
/// CDO.
///
/// 27: cached default declarations carry type and flags; omitted declared defaults
/// stop at the declaring class.
///
/// 26: cached summaries' sparse class data capability, coverage and opaque
/// reasons change.
///
/// 25: summaries with nonfinite saved defaults are reparsed instead of cached as
/// JSON null values.
///
/// 24: resolution summaries omit verified local and native-module references;
/// cached typed float values round-trip without changing their bits.
///
/// 23: cached summaries retain saved Blueprint CDO defaults, object identities,
/// bounded reference-source examples and decoded redirector destinations.
/// Saved sparse CDO payloads are decoded and change opaque/coverage accounting.
///
/// 22: natively serialized structs without a decoder are reported as
/// `native_serializer_undecoded` opaque values, so cached opaque groups, diagnostic
/// codes and summaries for assets that hold them differ.
///
/// 21: cache rows carry the editor-only subset of each package's references
/// (`AssetRecord::editor_only_references`), so older rows replay without it.
///
/// 20: cached summaries carry `engine_release`, the engine release that saved the
/// package, so a warm scan would otherwise replay summaries without it.
///
/// 19: static-array element paths carry `[index]`, so opaque regions of different
/// elements are no longer merged and cached opaque counts and diagnostic paths
/// can differ.
///
/// 18: `FontCharacter`, `CacheEventTrack` and the `GroomDataflowSettings` rest
/// collection decode natively, so cached property values, statuses and opaque
/// regions for font, Chaos cache and Groom assets differ.
///
/// 17: UE4 script-struct blocks, `UProperty` exports and Kismet bytecode decode, so
/// cached statuses, capabilities and summaries for UE4 Blueprints differ.
///
/// 16: nodes of packages before `FBlueprintsObjectVersion::EdGraphPinOptimized` decode
/// their pins from separate pin objects (and `FUserPinInfo` follows its UE4 layouts), so
/// cached graph statuses, capabilities and summaries for UE4 Blueprints differ.
///
/// 15: UE4-format packages are analysed instead of indexed as unsupported with
/// their reference tables, so cached statuses, capabilities and summaries for
/// them differ.
///
/// 14: legacy set/map element structs are named from the declaring type (the
/// package's own generated classes and an owner-scoped engine table), so cached
/// property values, statuses and opaque regions for 5.0-5.3 packages differ.
///
/// 13: unsupported cache rows carry the references and summary of a UE4-format
/// package whose linker tables were read, so cached forward edges differ.
///
/// 12: Interchange node exports below 1010 are native-only, and cooked-flagged
/// packages are unsupported, so cached statuses and byte accounting differ.
///
/// 11: `NavAgentSelector`, `MaterialOverrideNanite`, `FontData` and locator fragments
/// decode natively and material inputs follow their version gates, so cached
/// property values and statuses for material and UI assets differ.
///
/// 10: `RawAnimSequenceTrack`, `SmartName` and `AttributeCurve` decode natively
/// (and legacy `AttributeCurves` maps with them), so cached property values and
/// statuses for animation assets differ.
///
/// 9: native-flag-driven struct decoding and the strict tagged fallback change
/// cached property values and statuses.
///
/// 8: under-consumed fixed-width containers become opaque, incomplete values
/// downgrade `tagged_properties`, and nested diagnostic paths are attributed per
/// property, so cached statuses, capabilities and diagnostics differ.
///
/// 7: legacy containers with ByteProperty elements are resolved by exact fit, so
/// cached property values and diagnostics for 5.0–5.3 packages differ.
///
/// 6: cached summaries built before typed opaque values carry no `value_bytes`
/// and group value-level regions under the old ad-hoc reasons.
///
/// 5: cached summaries built before native-only payload classification, decoder
/// span accounting, the import-data prefix decoder, the TextConst layout gate and
/// the widened graph-node list carry different statuses and counters.
pub const PROJECT_INDEX_SCHEMA_VERSION: u32 = 36;

pub use analysis_summary::{
    AnalysisDiagnosticSummary, AssetAnalysisSummary, CapabilitySummary, GraphSummary,
    KnownOpaqueGroup, KnownOpaqueSummary, PcgGraphSummary, ProjectAnalysisSummary,
    ProjectCapabilityCount, ProjectReferenceEvidence, RigVmGraphSummary, StateTreeGraphSummary,
};
pub use cache::{CACHE_ROOT_ENV, CachePathError, CachePathPolicy};
pub use defaults::{
    DefaultFieldError, DefaultUnresolvedReason, DefaultValueResolution, DefaultValueSource,
};
pub use entry_points::{ConfigReference, ProjectEntryPoints};
pub use isolation::catch_decoder_panic;
pub use layout::{PluginContentRoot, ProjectLayout, ProjectLayoutError};
pub use macro_closure::{MacroClosure, resolve_macro_closure};
pub use model::{
    Adjacency, AssetKind, AssetOwnership, AssetRecord, ExternalPackageKind, ProjectIndex,
    ProjectReachability, ProjectReachabilityRoot, RootResolution, ScanDiagnostic,
    ScanDiagnosticSeverity, ScanFailure, ScanFailureStage, ScanStats,
};
pub use mount::{
    MountSpec, MountTable, MountTableError, package_path_from_relative, strip_asset_extension,
};
pub use package_file::{PackageBytes, read_package_file};
pub use resolution::{
    AssetResolutionEvidence, DefaultPropertyDeclaration, DependencyResolution, ObjectKeys,
    ObjectReferenceEvidence, ObjectReferenceResolution, RedirectStep, ReferenceResolutionStatus,
    SerializedClassDefaults, SerializedRedirector,
};
pub use scanner::{ProjectScanError, ProjectScanner, ScanMode, ScanOptions};
pub use write_target::check_write_target;

#[cfg(test)]
mod tests;
