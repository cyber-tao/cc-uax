use crate::blueprint_models::BlueprintSemantics;
use crate::graph_models::{LogicGraph, PcgGraph, RigVmGraph, StateTreeGraph};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::AddAssign;

/// Bumped to 21 for release-specific text arguments, opaque generator contents
/// and saved StateTree import indices.
/// Bumped to 20 for bounded header tables, FName validation and tag-only payload checks.
/// Bumped to 19 for legacy optional tags, overridable map replacements and
/// explicit external import ownership.
/// Bumped to 18 for exact tagged export ranges, validated soft names, logic-view
/// redirectors, nested bag accounting, StateTree ownership and case-insensitive
/// editor-only dependency classification.
/// Bumped to 17 for bounded field/RigVM expansion, validated package table
/// references, positive field dimensions and self-delimiting native elements.
/// Bumped to 16 for the `not_serialized` sparse class data storage state,
/// decoded external sparse structs and the sparse-failure tail reason; bytecode
/// operations are captured only by the full view, Blueprint semantic records
/// reference export properties instead of copying them, and non-finite floats
/// render as `{"@float": "nan" | "inf" | "-inf"}` instead of `null`.
/// Bumped to 15 for ordered bytecode operations, saved CDO sparse data,
/// redirector destinations and the derived Blueprint semantic view.
/// Bumped to 14 when a struct Unreal serializes natively that has no decoder here
/// started producing the `native_struct_undecoded` diagnostic and a
/// `native_serializer_undecoded` opaque value naming the struct, where it used to
/// produce `property_value_fallback` and `undecoded_value`.
/// Bumped to 13 when `references` gained `editor_only`, the packages UE recorded as
/// not used in game, and a package whose dependency flags cannot be read gained
/// the `asset_registry_dependency_data_invalid` diagnostic.
/// Bumped to 12 when an element of a static array beyond the first started
/// carrying `[index]` in its `diagnostics` and `known_opaque` paths: opaque
/// regions of different elements are no longer merged into one, so the region
/// counts and `coverage.opaque_value_bytes` can rise.
///
/// Bumped to 11 when a pin stored as a `UEdGraphPin_Deprecated` object, in
/// packages before `FBlueprintsObjectVersion::EdGraphPinOptimized`, became a
/// graph pin identified as `export:<N>` instead of by a GUID.
/// Bumped to 10 when a value no decoder could read became one typed `@opaque`
/// value instead of five ad-hoc shapes guessed back by `known_opaque`: every
/// value-level region now carries a byte range, `coverage.opaque_bytes` counts
/// only the export-level regions that partition export bytes, and the value-level
/// ones moved to the new `coverage.opaque_value_bytes` (they sit inside decoded
/// property spans, so adding them to the export total counted bytes twice).
/// Bumped to 9 when export paths in `diagnostics` and `known_opaque` switched to
/// the package index `exports[].index` carries; `property_status` gained
/// `native_only` and `known_opaque[].kind` gained `class_payload` and
/// `decoder_gap`; `coverage` gained `property_exports_native_only`; exports
/// gained `source_files`; and nested decode failures started reaching
/// `diagnostics` and the tagged-property capability.
pub const ASSET_ANALYSIS_SCHEMA_VERSION: u32 = 21;

/// serde `skip_serializing_if` helper: drop `false` booleans from the rendered
/// report so only set flags are emitted.
pub(crate) fn is_false(value: &bool) -> bool {
    !*value
}

/// serde `skip_serializing_if` helper: drop an FName-derived string when it is
/// empty or the canonical UE null name `None`.
pub(crate) fn is_absent_name(value: &str) -> bool {
    value.is_empty() || value == "None"
}

/// serde `skip_serializing_if` helper: drop a zero `i32` (default array index).
pub(crate) fn is_zero_i32(value: &i32) -> bool {
    *value == 0
}

/// serde `skip_serializing_if` helper: drop the default static-array length of 1.
pub(crate) fn is_one_i32(value: &i32) -> bool {
    *value == 1
}

/// serde `skip_serializing_if` helper: drop a zero `usize` (default unresolved count).
pub(crate) fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

/// serde `skip_serializing_if` helper: drop a zero `u64` byte total.
pub(crate) fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisStatus {
    Complete,
    Partial,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetView {
    Summary,
    Logic,
    Properties,
    References,
    Full,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetAnalysis {
    pub schema_version: u32,
    pub view: AssetView,
    pub status: AnalysisStatus,
    pub summary: AssetSummary,
    #[serde(default, skip_serializing_if = "AssetReferences::is_empty")]
    pub references: AssetReferences,
    /// Present only when the view decoded both the reference tables and the values
    /// to check against them, which today is `full`. Absent means the cross-check
    /// was not run, which is not the same as finding nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_evidence: Option<ReferenceEvidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imports: Vec<AssetImport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exports: Vec<AssetExport>,
    /// The package-level metadata table UE5.6+ writes at `MetaDataOffset`
    /// (`object_metadata` keyed by soft object path, plus `root_metadata`). Older
    /// packages carry the same maps on their `MetaData` export's `metadata`.
    /// Emitted in the `properties` and `full` views.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_metadata: Option<DecodedValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graphs: Vec<LogicGraph>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blueprint_semantics: Option<BlueprintSemantics>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rigvm_graphs: Vec<RigVmGraph>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pcg_graphs: Vec<PcgGraph>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state_tree_graphs: Vec<StateTreeGraph>,
    pub coverage: ParseCoverage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<AnalysisDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<AnalysisCapability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub known_opaque: Vec<KnownOpaque>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ParseCoverage {
    pub bytes_total: u64,
    /// Sum of every analyzed export's `serial_size`; the denominator for byte
    /// conservation over export payloads.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub export_bytes_total: u64,
    pub exports_total: usize,
    pub exports_analyzed: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub property_exports_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub property_exports_complete: usize,
    /// Exports whose payload is not a tagged-property block at all, so nothing was
    /// decoded and the whole declared range stays opaque. Distinct from
    /// [`Self::property_exports_failed`]: this is a payload shape the decoder does
    /// not model, not a tagged block that broke.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub property_exports_not_tagged: usize,
    /// Exports whose tagged-property block started decoding and then failed, so
    /// the properties before the failure are evidence and the rest is opaque.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub property_exports_failed: usize,
    /// Exports that never wrote a tagged-property block because their class does
    /// not call `UObject::Serialize` (UE records a zero script-serialization range
    /// for them from `FileVersionUE5` 1010 on). Their payload is class data, so
    /// they are excluded from [`Self::property_exports_total`] rather than counted
    /// as a gap.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub property_exports_native_only: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub properties_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub graph_nodes_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub graph_nodes_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pins_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub graph_edges_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub rigvm_graphs_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub rigvm_graphs_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub rigvm_nodes_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub rigvm_nodes_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub rigvm_pins_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub rigvm_pins_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub rigvm_links_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub rigvm_links_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pcg_graphs_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pcg_graphs_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pcg_nodes_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pcg_nodes_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pcg_pins_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pcg_pins_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pcg_edges_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub pcg_edges_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub state_tree_graphs_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub state_tree_graphs_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub state_tree_states_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub state_tree_states_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub state_tree_tasks_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub state_tree_conditions_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub state_tree_transitions_decoded: usize,
    /// Exports whose class writes a `UStruct` serializer block (Blueprint
    /// functions, delegate signatures, generated classes).
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub script_structs_total: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub script_structs_decoded: usize,
    /// Reflected `FProperty` declarations recovered from those blocks.
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub script_properties_decoded: usize,
    /// Serialized bytes of compiled script the disassembler consumed.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub script_bytecode_bytes: u64,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub script_expressions_decoded: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub known_opaque_regions: usize,
    /// Bytes covered by the export-level `known_opaque` regions (pre-script
    /// prefix, post-property tail, class payload, decoder gap). These partition
    /// export bytes, so the total never exceeds `export_bytes_total`.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub opaque_bytes: u64,
    /// Bytes covered by the value-level `known_opaque` regions (a property value
    /// or metadata payload no decoder could read). They sit inside the span of a
    /// decoded property, so they are reported apart from [`Self::opaque_bytes`]
    /// rather than counted twice.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub opaque_value_bytes: u64,
    /// Subset of [`Self::opaque_bytes`]: export tails a class's own `Serialize`
    /// override wrote after a cleanly closed property block (mesh render data,
    /// lightmaps, compiled bytecode). Expected bulk data, not a decoding gap.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub class_payload_bytes: u64,
    /// Subset of [`Self::opaque_bytes`]: export tails that follow a property block
    /// which did not close cleanly, so the decoder cannot say what they are. This
    /// is the counter to watch when judging decoder coverage.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub unattributed_tail_bytes: u64,
    /// Export payload bytes that are neither decoded nor classified as opaque.
    /// Always a defect: a non-zero value means an export window was not fully
    /// accounted for.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub unclassified_bytes: u64,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub diagnostic_errors: usize,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub diagnostic_warnings: usize,
}

impl AddAssign<&ParseCoverage> for ParseCoverage {
    /// Field-complete accumulation used to aggregate per-asset coverage into a
    /// project total. Every field must be summed here; the drift test in
    /// `cc-uax-project` walks the serialized map to catch any omission.
    fn add_assign(&mut self, other: &ParseCoverage) {
        let ParseCoverage {
            bytes_total,
            export_bytes_total,
            exports_total,
            exports_analyzed,
            property_exports_total,
            property_exports_complete,
            property_exports_not_tagged,
            property_exports_failed,
            property_exports_native_only,
            properties_decoded,
            graph_nodes_total,
            graph_nodes_decoded,
            pins_decoded,
            graph_edges_decoded,
            rigvm_graphs_total,
            rigvm_graphs_decoded,
            rigvm_nodes_total,
            rigvm_nodes_decoded,
            rigvm_pins_total,
            rigvm_pins_decoded,
            rigvm_links_total,
            rigvm_links_decoded,
            pcg_graphs_total,
            pcg_graphs_decoded,
            pcg_nodes_total,
            pcg_nodes_decoded,
            pcg_pins_total,
            pcg_pins_decoded,
            pcg_edges_total,
            pcg_edges_decoded,
            state_tree_graphs_total,
            state_tree_graphs_decoded,
            state_tree_states_total,
            state_tree_states_decoded,
            state_tree_tasks_decoded,
            state_tree_conditions_decoded,
            state_tree_transitions_decoded,
            script_structs_total,
            script_structs_decoded,
            script_properties_decoded,
            script_bytecode_bytes,
            script_expressions_decoded,
            known_opaque_regions,
            opaque_bytes,
            opaque_value_bytes,
            class_payload_bytes,
            unattributed_tail_bytes,
            unclassified_bytes,
            diagnostic_errors,
            diagnostic_warnings,
        } = other;
        self.bytes_total = self.bytes_total.saturating_add(*bytes_total);
        self.export_bytes_total = self.export_bytes_total.saturating_add(*export_bytes_total);
        self.exports_total = self.exports_total.saturating_add(*exports_total);
        self.exports_analyzed = self.exports_analyzed.saturating_add(*exports_analyzed);
        self.property_exports_total = self
            .property_exports_total
            .saturating_add(*property_exports_total);
        self.property_exports_complete = self
            .property_exports_complete
            .saturating_add(*property_exports_complete);
        self.property_exports_not_tagged = self
            .property_exports_not_tagged
            .saturating_add(*property_exports_not_tagged);
        self.property_exports_failed = self
            .property_exports_failed
            .saturating_add(*property_exports_failed);
        self.property_exports_native_only = self
            .property_exports_native_only
            .saturating_add(*property_exports_native_only);
        self.properties_decoded = self.properties_decoded.saturating_add(*properties_decoded);
        self.graph_nodes_total = self.graph_nodes_total.saturating_add(*graph_nodes_total);
        self.graph_nodes_decoded = self
            .graph_nodes_decoded
            .saturating_add(*graph_nodes_decoded);
        self.pins_decoded = self.pins_decoded.saturating_add(*pins_decoded);
        self.graph_edges_decoded = self
            .graph_edges_decoded
            .saturating_add(*graph_edges_decoded);
        self.rigvm_graphs_total = self.rigvm_graphs_total.saturating_add(*rigvm_graphs_total);
        self.rigvm_graphs_decoded = self
            .rigvm_graphs_decoded
            .saturating_add(*rigvm_graphs_decoded);
        self.rigvm_nodes_total = self.rigvm_nodes_total.saturating_add(*rigvm_nodes_total);
        self.rigvm_nodes_decoded = self
            .rigvm_nodes_decoded
            .saturating_add(*rigvm_nodes_decoded);
        self.rigvm_pins_total = self.rigvm_pins_total.saturating_add(*rigvm_pins_total);
        self.rigvm_pins_decoded = self.rigvm_pins_decoded.saturating_add(*rigvm_pins_decoded);
        self.rigvm_links_total = self.rigvm_links_total.saturating_add(*rigvm_links_total);
        self.rigvm_links_decoded = self
            .rigvm_links_decoded
            .saturating_add(*rigvm_links_decoded);
        self.pcg_graphs_total = self.pcg_graphs_total.saturating_add(*pcg_graphs_total);
        self.pcg_graphs_decoded = self.pcg_graphs_decoded.saturating_add(*pcg_graphs_decoded);
        self.pcg_nodes_total = self.pcg_nodes_total.saturating_add(*pcg_nodes_total);
        self.pcg_nodes_decoded = self.pcg_nodes_decoded.saturating_add(*pcg_nodes_decoded);
        self.pcg_pins_total = self.pcg_pins_total.saturating_add(*pcg_pins_total);
        self.pcg_pins_decoded = self.pcg_pins_decoded.saturating_add(*pcg_pins_decoded);
        self.pcg_edges_total = self.pcg_edges_total.saturating_add(*pcg_edges_total);
        self.pcg_edges_decoded = self.pcg_edges_decoded.saturating_add(*pcg_edges_decoded);
        self.state_tree_graphs_total = self
            .state_tree_graphs_total
            .saturating_add(*state_tree_graphs_total);
        self.state_tree_graphs_decoded = self
            .state_tree_graphs_decoded
            .saturating_add(*state_tree_graphs_decoded);
        self.state_tree_states_total = self
            .state_tree_states_total
            .saturating_add(*state_tree_states_total);
        self.state_tree_states_decoded = self
            .state_tree_states_decoded
            .saturating_add(*state_tree_states_decoded);
        self.state_tree_tasks_decoded = self
            .state_tree_tasks_decoded
            .saturating_add(*state_tree_tasks_decoded);
        self.state_tree_conditions_decoded = self
            .state_tree_conditions_decoded
            .saturating_add(*state_tree_conditions_decoded);
        self.state_tree_transitions_decoded = self
            .state_tree_transitions_decoded
            .saturating_add(*state_tree_transitions_decoded);
        self.script_structs_total = self
            .script_structs_total
            .saturating_add(*script_structs_total);
        self.script_structs_decoded = self
            .script_structs_decoded
            .saturating_add(*script_structs_decoded);
        self.script_properties_decoded = self
            .script_properties_decoded
            .saturating_add(*script_properties_decoded);
        self.script_bytecode_bytes = self
            .script_bytecode_bytes
            .saturating_add(*script_bytecode_bytes);
        self.script_expressions_decoded = self
            .script_expressions_decoded
            .saturating_add(*script_expressions_decoded);
        self.known_opaque_regions = self
            .known_opaque_regions
            .saturating_add(*known_opaque_regions);
        self.opaque_bytes = self.opaque_bytes.saturating_add(*opaque_bytes);
        self.opaque_value_bytes = self.opaque_value_bytes.saturating_add(*opaque_value_bytes);
        self.class_payload_bytes = self
            .class_payload_bytes
            .saturating_add(*class_payload_bytes);
        self.unattributed_tail_bytes = self
            .unattributed_tail_bytes
            .saturating_add(*unattributed_tail_bytes);
        self.unclassified_bytes = self.unclassified_bytes.saturating_add(*unclassified_bytes);
        self.diagnostic_errors = self.diagnostic_errors.saturating_add(*diagnostic_errors);
        self.diagnostic_warnings = self
            .diagnostic_warnings
            .saturating_add(*diagnostic_warnings);
    }
}

/// JSON has no NaN or infinity, so a non-finite float renders as
/// `{"@float": "nan" | "inf" | "-inf"}` instead of `null`, which a saved null also
/// produces. A finite float is a plain JSON number.
mod float_marker {
    use serde::de::{self, MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserializer, Serializer};
    use std::fmt;

    const KEY: &str = "@float";

    pub(super) fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        let marker = if value.is_finite() {
            return serializer.serialize_f64(*value);
        } else if value.is_nan() {
            "nan"
        } else if value.is_sign_positive() {
            "inf"
        } else {
            "-inf"
        };
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(KEY, marker)?;
        map.end()
    }

    struct FloatVisitor;

    impl<'de> Visitor<'de> for FloatVisitor {
        type Value = f64;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a number or a single-key @float marker")
        }

        fn visit_f64<E>(self, value: f64) -> Result<f64, E> {
            Ok(value)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<f64, A::Error> {
            let Some((key, marker)) = map.next_entry::<String, String>()? else {
                return Err(de::Error::custom("empty map is not a float"));
            };
            if key != KEY || map.next_key::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::custom("not an @float marker"));
            }
            match marker.as_str() {
                "nan" => Ok(f64::NAN),
                "inf" => Ok(f64::INFINITY),
                "-inf" => Ok(f64::NEG_INFINITY),
                _ => Err(de::Error::custom("unknown @float marker")),
            }
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        deserializer.deserialize_any(FloatVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DecodedValue {
    Null,
    Bool(bool),
    Integer(i64),
    Unsigned(u64),
    Float(
        #[serde(
            serialize_with = "float_marker::serialize",
            deserialize_with = "float_marker::deserialize"
        )]
        f64,
    ),
    String(String),
    Array(Vec<DecodedValue>),
    /// A value no decoder could read, retained as a byte range. Declared before
    /// `Object` because untagged deserialisation tries variants in order and an
    /// `@opaque` object would otherwise parse as a plain map.
    ///
    /// Boxed: an `OpaqueValue` carries strings and a byte range, and stored inline
    /// it would make every `DecodedValue` (there are tens of millions on a large
    /// asset) as big as the rarest variant.
    Opaque(Box<OpaqueValue>),
    Object(ValueMap),
}

/// The fields of a decoded object, kept sorted by key.
///
/// A large asset decodes into tens of millions of tiny fixed-key objects (vectors,
/// curve keys). As a `BTreeMap<String, _>` each cost a ~630-byte leaf node plus a
/// heap `String` per key, which made the value tree several times the size of the
/// file's payload. A sorted `Vec` with borrowed literal keys costs the entries
/// alone. Keys are ordered byte-wise like `BTreeMap<String, _>`, so rendered JSON
/// is identical.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValueMap {
    entries: Vec<(Cow<'static, str>, DecodedValue)>,
}

impl ValueMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn position(&self, key: &str) -> Result<usize, usize> {
        self.entries
            .binary_search_by(|(entry_key, _)| entry_key.as_ref().cmp(key))
    }

    pub fn get(&self, key: &str) -> Option<&DecodedValue> {
        self.position(key).ok().map(|index| &self.entries[index].1)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut DecodedValue> {
        self.position(key)
            .ok()
            .map(|index| &mut self.entries[index].1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.position(key).is_ok()
    }

    /// Sets `key`, returning the value it replaced; an existing key keeps its place.
    pub fn insert(
        &mut self,
        key: impl Into<Cow<'static, str>>,
        value: DecodedValue,
    ) -> Option<DecodedValue> {
        let key = key.into();
        match self.position(&key) {
            Ok(index) => Some(std::mem::replace(&mut self.entries[index].1, value)),
            Err(index) => {
                self.entries.insert(index, (key, value));
                None
            }
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<DecodedValue> {
        self.position(key)
            .ok()
            .map(|index| self.entries.remove(index).1)
    }

    pub fn iter(&self) -> ValueMapIter<'_> {
        ValueMapIter(self.entries.iter())
    }

    pub fn keys(&self) -> impl ExactSizeIterator<Item = &str> {
        self.entries.iter().map(|(key, _)| key.as_ref())
    }

    pub fn values(&self) -> impl ExactSizeIterator<Item = &DecodedValue> {
        self.entries.iter().map(|(_, value)| value)
    }

    pub fn values_mut(&mut self) -> impl ExactSizeIterator<Item = &mut DecodedValue> {
        self.entries.iter_mut().map(|(_, value)| value)
    }
}

/// Entries of a [`ValueMap`] in key order.
pub struct ValueMapIter<'a>(std::slice::Iter<'a, (Cow<'static, str>, DecodedValue)>);

impl<'a> Iterator for ValueMapIter<'a> {
    type Item = (&'a str, &'a DecodedValue);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(key, value)| (key.as_ref(), value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for ValueMapIter<'_> {}

impl<'a> IntoIterator for &'a ValueMap {
    type Item = (&'a str, &'a DecodedValue);
    type IntoIter = ValueMapIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for ValueMap {
    type Item = (Cow<'static, str>, DecodedValue);
    type IntoIter = std::vec::IntoIter<(Cow<'static, str>, DecodedValue)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<K: Into<Cow<'static, str>>> Extend<(K, DecodedValue)> for ValueMap {
    fn extend<I: IntoIterator<Item = (K, DecodedValue)>>(&mut self, iter: I) {
        for (key, value) in iter {
            self.insert(key, value);
        }
    }
}

impl<K: Into<Cow<'static, str>>> FromIterator<(K, DecodedValue)> for ValueMap {
    fn from_iter<I: IntoIterator<Item = (K, DecodedValue)>>(iter: I) -> Self {
        let mut map = Self::new();
        map.extend(iter);
        map
    }
}

impl Serialize for ValueMap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

impl<'de> Deserialize<'de> for ValueMap {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor;

        impl<'de> serde::de::Visitor<'de> for MapVisitor {
            type Value = ValueMap;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a map of decoded values")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut access: A,
            ) -> Result<ValueMap, A::Error> {
                let mut map = ValueMap::with_capacity(access.size_hint().unwrap_or(0).min(4096));
                while let Some((key, value)) = access.next_entry::<String, DecodedValue>()? {
                    map.insert(key, value);
                }
                Ok(map)
            }
        }

        deserializer.deserialize_map(MapVisitor)
    }
}

impl DecodedValue {
    /// Wraps an opaque value; the variant is boxed to keep the enum small.
    pub fn opaque(value: OpaqueValue) -> Self {
        Self::Opaque(Box::new(value))
    }
}

/// Name `OpaqueValue` serialises under, so [`crate::structured_value`]'s
/// `ValueSerializer` can rebuild the variant instead of flattening it to an
/// object when a value is embedded through `json!`.
pub(crate) const OPAQUE_VALUE_MARKER: &str = "@opaque";

/// Why a value's bytes are kept opaque. The code is the rendered `@opaque` tag;
/// the description becomes `KnownOpaque.reason` and the project grouping key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpaqueReason {
    UndecodedValue,
    MissingInnerStructName,
    RegistryDependentPayload,
    PayloadTail,
    MetadataUndecoded,
    AmbiguousLegacyByteWidth,
    ValueUnderconsumed,
    NativeSerializerUndecoded,
}

impl OpaqueReason {
    const ALL: [OpaqueReason; 8] = [
        Self::UndecodedValue,
        Self::MissingInnerStructName,
        Self::RegistryDependentPayload,
        Self::PayloadTail,
        Self::MetadataUndecoded,
        Self::AmbiguousLegacyByteWidth,
        Self::ValueUnderconsumed,
        Self::NativeSerializerUndecoded,
    ];

    /// The snake_case name rendered as the `@opaque` value.
    pub fn code(self) -> &'static str {
        match self {
            Self::UndecodedValue => "undecoded_value",
            Self::MissingInnerStructName => "missing_inner_struct_name",
            Self::RegistryDependentPayload => "registry_dependent_payload",
            Self::PayloadTail => "payload_tail",
            Self::MetadataUndecoded => "metadata_undecoded",
            Self::AmbiguousLegacyByteWidth => "ambiguous_legacy_byte_width",
            Self::ValueUnderconsumed => "value_underconsumed",
            Self::NativeSerializerUndecoded => "native_serializer_undecoded",
        }
    }

    pub(crate) fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.code() == code)
    }

    /// A fixed sentence per reason. It is the project-level grouping key, so it
    /// must never carry per-value text; that belongs in [`OpaqueValue::message`].
    pub fn description(self) -> &'static str {
        match self {
            Self::UndecodedValue => {
                "the value's bytes could not be decoded and are retained as an opaque range"
            }
            Self::MissingInnerStructName => {
                "the legacy property tag does not record a set/map element struct name, and unlike TArray the payload carries no inner tag, so the element cannot be decoded without a reflection registry"
            }
            Self::RegistryDependentPayload => {
                "the payload layout is selected by an Unreal runtime registry and is retained without semantic decoding"
            }
            Self::PayloadTail => {
                "bytes after the decoded part of the value are the type's own serializer data and are retained opaque"
            }
            Self::MetadataUndecoded => "the package metadata payload could not be decoded",
            Self::ValueUnderconsumed => {
                "a container of fixed-width elements did not fill its declared value window, so its decoded elements are not trustworthy"
            }
            Self::NativeSerializerUndecoded => {
                "the struct has its own serializer in Unreal (TStructOpsTypeTraits WithSerializer, or the property tag's native flag), which cc-uax does not decode, so its bytes are retained opaque"
            }
            Self::AmbiguousLegacyByteWidth => {
                "the legacy container tag does not say whether its ByteProperty elements are bytes or enum names, and more than one layout fills the value"
            }
        }
    }
}

/// A value whose bytes no decoder could read, retained as a range with a preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpaqueValue {
    pub reason: OpaqueReason,
    /// Per-value detail (the decode error, the version that exceeded the known
    /// layout); the stable sentence lives on [`OpaqueReason::description`].
    pub message: String,
    pub type_name: Option<String>,
    pub byte_range: OpaqueByteRange,
}

/// Rendered shape of an [`OpaqueValue`].
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpaqueValueWire {
    #[serde(rename = "@opaque")]
    code: OpaqueReason,
    reason: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    type_name: Option<String>,
    byte_range: OpaqueByteRange,
}

impl Serialize for OpaqueValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let wire = OpaqueValueWire {
            code: self.reason,
            reason: self.message.clone(),
            type_name: self.type_name.clone(),
            byte_range: self.byte_range.clone(),
        };
        serializer.serialize_newtype_struct(OPAQUE_VALUE_MARKER, &wire)
    }
}

impl<'de> Deserialize<'de> for OpaqueValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = OpaqueValueWire::deserialize(deserializer)?;
        Ok(Self {
            reason: wire.code,
            message: wire.reason,
            type_name: wire.type_name,
            byte_range: wire.byte_range,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetSummary {
    pub package_name: String,
    pub tag: u32,
    pub legacy_file_version: i32,
    pub file_version_ue4: i32,
    pub file_version_ue5: i32,
    pub file_version_licensee: i32,
    pub package_flags: u32,
    pub filter_editor_only: bool,
    pub total_header_size: i32,
    pub bulk_data_start_offset: i64,
    pub name_count: i32,
    pub import_count: i32,
    pub export_count: i32,
    pub saved_by_engine_version: String,
    pub compatible_engine_version: String,
    pub custom_versions: Vec<CustomVersionInfo>,
}

impl AssetSummary {
    /// The engine release that saved the package, read from
    /// `saved_by_engine_version`. `None` for a source or unversioned build, which
    /// writes 0.0.0, and for a string that is not `major.minor.…`.
    pub fn saved_by_release(&self) -> Option<EngineRelease> {
        let mut parts = self.saved_by_engine_version.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        (major != 0).then_some(EngineRelease { major, minor })
    }
}

/// An engine release (`5.7`). `FileVersionUE5` cannot name it: 5.7–5.9 all
/// write 1018 yet their layouts can differ, and 5.2 and 5.3 both write 1009. Rendered as
/// the string `"M.m"` so it also works as a JSON map key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineRelease {
    pub major: u16,
    pub minor: u16,
}

impl std::fmt::Display for EngineRelease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

impl Serialize for EngineRelease {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for EngineRelease {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let parsed = text.split_once('.').and_then(|(major, minor)| {
            Some(Self {
                major: major.parse().ok()?,
                minor: minor.parse().ok()?,
            })
        });
        parsed.ok_or_else(|| serde::de::Error::custom(format!("invalid engine release `{text}`")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomVersionInfo {
    pub guid: String,
    pub version: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetReferences {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub soft: Vec<String>,
    /// The packages above that UE recorded as not used in game: none of the imports
    /// that name them (explicit package first, then the outer chain) and none of the soft package
    /// references to them has its bit set in the `ImportUsedInGame` /
    /// `SoftPackageUsedInGame` bit arrays an editor save writes after the asset
    /// registry tags (`WritePackageData`, SavePackageUtilities.cpp; read back by
    /// `ReadPackageDataDependencies`, PackageReader.cpp). Empty when the package
    /// carries no such flags (older than 4.26, cooked, or none written), where UE
    /// itself counts every dependency as used in game.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub editor_only: Vec<String>,
}

/// Package paths found inside decoded values, checked against the linker tables
/// that [`AssetReferences`] reports.
///
/// `references` is authoritative for what the engine's own linker recorded, and
/// compiled Blueprint bytecode cannot hide a reference from it: an object
/// constant in the `Script` stream is an `FPackageIndex`, so it needs an import
/// row to serialize at all. What the tables genuinely cannot hold is a path that
/// was never a typed reference — an asset path typed as a string into a graph pin
/// and loaded at runtime. This block measures that residue instead of leaving it
/// as an unbounded caveat on every "unreferenced" claim.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceEvidence {
    /// Distinct packages named by any decoded value in this asset.
    pub value_packages: usize,
    /// Of those, the ones the import or soft-package tables also record.
    pub confirmed_by_tables: usize,
    /// Of those, the ones neither table records. These are exactly the references
    /// a linker-table-only reference graph cannot see.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub value_only_packages: Vec<String>,
    pub sources: ReferenceEvidenceSources,
}

/// Distinct packages contributed by each kind of decoded value. A package named
/// in more than one place is counted once per source, so these do not sum to
/// [`ReferenceEvidence::value_packages`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceEvidenceSources {
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub property_values: usize,
    /// Graph pin `DefaultValue` strings, where a typed-in asset path lives.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub pin_default_values: usize,
    /// Graph pin `DefaultObject` references and pin type objects.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub pin_default_objects: usize,
    /// Targets named by disassembled script bytecode. These carry attribution the
    /// linker tables cannot: the tables say the package depends on something, this
    /// says the compiled code reaches it.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub bytecode: usize,
}

impl AssetReferences {
    fn is_empty(&self) -> bool {
        self.assets.is_empty() && self.scripts.is_empty() && self.soft.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetImport {
    pub index: i32,
    pub class_package: String,
    pub class: String,
    pub name: String,
    pub outer_index: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outer_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    pub full_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetExport {
    pub index: i32,
    pub name: String,
    pub class: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub super_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_name: String,
    pub outer_index: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outer_name: String,
    pub full_name: String,
    #[serde(default, skip_serializing_if = "crate::model::is_false")]
    pub is_asset: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serialization: Option<ExportSerialization>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub property_status: Option<PropertyDecodeStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<AssetProperty>,
    /// `UAssetImportData`'s source-file list: the files this asset was imported
    /// from, decoded from the JSON the class writes ahead of its properties.
    /// Present only on `*ImportData` exports; empty when the class recorded none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_files: Option<Vec<ImportSourceFile>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<DecodedValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirector_destination: Option<DecodedValue>,
    /// Saved CDO sparse-class sidecar; inherited or loader-generated values are not synthesized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sparse_class_data: Option<SparseClassDataInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<MemberReference>,
    /// The `UStruct`/`UFunction` serializer block, present on the classes that
    /// carry compiled script: Blueprint functions, delegate signatures, and
    /// generated classes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<ScriptStructInfo>,
}

/// One source file recorded by `FAssetImportInfo` (`AssetImportData.cpp`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSourceFile {
    /// Path as the importer recorded it, relative to the asset's package.
    pub relative_filename: String,
    /// Unix timestamp of the source file at import time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<i64>,
    /// MD5 of the source file at import time, as UE prints it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SparseClassDataInfo {
    pub struct_index: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub struct_name: Option<String>,
    pub storage: SparseClassDataStorage,
    pub byte_range: SparseClassDataRange,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<AssetProperty>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handlers: Vec<AnimationInputHandler>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SparseClassDataStorage {
    Absent,
    Empty,
    Serialized,
    /// A valid struct pointer with no payload after it: the editor-only
    /// `bIsSparseClassDataSerializable` flag was unset when the class was saved,
    /// so UE wrote the pointer and skipped the struct's tagged block.
    NotSerialized,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparseClassDataRange {
    pub start: u64,
    pub end: u64,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimationInputHandler {
    pub node_property: String,
    pub handler_struct: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_function: Option<String>,
    /// Resolved only through the saved class FuncMap, never through an engine load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_target: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copy_records: Vec<AnimationInputCopyRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimationInputCopyRecord {
    /// None means the saved struct did not write this field; no loaded value is substituted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_index: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_copy_operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_update_when_active: Option<bool>,
}

/// `UStruct::Serialize`: the reflected shape of a function or generated class,
/// and the compiled script that follows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptStructInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub super_struct: Option<String>,
    /// `UField` children: the functions a class owns, or nothing for a function.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<String>,
    /// `ChildProperties`: a function's parameters and locals, or a generated
    /// class's variables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<ScriptProperty>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<ScriptFunctionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<ScriptClassInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytecode: Option<ScriptBytecodeInfo>,
}

/// `UClass::Serialize`: what a generated class declares beyond its `UStruct`
/// shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptClassInfo {
    pub flags: u32,
    /// `FuncMap`, mapping each callable name to the function object.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub functions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_within: Option<String>,
    #[serde(default, skip_serializing_if = "is_absent_name")]
    pub config_name: String,
    /// The Blueprint asset this class was compiled from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_by: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfaces: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_object: Option<String>,
}

/// One reflected `FProperty` declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptProperty {
    pub name: String,
    /// The `FFieldClass` name, e.g. `ObjectProperty` or `StructProperty`.
    pub type_name: String,
    /// What the property's type points at: the class it references, the struct it
    /// holds, or the signature of the delegate it stores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_object: Option<String>,
    /// `EPropertyFlags`. Retained raw because the flag set is large, versioned,
    /// and only meaningful against UE's own table.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub flags: u64,
    /// Static array length; absent means the usual single element.
    #[serde(default, skip_serializing_if = "is_one_i32")]
    pub array_dim: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rep_notify_func: Option<String>,
    /// An array's element, a map's key and value, an enum's underlying integer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inner: Vec<ScriptProperty>,
}

/// `UFunction::Serialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptFunctionInfo {
    pub flags: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flag_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_graph_function: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub event_graph_call_offset: i32,
}

/// A disassembled `Script` stream.
///
/// The two sizes are separate facts: `buffer_size` is what the VM executes and
/// `serialized_size` is what the file holds. Agreeing with both is what makes a
/// disassembly verifiable rather than merely plausible, so both are reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptBytecodeInfo {
    pub buffer_size: u32,
    pub serialized_size: u32,
    /// Absent when the stream disassembled and both sizes agreed. When present,
    /// `expressions`, `opcodes` and `references` describe the prefix that did
    /// decode before the walk stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undecoded_reason: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub expressions: usize,
    /// How many of each opcode the stream contains.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub opcodes: BTreeMap<String, usize>,
    /// What the compiled code points at. This is the reference attribution a
    /// linker-table-only view cannot give: the tables say the package depends on
    /// a target, these say which compiled function reaches it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ScriptBytecodeReference>,
    /// Ordered saved-script evidence, requested by detailed logic/full analysis.
    /// Offsets are relative to the serialized stream and reconstructed VM buffer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operations: Option<Vec<ScriptBytecodeOperation>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptBytecodeOperation {
    pub serialized_offset: u64,
    pub vm_offset: u64,
    pub serialized_end_offset: u64,
    pub vm_end_offset: u64,
    pub depth: u32,
    pub opcode: String,
    pub opcode_value: u8,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operands: Vec<ScriptBytecodeOperand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptBytecodeOperand {
    pub serialized_offset: u64,
    pub vm_offset: u64,
    pub serialized_end_offset: u64,
    pub vm_end_offset: u64,
    #[serde(flatten)]
    pub value: ScriptBytecodeOperandValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScriptBytecodeOperandValue {
    Integer {
        signed: bool,
        bits: u8,
        value: String,
        role: ScriptIntegerRole,
    },
    Float {
        bits: u8,
        value: String,
        raw_bits: String,
    },
    Name {
        value: String,
    },
    String {
        encoding: ScriptStringEncoding,
        value: String,
        bytes_hex: String,
    },
    ObjectReference {
        reference_kind: String,
        package_index: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    },
    PropertyReference {
        #[serde(flatten)]
        reference: ScriptPropertyReference,
    },
    CodeOffset {
        value: u32,
        role: ScriptCodeOffsetRole,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptIntegerRole {
    Constant,
    CastKind,
    TextLiteralKind,
    StructSize,
    ElementCount,
    CaseCount,
    BitValue,
    LineNumber,
    DebugMode,
    ContextType,
    TransactionId,
    StopMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptStringEncoding {
    Ansi,
    Utf16Le,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "representation", rename_all = "snake_case")]
pub enum ScriptPropertyReference {
    LegacyObject {
        package_index: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    },
    FieldPath {
        path: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner_index: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptCodeOffsetRole {
    AbsoluteTarget,
    OffsetConstant,
    RelativeSkipSize,
    NullContextSkipSize,
    AbsoluteSwitchEnd,
    AbsoluteNextCase,
    AbsoluteTransactionTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptBytecodeReference {
    pub kind: String,
    pub target: String,
}

/// Byte-level export placement, emitted only for the `full` view. Focused views
/// (summary/logic/properties/references) omit this bookkeeping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSerialization {
    pub object_flags: u32,
    pub serial_offset: i64,
    pub serial_size: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_serialization_start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_serialization_end: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyDecodeStatus {
    Complete,
    Empty,
    /// The window did not open with a readable property tag and the class is not
    /// known to skip `UObject::Serialize`; the bytes are retained unattributed.
    NonTaggedPayload,
    FailedAfterEntries,
    /// The export never wrote a tagged block (zero script-serialization range, or
    /// a class known not to call `Super::Serialize`); the whole payload is the
    /// class's own serializer data and is classified as such.
    NativeOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetProperty {
    pub name: String,
    pub type_name: String,
    #[serde(default, skip_serializing_if = "crate::model::is_zero_i32")]
    pub array_index: i32,
    pub value: DecodedValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemberReference {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<DecodedValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisCapability {
    pub kind: CapabilityKind,
    pub status: AnalysisStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityKind {
    PackageTables,
    ReferenceTables,
    TaggedProperties,
    EdGraphLogic,
    RigVmModel,
    RigVmBytecode,
    RigHierarchy,
    StateTreeSemantics,
    PcgSemantics,
    /// Saved bytecode decoding and statistics; ordered operations have their own
    /// capability because project indexing does not materialize those details.
    BlueprintBytecode,
    BlueprintBytecodeOperations,
    BlueprintSparseClassData,
    RedirectorDestination,
    /// Compiled Niagara VM/GPU payloads. Niagara editor graphs decode through the
    /// EdGraph model; the compiled representation does not.
    NiagaraCompiled,
}

impl CapabilityKind {
    /// Whether this capability is a compiled-payload gap: the source-level graph
    /// decodes but the engine's compiled form of it does not.
    ///
    /// These gaps say nothing about the package's reference or property evidence,
    /// which is why they are worth separating from every other reason an asset can
    /// be `partial`. A whole project of Blueprints is `partial` because of them.
    pub fn is_compiled_payload(self) -> bool {
        matches!(
            self,
            Self::BlueprintBytecode
                | Self::BlueprintBytecodeOperations
                | Self::NiagaraCompiled
                | Self::RigVmBytecode
                | Self::RigHierarchy
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownOpaque {
    pub path: String,
    pub kind: KnownOpaqueKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_name: Option<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_range: Option<OpaqueByteRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnownOpaqueKind {
    PropertyValue,
    PreScriptRegion,
    PostPropertyTail,
    /// The entire export payload, for a class that never writes a tagged block.
    /// Expected class data (counted in `coverage.class_payload_bytes`), reported
    /// separately from a tail so it is never mistaken for a block that failed.
    ClassPayload,
    /// Bytes between two decoded regions of one export that neither decoder
    /// consumed — the next decoder started past where the previous one stopped.
    /// Always unattributed: it points at a decoder that stopped short.
    DecoderGap,
    Metadata,
    Capability,
}

impl KnownOpaqueKind {
    /// Regions inside the span of a decoded property or metadata payload. Their
    /// bytes overlap decoded evidence, so they are totalled apart from the
    /// export-level regions that partition export bytes.
    pub fn is_value_level(self) -> bool {
        matches!(self, Self::PropertyValue | Self::Metadata)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpaqueByteRange {
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalysisDiagnostic {
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub path: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<DecodedValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}
