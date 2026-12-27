mod blueprint;
mod capability;
mod coverage;
mod ed_graph;
mod model_map;
mod opaque;
mod pcg;
mod rigvm;
mod state_tree;
mod typed;

use crate::decode::DecodeOptions;
use crate::diagnostic::DiagnosticCode;
use crate::model::*;
use crate::package::Package;
use crate::references::build_reference_evidence;
use crate::rejection::PackageParseError;

use capability::{CapabilityInputs, build_capabilities, determine_analysis_status};
pub(crate) use coverage::ControlRigMirrors;
use coverage::{
    compute_graph_coverage, compute_pcg_coverage, compute_property_coverage,
    compute_rigvm_coverage, compute_script_coverage, compute_state_tree_coverage,
};
pub(crate) use ed_graph::build_logic_graphs;
use model_map::{
    diagnostic_to_model, export_to_model, imports_to_model, references_to_model, summary_to_model,
};
use opaque::{collect_known_opaque, dedupe_known_opaque};
use pcg::build_pcg_graphs;
use rigvm::build_rigvm_graphs;
use state_tree::build_state_tree_graphs;

/// A parsed package tied to the exact byte slice from which it was created.
///
/// Decoding is intentionally available only through [`PackageView::analyze`],
/// and the view borrows its bytes for `'a`, so a view cannot outlive the buffer
/// its export offsets are decoded against:
///
/// ```compile_fail
/// let view = {
///     let bytes = Vec::<u8>::new();
///     cc_uax_core::PackageView::parse(&bytes).unwrap()
/// };
/// let _ = view.analyze(cc_uax_core::AssetView::Full);
/// ```
pub struct PackageView<'a> {
    bytes: &'a [u8],
    /// Length of the whole package file, which `bytes` may only be a prefix of.
    file_len: u64,
    package: Package,
}

impl<'a> PackageView<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, PackageParseError> {
        Self::parse_prefix(bytes, bytes.len() as u64)
    }

    /// Parses a package from the leading bytes of its file: the header tables and
    /// every export range (see [`crate::package_read_extent`]). `file_len` is the
    /// size of the whole file, which is what `coverage.bytes_total` reports even
    /// though the bytes after the last export were never read.
    pub fn parse_prefix(bytes: &'a [u8], file_len: u64) -> Result<Self, PackageParseError> {
        Ok(Self {
            package: Package::parse(bytes).map_err(PackageParseError::from)?,
            bytes,
            file_len,
        })
    }

    pub fn analyze(&self, view: AssetView) -> AssetAnalysis {
        analyze_package_of_file(&self.package, self.bytes, self.file_len, view, true)
    }

    /// Retains full decoding and reference checks without materializing detailed
    /// bytecode operations or duplicate semantic views for the project index.
    pub fn analyze_for_index(&self) -> AssetAnalysis {
        analyze_package_of_file(
            &self.package,
            self.bytes,
            self.file_len,
            AssetView::Full,
            false,
        )
    }

    pub fn package_name(&self) -> &str {
        &self.package.summary.package_name
    }

    pub fn references(&self) -> AssetReferences {
        references_to_model(&self.package)
    }
}

#[cfg(test)]
pub(crate) fn analyze_package(package: &Package, bytes: &[u8], view: AssetView) -> AssetAnalysis {
    analyze_package_of_file(package, bytes, bytes.len() as u64, view, true)
}

/// `bytes` bounds every read; `file_len` is only what the report says the file
/// weighs, and can exceed `bytes.len()` when the tail after the last export was
/// not read.
fn analyze_package_of_file(
    package: &Package,
    bytes: &[u8],
    file_len: u64,
    view: AssetView,
    detailed: bool,
) -> AssetAnalysis {
    let wants_logic = matches!(view, AssetView::Logic | AssetView::Full);
    let wants_properties = matches!(view, AssetView::Properties | AssetView::Full);
    let wants_references = matches!(view, AssetView::References | AssetView::Full);
    let options = build_decode_options(view, detailed);
    let mut report = package.decode(bytes, &options);
    let rigvm_adapter = if wants_logic {
        build_rigvm_graphs(&report)
    } else {
        rigvm::RigVmAdapterResult::default()
    };
    // Detected once and shared: graph assembly and graph coverage must agree on
    // which editor mirrors are dropped, or the reported graph count and the
    // node/pin totals disagree for the same Control Rig.
    let control_rig_mirrors = ControlRigMirrors::detect(&report);
    let graphs = if wants_logic {
        build_logic_graphs(&report, &control_rig_mirrors)
    } else {
        Vec::new()
    };
    let mut known_opaque = collect_known_opaque(&report, wants_properties);
    let include_serialization = matches!(view, AssetView::Full);
    // Counted before the conversion below moves the decoded values out of the
    // report.
    let property_coverage = compute_property_coverage(&report, package, wants_properties);
    // Moving the values instead of cloning them keeps one copy of a large
    // payload alive rather than two.
    let exports = report
        .exports
        .iter_mut()
        .map(|export| export_to_model(package, export, include_serialization))
        .collect::<Vec<_>>();
    let pcg_adapter = build_pcg_graphs(if wants_logic { &exports } else { &[] });
    let state_tree_adapter = build_state_tree_graphs(if wants_logic { &exports } else { &[] });
    let blueprint_semantics = (wants_logic && detailed)
        .then(|| blueprint::build_blueprint_semantics(&exports, &graphs))
        .flatten();
    known_opaque.extend(pcg_adapter.known_opaque.iter().cloned());
    known_opaque.extend(state_tree_adapter.known_opaque.iter().cloned());
    dedupe_known_opaque(&mut known_opaque);
    let mut diagnostics = report
        .diagnostics
        .iter()
        .map(diagnostic_to_model)
        .collect::<Vec<_>>();
    diagnostics.extend(rigvm_adapter.diagnostics.iter().cloned());
    diagnostics.extend(
        state_tree_adapter
            .diagnostics
            .iter()
            .map(diagnostic_to_model),
    );

    let graph_coverage =
        compute_graph_coverage(&report, wants_logic, &control_rig_mirrors, &graphs);
    let pcg_coverage = compute_pcg_coverage(&pcg_adapter);
    let state_tree_coverage = compute_state_tree_coverage(&state_tree_adapter);
    let rigvm_coverage = compute_rigvm_coverage(&rigvm_adapter);
    let script_coverage = compute_script_coverage(&report);

    let diagnostic_errors = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
        .count();
    let diagnostic_warnings = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Warning)
        .count();

    let pcg_partial = pcg_coverage.is_partial(&pcg_adapter);
    let state_tree_partial = state_tree_coverage.is_partial(&state_tree_adapter);
    // Overridable serialization means the tagged-property layout was not decoded
    // faithfully, so the capability cannot claim completeness even if every
    // export otherwise parsed.
    let overridable_serialization = diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::OverridableSerializationUnsupported.as_str()
    });
    // A property value the decoder kept only as bytes is missing evidence the
    // capability was asked for, whichever export it sits in. Counting it here is
    // the same rule PCG and StateTree already apply to their PropertyBag gaps.
    let opaque_property_values = known_opaque
        .iter()
        .filter(|region| region.kind == KnownOpaqueKind::PropertyValue)
        .count();
    // A value that stopped short of its declared window kept its decoded
    // evidence, but the capability cannot call the properties complete while
    // bytes of a window went unread. Nested ones are re-rooted into `diagnostics`.
    let incomplete_property_values = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == DiagnosticCode::PropertyValueIncomplete.as_str())
        .count();
    let property_partial = property_coverage.is_partial()
        || overridable_serialization
        || opaque_property_values > 0
        || incomplete_property_values > 0;
    // Pin text is graph evidence. Attribute it after counting property gaps
    // so a generator on a pin alone cannot downgrade tagged properties.
    let pin_text_gaps = opaque::collect_pin_text_gaps(&graphs, &mut known_opaque);
    let graph_partial_reason = graph_coverage.partial_reason(&graphs, pin_text_gaps);

    let mut capabilities = build_capabilities(
        &report,
        package,
        CapabilityInputs {
            wants_references,
            wants_properties,
            wants_logic,
            property_coverage: &property_coverage,
            property_partial,
            opaque_property_values,
            incomplete_property_values,
            graph_coverage: &graph_coverage,
            graph_partial_reason,
            rigvm_adapter: &rigvm_adapter,
            rigvm_coverage,
            state_tree_adapter: &state_tree_adapter,
            state_tree_partial,
            state_tree_coverage: &state_tree_coverage,
            pcg_adapter: &pcg_adapter,
            pcg_partial,
            pcg_coverage: &pcg_coverage,
        },
        &mut known_opaque,
    );

    if detailed && matches!(view, AssetView::Full) {
        let bytecode: Vec<_> = exports
            .iter()
            .filter_map(|e| e.script.as_ref()?.bytecode.as_ref())
            .collect();
        if !bytecode.is_empty() {
            let incomplete = bytecode
                .iter()
                .filter(|b| {
                    b.undecoded_reason.is_some()
                        || b.operations
                            .as_ref()
                            .is_none_or(|ops| ops.iter().any(|op| !op.complete))
                })
                .count();
            capabilities.push(AnalysisCapability {
                kind: CapabilityKind::BlueprintBytecodeOperations,
                status: if incomplete == 0 { AnalysisStatus::Complete } else { AnalysisStatus::Partial },
                detail: Some(format!("{} saved script streams requested ordered operations; {incomplete} incomplete; offsets distinguish serialized bytes and VM memory",bytecode.len())),
            });
        }
    }
    let sparse_count = exports
        .iter()
        .filter(|e| e.sparse_class_data.is_some())
        .count();
    let sparse_failures = report
        .diagnostics
        .iter()
        .filter(|d| d.code == DiagnosticCode::SparseClassDataUndecoded)
        .count();
    if sparse_count > 0 || sparse_failures > 0 {
        capabilities.push(AnalysisCapability {
            kind: CapabilityKind::BlueprintSparseClassData,
            status: if sparse_failures == 0 { AnalysisStatus::Complete } else { AnalysisStatus::Partial },
            detail: Some(format!("{sparse_count} saved CDO sparse-data records decoded; {sparse_failures} undecoded; omitted and inherited defaults are not synthesized")),
        });
    }
    let redirectors = exports
        .iter()
        .filter(|e| crate::decode::is_object_redirector_class(&e.class))
        .collect::<Vec<_>>();
    if !redirectors.is_empty() {
        capabilities.push(AnalysisCapability {
            kind: CapabilityKind::RedirectorDestination,
            status: if redirectors.iter().all(|e| e.redirector_destination.is_some()) { AnalysisStatus::Complete } else { AnalysisStatus::Partial },
            detail: Some("Serialized destination only; project resolution reports missing packages and cycles separately".to_owned()),
        });
    }
    let known_opaque_regions = known_opaque.len();
    // Export-level regions partition export bytes; value-level ones sit inside
    // a decoded property's span, so summing both would count those bytes twice.
    let region_bytes = |value_level: bool| -> u64 {
        known_opaque
            .iter()
            .filter(|region| region.kind.is_value_level() == value_level)
            .filter_map(|region| region.byte_range.as_ref())
            .map(|range| range.size)
            .sum()
    };
    let opaque_bytes = region_bytes(false);
    let opaque_value_bytes = region_bytes(true);
    // Split the export tails so a project-scale `opaque_bytes` can be read: bulk
    // class data dwarfs everything else, and lumping it with unattributed bytes
    // makes a healthy scan look like a decoder failure.
    let (class_payload_bytes, unattributed_tail_bytes) =
        report
            .exports
            .iter()
            .fold((0u64, 0u64), |(class_bytes, unattributed), export| {
                // Gaps between decoders are unattributed by definition.
                let gaps: u64 = export.decoded_gaps.iter().map(|gap| gap.size).sum();
                let tail = export
                    .post_property_tail
                    .as_ref()
                    .map_or(0, |tail| tail.size);
                if export.tail_is_class_payload() {
                    (
                        class_bytes.saturating_add(tail),
                        unattributed.saturating_add(gaps),
                    )
                } else {
                    (
                        class_bytes,
                        unattributed.saturating_add(tail).saturating_add(gaps),
                    )
                }
            });
    let export_bytes_total = report.exports.iter().map(|export| export.serial_size).sum();
    let unclassified_bytes = report
        .exports
        .iter()
        .map(|export| export.unclassified_bytes)
        .sum();
    let coverage = ParseCoverage {
        bytes_total: file_len,
        export_bytes_total,
        exports_total: package.exports.len(),
        exports_analyzed: report.exports.len(),
        property_exports_total: property_coverage.exports_total,
        property_exports_complete: property_coverage.exports_complete,
        property_exports_not_tagged: property_coverage.exports_not_tagged,
        property_exports_failed: property_coverage.exports_failed,
        property_exports_native_only: property_coverage.exports_native_only,
        properties_decoded: property_coverage.properties_decoded,
        graph_nodes_total: graph_coverage.nodes_total,
        graph_nodes_decoded: graph_coverage.nodes_decoded,
        pins_decoded: graph_coverage.pins_decoded,
        graph_edges_decoded: graph_coverage.edges_decoded,
        rigvm_graphs_total: rigvm_coverage.graphs_total,
        rigvm_graphs_decoded: rigvm_coverage.graphs_decoded,
        rigvm_nodes_total: rigvm_coverage.nodes_total,
        rigvm_nodes_decoded: rigvm_coverage.nodes_decoded,
        rigvm_pins_total: rigvm_coverage.pins_total,
        rigvm_pins_decoded: rigvm_coverage.pins_decoded,
        rigvm_links_total: rigvm_coverage.links_total,
        rigvm_links_decoded: rigvm_coverage.links_decoded,
        pcg_graphs_total: pcg_adapter.graph_exports_total,
        pcg_graphs_decoded: pcg_coverage.graphs_decoded,
        pcg_nodes_total: pcg_coverage.nodes_total,
        pcg_nodes_decoded: pcg_coverage.nodes_decoded,
        pcg_pins_total: pcg_coverage.pins_total,
        pcg_pins_decoded: pcg_coverage.pins_decoded,
        pcg_edges_total: pcg_coverage.edges_total,
        pcg_edges_decoded: pcg_coverage.edges_decoded,
        state_tree_graphs_total: state_tree_adapter.graph_exports_total,
        state_tree_graphs_decoded: state_tree_coverage.graphs_decoded,
        state_tree_states_total: state_tree_adapter.state_exports_total,
        state_tree_states_decoded: state_tree_coverage.states_decoded,
        state_tree_tasks_decoded: state_tree_coverage.tasks_decoded,
        state_tree_conditions_decoded: state_tree_coverage.conditions_decoded,
        state_tree_transitions_decoded: state_tree_coverage.transitions_decoded,
        script_structs_total: script_coverage.structs_total,
        script_structs_decoded: script_coverage.structs_decoded,
        script_properties_decoded: script_coverage.properties_decoded,
        script_bytecode_bytes: script_coverage.bytecode_bytes,
        script_expressions_decoded: script_coverage.expressions_decoded,
        known_opaque_regions,
        opaque_bytes,
        opaque_value_bytes,
        class_payload_bytes,
        unattributed_tail_bytes,
        unclassified_bytes,
        diagnostic_errors,
        diagnostic_warnings,
    };
    let status = determine_analysis_status(
        package,
        diagnostic_errors,
        diagnostic_warnings,
        unclassified_bytes,
        &capabilities,
    );

    let references = if wants_references {
        references_to_model(package)
    } else {
        AssetReferences::default()
    };
    // Only meaningful when the tables and the values to check against them were
    // both decoded; `--view references` decodes no exports, so an empty result
    // there would claim a clean cross-check that never ran.
    let reference_evidence = (wants_references && wants_properties && wants_logic).then(|| {
        build_reference_evidence(
            &package.summary.package_name,
            &references,
            &exports,
            &graphs,
        )
    });

    AssetAnalysis {
        schema_version: ASSET_ANALYSIS_SCHEMA_VERSION,
        view,
        status,
        summary: summary_to_model(package),
        references,
        reference_evidence,
        imports: if wants_references {
            imports_to_model(package)
        } else {
            Vec::new()
        },
        exports,
        package_metadata: wants_properties
            .then(|| package.package_metadata.clone())
            .flatten(),
        graphs,
        blueprint_semantics,
        rigvm_graphs: rigvm_adapter.graphs,
        pcg_graphs: pcg_adapter.graphs,
        state_tree_graphs: state_tree_adapter.graphs,
        coverage,
        diagnostics,
        capabilities,
        known_opaque,
    }
}

fn build_decode_options(view: AssetView, detailed: bool) -> DecodeOptions {
    let mut options = match view {
        AssetView::Summary | AssetView::References => DecodeOptions::none(),
        AssetView::Logic => {
            let mut options = DecodeOptions::none();
            options.exports = true;
            options.pins = true;
            options
        }
        AssetView::Properties => {
            let mut options = DecodeOptions::none();
            options.exports = true;
            options.properties = true;
            options
        }
        AssetView::Full => DecodeOptions::full(),
    };
    options.capture_bytecode_operations = detailed && matches!(view, AssetView::Full);
    options.blueprint_semantics = detailed && matches!(view, AssetView::Logic | AssetView::Full);
    options
}
