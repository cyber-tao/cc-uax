use crate::structured_value::Value;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ByteRangePreview {
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub preview: String,
}

macro_rules! diagnostic_codes {
    ($($variant:ident => $code:literal),+ $(,)?) => {
        /// Every diagnostic code the core emits. Status and capability logic
        /// matches on these variants, so renaming a code cannot silently change a
        /// report's status; the rendered string is the contract.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum DiagnosticCode {
            $($variant,)+
        }

        impl DiagnosticCode {
            pub const ALL: [DiagnosticCode; [$(DiagnosticCode::$variant),+].len()] =
                [$(DiagnosticCode::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(DiagnosticCode::$variant => $code,)+
                }
            }
        }
    };
}

diagnostic_codes! {
    DeprecatedPinUnresolved => "deprecated_pin_unresolved",
    DynamicCastPureStateTruncated => "dynamic_cast_pure_state_truncated",
    ExportBytesDoubleClaimed => "export_bytes_double_claimed",
    ExportPayloadNotTagged => "export_payload_not_tagged",
    FieldChainBroken => "field_chain_broken",
    FrameworkPinVersionMissing => "framework_pin_version_missing",
    FrameworkPinVersionUnsupported => "framework_pin_version_unsupported",
    GraphNodeClassUnrecognized => "graph_node_class_unrecognized",
    LegacyPinPropertyBoundaryUnavailable => "legacy_pin_property_boundary_unavailable",
    OverridableSerializationUnsupported => "overridable_serialization_unsupported",
    AssetRegistryDependencyDataInvalid => "asset_registry_dependency_data_invalid",
    PackageMetadataTableError => "package_metadata_table_error",
    MetadataUndecoded => "metadata_undecoded",
    PinParseFailed => "pin_parse_failed",
    PinRegionOverrun => "pin_region_overrun",
    PinRegionTrailingBytes => "pin_region_trailing_bytes",
    PinsUnparsedBytes => "pins_unparsed_bytes",
    PropertyControlByteReadFailed => "property_control_byte_read_failed",
    PropertyGuardLimitReached => "property_guard_limit_reached",
    PropertyNegativeSize => "property_negative_size",
    PropertyNestingLimitExceeded => "property_nesting_limit_exceeded",
    PropertyOverrideByteReadFailed => "property_override_byte_read_failed",
    PropertyTagMissingInnerStructName => "property_tag_missing_inner_struct_name",
    PropertyTagParseFailed => "property_tag_parse_failed",
    PropertyTagTerminatorMissing => "property_tag_terminator_missing",
    NativeStructUndecoded => "native_struct_undecoded",
    PropertyValueFallback => "property_value_fallback",
    PropertyValueIncomplete => "property_value_incomplete",
    PropertyValueOverrunsWindow => "property_value_overruns_window",
    RigvmLinkDecodeFailed => "rigvm_link_decode_failed",
    RigvmLinkPayloadReadFailed => "rigvm_link_payload_read_failed",
    RigvmLinkTrailingBytes => "rigvm_link_trailing_bytes",
    RigvmLinkWindowInvalid => "rigvm_link_window_invalid",
    RigvmLinkWindowTooLarge => "rigvm_link_window_too_large",
    ScriptBytecodeSizeMismatch => "script_bytecode_size_mismatch",
    ScriptBytecodeUndecoded => "script_bytecode_undecoded",
    ScriptStructUndecoded => "script_struct_undecoded",
    SparseClassDataUndecoded => "sparse_class_data_undecoded",
    StateTreeEditorDataUnresolved => "state_tree_editor_data_unresolved",
    RedirectorDestinationUndecoded => "redirector_destination_undecoded",
    SerialWindowInvalid => "serial_window_invalid",
    SoftObjectPathTableError => "soft_object_path_table_error",
    SoftPackageReferenceTableError => "soft_package_reference_table_error",
    UpropertyInnerUnresolved => "uproperty_inner_unresolved",
    UpropertyExpansionLimit => "uproperty_expansion_limit",
    UpropertyUndecoded => "uproperty_undecoded",
    UserDefinedPinsParseFailed => "user_defined_pins_parse_failed",
    UserDefinedPinsRegionOverrun => "user_defined_pins_region_overrun",
    UserDefinedPinsTrailingBytes => "user_defined_pins_trailing_bytes",
}

impl Serialize for DiagnosticCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for DiagnosticCode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Self::ALL
            .into_iter()
            .find(|candidate| candidate.as_str() == code)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown diagnostic code {code}")))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: DiagnosticCode,
    pub path: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Box<Value>>,
}

impl Diagnostic {
    pub fn new(
        severity: Severity,
        code: DiagnosticCode,
        path: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            code,
            path: path.into(),
            message: message.into(),
            offset: None,
            context: None,
        }
    }

    pub fn error(
        code: DiagnosticCode,
        path: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::new(Severity::Error, code, path, message)
    }

    pub fn warning(
        code: DiagnosticCode,
        path: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::new(Severity::Warning, code, path, message)
    }

    // No `info` constructor: `Severity::Info` stays part of the serialized
    // contract (`DiagnosticSeverity::Info` and the project `info` counter) but no
    // core decoder emits it, and `Diagnostic::new` already covers the case if one
    // ever does.

    pub fn with_offset(mut self, offset: u64) -> Self {
        self.offset = Some(offset);
        self
    }

    pub fn with_context(mut self, context: Value) -> Self {
        self.context = Some(Box::new(context));
        self
    }
}
