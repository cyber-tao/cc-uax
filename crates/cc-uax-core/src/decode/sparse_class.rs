use super::blueprint_generated_classes::BLUEPRINT_GENERATED_CLASSES;
use super::reflection::PackageReflection;
use crate::model::SparseClassDataStorage;
use crate::object::ObjectExport;
use crate::package::Package;
use crate::property::{
    ParseCtx, PropertyEntry, PropertyParseStatus, parse_reflected_struct_properties_report,
    parse_struct_properties_report,
};
use crate::reader::Reader;
use crate::structured_value::Value;
use crate::version::FUE5MainStreamObjectVersion;
use anyhow::{Result, bail};

pub(super) const RF_CLASS_DEFAULT_OBJECT: u32 = 0x10;
const MAX_CLASS_CHAIN: usize = 64;

#[derive(Debug, Clone)]
pub(crate) struct DecodedSparseClassData {
    pub(crate) struct_index: i32,
    pub(crate) struct_name: Option<String>,
    pub(crate) storage: SparseClassDataStorage,
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) properties: Vec<PropertyEntry>,
    pub(crate) handlers: Vec<DecodedInputHandler>,
}

#[derive(Debug, Clone)]
pub(crate) struct DecodedInputHandler {
    pub(crate) node_property: String,
    pub(crate) handler_struct: String,
    pub(crate) bound_function: Option<String>,
    pub(crate) function_target: Option<String>,
    pub(crate) copy_records: Vec<DecodedInputCopyRecord>,
}

#[derive(Debug, Clone)]
pub(crate) struct DecodedInputCopyRecord {
    pub(crate) copy_index: Option<i32>,
    pub(crate) post_copy_operation: Option<String>,
    pub(crate) only_update_when_active: Option<bool>,
}

/// A CDO uses UClass::SerializeDefaultObject rather than UObject::Serialize:
/// there is no PossiblySerializeObjectGuid between its tags and this payload.
pub(super) fn supports_sparse_cdo(package: &Package, export: &ObjectExport) -> bool {
    if export.object_flags & RF_CLASS_DEFAULT_OBJECT == 0 || export.class_index.0 <= 0 {
        return false;
    }
    let Some(class) = package.exports.get((export.class_index.0 - 1) as usize) else {
        return false;
    };
    let mut meta = class.class_index.0;
    for _ in 0..MAX_CLASS_CHAIN {
        if is_blueprint_generated_metaclass(&package.resolve_full_name(meta)) {
            return true;
        }
        if meta <= 0 {
            break;
        }
        let Some(parent) = package.exports.get((meta - 1) as usize) else {
            break;
        };
        meta = parent.super_index.0;
    }
    false
}

/// UBlueprintGeneratedClass::SerializeDefaultObject is inherited by every native
/// subclass, so a native metaclass decides by the generated transitive list.
fn is_blueprint_generated_metaclass(full_name: &str) -> bool {
    full_name.starts_with("/Script/")
        && full_name
            .rsplit('.')
            .next()
            .is_some_and(|short| BLUEPRINT_GENERATED_CLASSES.binary_search(&short).is_ok())
}

pub(super) fn has_sparse_struct_pointer(package: &Package) -> bool {
    package
        .summary
        .custom_version(FUE5MainStreamObjectVersion::GUID)
        .unwrap_or(-1)
        >= FUE5MainStreamObjectVersion::SparseClassDataStructSerialization
}

/// Starts exactly where the CDO's tagged block closed. A successful result must
/// fill the export; rejected layouts leave the original tail wholly opaque.
pub(super) fn decode_sparse_class_data(
    reader: &mut Reader,
    end: u64,
    package: &Package,
    class_index: i32,
    ctx: &ParseCtx,
    reflection: &PackageReflection,
    path: &str,
) -> Result<DecodedSparseClassData> {
    let start = reader.pos();
    let struct_index = reader.read_i32_within(end, "SparseClassDataStruct")?;
    if struct_index == 0 {
        if reader.pos() != end {
            bail!("null sparse struct reference is followed by an unrecognized payload");
        }
        return Ok(DecodedSparseClassData {
            struct_index,
            struct_name: None,
            storage: SparseClassDataStorage::Absent,
            start,
            end,
            properties: Vec::new(),
            handlers: Vec::new(),
        });
    }
    if struct_index < 0 {
        let mut sparse =
            decode_imported_sparse_struct(reader, end, package, ctx, path, struct_index, start)?;
        sparse.handlers = input_handlers(&sparse.properties, class_index, reflection);
        return Ok(sparse);
    }
    let struct_export = package
        .exports
        .get((struct_index - 1) as usize)
        .ok_or_else(|| {
            anyhow::anyhow!("sparse struct index {struct_index} is outside the export table")
        })?;
    if package.resolve_full_name(struct_export.class_index.0) != "/Script/CoreUObject.ScriptStruct"
    {
        bail!("sparse struct reference does not identify a ScriptStruct export");
    }
    if struct_export.outer_index.0 != class_index {
        bail!("sparse struct is not declared by this CDO's saved class");
    }
    let struct_name = package.resolve_full_name(struct_index);
    if reader.pos() == end {
        return Ok(not_serialized(struct_index, Some(struct_name), start, end));
    }
    let declarations = reflection
        .class_handle(struct_index)
        .ok_or_else(|| anyhow::anyhow!("sparse struct ChildProperties were not decoded"))?;
    let sink_length = ctx.nested_diagnostics.borrow().len();
    let parsed = parse_reflected_struct_properties_report(
        reader,
        ctx,
        end,
        path,
        &struct_name,
        &declarations,
    );
    ctx.nested_diagnostics.borrow_mut().truncate(sink_length);
    if !matches!(
        parsed.status,
        PropertyParseStatus::Complete | PropertyParseStatus::Empty
    ) || parsed.decoded_end != Some(end)
        || reader.pos() != end
        || !parsed.diagnostics.is_empty()
        || parsed
            .entries
            .iter()
            .any(|property| contains_opaque(&property.value))
    {
        bail!("sparse tagged block did not decode completely within its exact export window");
    }
    for property in &parsed.entries {
        let declaration = reflection
            .field(struct_index, &property.name)
            .ok_or_else(|| {
                anyhow::anyhow!("sparse property {} has no saved declaration", property.name)
            })?;
        if property.type_str.split('(').next() != Some(declaration.type_name.as_str())
            || property.array_index < 0
            || property.array_index >= declaration.array_dim
        {
            bail!(
                "sparse property {} disagrees with its saved declaration",
                property.name
            );
        }
    }
    let handlers = input_handlers(&parsed.entries, class_index, reflection);
    Ok(DecodedSparseClassData {
        struct_index,
        struct_name: Some(struct_name),
        storage: if parsed.entries.is_empty() {
            SparseClassDataStorage::Empty
        } else {
            SparseClassDataStorage::Serialized
        },
        start,
        end,
        properties: parsed.entries,
        handlers,
    })
}

/// UBlueprintGeneratedClass::SerializeDefaultObject (BlueprintGeneratedClass.cpp)
/// always writes the struct pointer but writes the tagged payload only inside
/// `#if WITH_EDITORONLY_DATA if (bIsSparseClassDataSerializable || cooked)`. A
/// tagged block is never shorter than its None terminator, so zero bytes after a
/// valid pointer can only be that "payload not serialized" branch: the exact
/// window decides, not the class's bIsSparseClassDataSerializable.
fn not_serialized(
    struct_index: i32,
    struct_name: Option<String>,
    start: u64,
    end: u64,
) -> DecodedSparseClassData {
    DecodedSparseClassData {
        struct_index,
        struct_name,
        storage: SparseClassDataStorage::NotSerialized,
        start,
        end,
        properties: Vec::new(),
        handlers: Vec::new(),
    }
}

/// An imported (native) sparse struct has no local declarations, so its tagged
/// block is read without them and held to the same exact-window acceptance.
fn decode_imported_sparse_struct(
    reader: &mut Reader,
    end: u64,
    package: &Package,
    ctx: &ParseCtx,
    path: &str,
    struct_index: i32,
    start: u64,
) -> Result<DecodedSparseClassData> {
    let import = struct_index
        .checked_neg()
        .and_then(|value| value.checked_sub(1))
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|index| package.imports.get(index))
        .ok_or_else(|| {
            anyhow::anyhow!("sparse struct index {struct_index} is outside the import table")
        })?;
    if package.names.resolve_raw(import.class_name) != "ScriptStruct" {
        bail!("sparse struct reference does not identify a ScriptStruct import");
    }
    let struct_name = package.resolve_full_name(struct_index);
    if reader.pos() == end {
        return Ok(not_serialized(struct_index, Some(struct_name), start, end));
    }
    let sink_length = ctx.nested_diagnostics.borrow().len();
    let parsed = parse_struct_properties_report(reader, ctx, end, path, &struct_name);
    ctx.nested_diagnostics.borrow_mut().truncate(sink_length);
    if !matches!(
        parsed.status,
        PropertyParseStatus::Complete | PropertyParseStatus::Empty
    ) || parsed.decoded_end != Some(end)
        || reader.pos() != end
        || !parsed.diagnostics.is_empty()
        || parsed
            .entries
            .iter()
            .any(|property| contains_opaque(&property.value))
    {
        bail!("sparse tagged block did not decode completely within its exact export window");
    }
    Ok(DecodedSparseClassData {
        struct_index,
        struct_name: Some(struct_name),
        storage: if parsed.entries.is_empty() {
            SparseClassDataStorage::Empty
        } else {
            SparseClassDataStorage::Serialized
        },
        start,
        end,
        properties: parsed.entries,
        handlers: Vec::new(),
    })
}

fn contains_opaque(value: &Value) -> bool {
    match value {
        Value::Opaque(_) => true,
        Value::Array(values) => values.iter().any(contains_opaque),
        Value::Object(values) => values.values().any(contains_opaque),
        _ => false,
    }
}

fn struct_property<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value
        .get("properties")?
        .as_array()?
        .iter()
        .find(|property| property.get("name").and_then(Value::as_str) == Some(name))?
        .get("value")
}

fn input_handlers(
    properties: &[PropertyEntry],
    class_index: i32,
    reflection: &PackageReflection,
) -> Vec<DecodedInputHandler> {
    properties
        .iter()
        .filter_map(|property| {
            let kind = property.value.get("@struct")?.as_str()?;
            if !matches!(
                kind,
                "AnimNodeExposedValueHandler_PropertyAccess" | "AnimNodeExposedValueHandler_Base"
            ) {
                return None;
            }
            let bound_function = struct_property(&property.value, "BoundFunction")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty() && *name != "None")
                .map(str::to_owned);
            let function_target = struct_property(&property.value, "Function")
                .and_then(|value| value.get("ref"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    bound_function
                        .as_deref()
                        .and_then(|name| reflection.function(class_index, name))
                        .map(str::to_owned)
                });
            let copy_records = struct_property(&property.value, "CopyRecords")
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .filter(|record| {
                    record.get("@struct").and_then(Value::as_str) == Some("ExposedValueCopyRecord")
                })
                .map(|record| DecodedInputCopyRecord {
                    copy_index: struct_property(record, "CopyIndex")
                        .and_then(Value::as_i64)
                        .and_then(|number| i32::try_from(number).ok()),
                    post_copy_operation: struct_property(record, "PostCopyOperation")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    only_update_when_active: struct_property(record, "bOnlyUpdateWhenActive")
                        .and_then(Value::as_bool),
                })
                .collect();
            Some(DecodedInputHandler {
                node_property: property.name.clone(),
                handler_struct: kind.to_owned(),
                bound_function,
                function_target,
                copy_records,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::DecodeOptions;
    use crate::tests::common::*;
    use crate::version::{FCoreObjectVersion, FFrameworkObjectVersion, ue5};

    fn fixture(pointer: i32, value: Option<i32>, extra: bool, version: i32) -> (Package, Vec<u8>) {
        fixture_with(pointer, value, extra, version, true, None)
    }

    /// `write_payload` false leaves nothing after the pointer; `import_class`
    /// adds a `/Script` struct import (index -6) whose class is that name.
    fn fixture_with(
        pointer: i32,
        value: Option<i32>,
        extra: bool,
        version: i32,
        write_payload: bool,
        import_class: Option<&str>,
    ) -> (Package, Vec<u8>) {
        fixture_for_metaclass(
            pointer,
            value,
            extra,
            version,
            write_payload,
            import_class,
            ("/Script/Engine", "BlueprintGeneratedClass"),
        )
    }

    fn fixture_for_metaclass(
        pointer: i32,
        value: Option<i32>,
        extra: bool,
        version: i32,
        write_payload: bool,
        import_class: Option<&str>,
        metaclass: (&str, &str),
    ) -> (Package, Vec<u8>) {
        let mut builder = PackageBuilder::new(ue5::AUTOMATIC_VERSION, (5, 7));
        builder.package_flags = 0;
        builder.custom_versions = vec![
            (FCoreObjectVersion::GUID, FCoreObjectVersion::FProperties),
            (
                FFrameworkObjectVersion::GUID,
                FFrameworkObjectVersion::RemoveUField_Next,
            ),
            (FUE5MainStreamObjectVersion::GUID, version),
        ];
        let none = builder.name("None") as i32;
        let generated = builder.script_class(metaclass.0, metaclass.1);
        let script_struct = builder.script_class("/Script/CoreUObject", "ScriptStruct");
        if let Some(import_class) = import_class {
            let package_class = builder.name("Package");
            let core = builder.name("/Script/CoreUObject");
            let native_module = builder.name("/Script/Native");
            let native_class = builder.name(import_class);
            let native_struct = builder.name("NativeSparse");
            builder.imports.push(ImportSpec {
                class_package: core,
                class_name: package_class,
                outer_index: 0,
                object_name: native_module,
            });
            let module_index = -(builder.imports.len() as i32);
            builder.imports.push(ImportSpec {
                class_package: core,
                class_name: native_class,
                outer_index: module_index,
                object_name: native_struct,
            });
        }
        let int_type = builder.name("IntProperty") as i32;
        let scale = builder.name("Scale") as i32;
        let cdo_name = builder.name("Default__BP_Test_C");
        let class_name = builder.name("BP_Test_C");
        let struct_name = builder.name("SavedConstants");
        let tags = || {
            let mut bytes = vec![0];
            push_raw_name(&mut bytes, none);
            bytes
        };

        let mut cdo = tags();
        let property_end = cdo.len() as u64;
        push_i32(&mut cdo, pointer);
        if pointer != 0 && write_payload {
            if let Some(value) = value {
                push_raw_name(&mut cdo, scale);
                push_raw_name(&mut cdo, int_type);
                push_i32(&mut cdo, 0); // complete type-name parameter count
                push_i32(&mut cdo, 4);
                cdo.push(0);
                push_i32(&mut cdo, value);
            }
            push_raw_name(&mut cdo, none);
        }
        if extra {
            cdo.push(0xAA);
        }

        let mut class = tags();
        push_i32(&mut class, 0); // UObject GUID
        push_i32(&mut class, 0); // SuperStruct
        push_i32(&mut class, 0); // Children
        push_i32(&mut class, 0); // ChildProperties
        push_i32(&mut class, 0); // bytecode memory size
        push_i32(&mut class, 0); // serialized script size
        push_i32(&mut class, 0); // FuncMap
        push_u32(&mut class, 0); // ClassFlags
        push_i32(&mut class, 0); // ClassWithin
        push_raw_name(&mut class, none); // ConfigName
        push_i32(&mut class, 0); // ClassGeneratedBy
        push_i32(&mut class, 0); // Interfaces
        push_i32(&mut class, 0); // deprecated force order
        push_raw_name(&mut class, none); // reserved name
        push_i32(&mut class, 0); // cooked
        push_i32(&mut class, 1); // ClassDefaultObject

        let mut declaration = tags();
        push_i32(&mut declaration, 0); // UObject GUID
        push_i32(&mut declaration, 0); // SuperStruct
        push_i32(&mut declaration, 0); // Children
        push_i32(&mut declaration, 1); // ChildProperties
        push_raw_name(&mut declaration, int_type);
        push_raw_name(&mut declaration, scale);
        push_u32(&mut declaration, 0); // FField flags
        push_i32(&mut declaration, 0); // metadata presence
        push_i32(&mut declaration, 1); // ArrayDim
        push_i32(&mut declaration, 4); // ElementSize
        push_u64(&mut declaration, 0); // PropertyFlags
        push_u16(&mut declaration, 0); // RepIndex
        push_raw_name(&mut declaration, none);
        declaration.push(0); // replication condition
        push_i32(&mut declaration, 0); // bytecode memory size
        push_i32(&mut declaration, 0); // serialized script size
        push_u32(&mut declaration, 0); // UScriptStruct::StructFlags: separate native tail
        builder.exports = vec![
            ExportSpec {
                class_index: 2,
                outer_index: 0,
                object_name: cdo_name,
                payload: cdo,
                script_range: Some((0, property_end)),
            },
            ExportSpec {
                class_index: generated,
                outer_index: 0,
                object_name: class_name,
                payload: class,
                script_range: Some((0, property_end)),
            },
            ExportSpec {
                class_index: script_struct,
                outer_index: 2,
                object_name: struct_name,
                payload: declaration,
                script_range: Some((0, property_end)),
            },
        ];
        let bytes = builder.build();
        let mut package = Package::parse(&bytes).unwrap();
        package.exports[0].object_flags |= RF_CLASS_DEFAULT_OBJECT;
        (package, bytes)
    }

    #[test]
    fn sparse_cdo_uses_saved_struct_declarations_and_exact_serial_window() {
        let (package, bytes) = fixture(
            3,
            Some(37),
            false,
            FUE5MainStreamObjectVersion::SparseClassDataStructSerialization,
        );
        let report = package.decode(&bytes, &DecodeOptions::full());
        let cdo = &report.exports[0];
        let sparse = cdo
            .sparse_class_data
            .as_ref()
            .expect("typed sparse payload");
        assert_eq!(sparse.storage, SparseClassDataStorage::Serialized);
        assert_eq!(sparse.struct_index, 3);
        assert_eq!(sparse.properties[0].name, "Scale");
        assert_eq!(sparse.properties[0].value, 37_i32);
        assert!(cdo.post_property_tail.is_none());
        assert!(cdo.object_guid.is_none());
        assert_eq!(cdo.unclassified_bytes, 0);
        assert_eq!(
            report.exports[2]
                .script_struct
                .as_ref()
                .unwrap()
                .properties
                .len(),
            1
        );
    }

    #[test]
    fn missing_or_truncated_required_sparse_pointer_is_not_complete_evidence() {
        for remaining_bytes in 0..4 {
            let (mut package, bytes) = fixture(
                0,
                None,
                false,
                FUE5MainStreamObjectVersion::SparseClassDataStructSerialization,
            );
            package.exports[0].serial_size -= 4 - remaining_bytes;
            let analysis =
                crate::analysis::analyze_package(&package, &bytes, crate::model::AssetView::Full);
            assert!(analysis.exports[0].sparse_class_data.is_none());
            assert!(
                analysis.diagnostics.iter().any(|diagnostic| {
                    diagnostic.code
                        == crate::diagnostic::DiagnosticCode::SparseClassDataUndecoded.as_str()
                }),
                "remaining pointer bytes: {remaining_bytes}"
            );
            assert!(analysis.capabilities.iter().any(|capability| {
                capability.kind == crate::model::CapabilityKind::BlueprintSparseClassData
                    && capability.status == crate::model::AnalysisStatus::Partial
            }));
            assert_eq!(analysis.status, crate::model::AnalysisStatus::Partial);
        }
    }

    #[test]
    fn absent_and_empty_sparse_data_do_not_synthesize_inherited_defaults() {
        for (pointer, storage) in [
            (0, SparseClassDataStorage::Absent),
            (3, SparseClassDataStorage::Empty),
        ] {
            let (package, bytes) = fixture(
                pointer,
                None,
                false,
                FUE5MainStreamObjectVersion::SparseClassDataStructSerialization,
            );
            let report = package.decode(&bytes, &DecodeOptions::full());
            let sparse = report.exports[0].sparse_class_data.as_ref().unwrap();
            assert_eq!(sparse.storage, storage);
            assert!(sparse.properties.is_empty());
            assert!(sparse.handlers.is_empty());
            assert!(report.exports[0].post_property_tail.is_none());
        }
    }

    #[test]
    fn invalid_refs_trailing_data_and_wrong_declarations_remain_opaque() {
        for (pointer, extra) in [(4, false), (3, true), (0, true)] {
            let (package, bytes) = fixture(
                pointer,
                Some(37),
                extra,
                FUE5MainStreamObjectVersion::SparseClassDataStructSerialization,
            );
            let report = package.decode(&bytes, &DecodeOptions::full());
            assert!(report.exports[0].sparse_class_data.is_none());
            assert!(report.exports[0].post_property_tail.is_some());
            assert_eq!(report.exports[0].unclassified_bytes, 0);
            assert!(report.diagnostics.iter().any(|diagnostic| diagnostic.code
                == crate::diagnostic::DiagnosticCode::SparseClassDataUndecoded));
        }
        let (mut package, bytes) = fixture(
            3,
            Some(37),
            false,
            FUE5MainStreamObjectVersion::SparseClassDataStructSerialization,
        );
        package.exports[2].outer_index.0 = 0;
        let report = package.decode(&bytes, &DecodeOptions::full());
        assert!(report.exports[0].sparse_class_data.is_none());
    }

    #[test]
    fn generated_table_covers_the_previous_list_and_new_native_subclasses() {
        assert!(BLUEPRINT_GENERATED_CLASSES.is_sorted());
        for name in [
            "BlueprintGeneratedClass",
            "AnimBlueprintGeneratedClass",
            "WidgetBlueprintGeneratedClass",
            "RigVMBlueprintGeneratedClass",
            "ControlRigBlueprintGeneratedClass",
            "DisplayClusterBlueprintGeneratedClass",
            "SceneStateGeneratedClass",
        ] {
            assert!(
                BLUEPRINT_GENERATED_CLASSES.binary_search(&name).is_ok(),
                "{name}"
            );
        }
    }

    #[test]
    fn native_blueprint_generated_subclasses_support_sparse_cdos_but_plain_classes_do_not() {
        let version = FUE5MainStreamObjectVersion::SparseClassDataStructSerialization;
        for (metaclass, supported) in [
            (
                (
                    "/Script/DisplayCluster",
                    "DisplayClusterBlueprintGeneratedClass",
                ),
                true,
            ),
            (("/Script/CoreUObject", "Class"), false),
        ] {
            let (package, _) =
                fixture_for_metaclass(3, None, false, version, false, None, metaclass);
            assert_eq!(
                supports_sparse_cdo(&package, &package.exports[0]),
                supported,
                "{metaclass:?}"
            );
        }
    }

    #[test]
    fn sparse_decoding_requires_both_the_version_and_cdo_class_chain() {
        let (mut package, bytes) = fixture(
            3,
            Some(37),
            false,
            FUE5MainStreamObjectVersion::SparseClassDataStructSerialization - 1,
        );
        assert!(
            package.decode(&bytes, &DecodeOptions::full()).exports[0]
                .sparse_class_data
                .is_none()
        );
        package.exports[0].object_flags = 0;
        assert!(!supports_sparse_cdo(&package, &package.exports[0]));
    }

    fn undecoded_diagnostic(diagnostic: &crate::model::AnalysisDiagnostic) -> bool {
        diagnostic.code == crate::diagnostic::DiagnosticCode::SparseClassDataUndecoded.as_str()
    }

    #[test]
    fn pointer_without_payload_is_complete_not_serialized_evidence() {
        let (package, bytes) = fixture_with(
            3,
            None,
            false,
            FUE5MainStreamObjectVersion::SparseClassDataStructSerialization,
            false,
            None,
        );
        let report = package.decode(&bytes, &DecodeOptions::full());
        let cdo = &report.exports[0];
        let sparse = cdo.sparse_class_data.as_ref().unwrap();
        assert_eq!(sparse.storage, SparseClassDataStorage::NotSerialized);
        assert_eq!(sparse.struct_index, 3);
        assert!(sparse.properties.is_empty());
        assert!(sparse.handlers.is_empty());
        assert!(cdo.post_property_tail.is_none());
        assert_eq!(cdo.unclassified_bytes, 0);
        assert!(!report.diagnostics.iter().any(|diagnostic| diagnostic.code
            == crate::diagnostic::DiagnosticCode::SparseClassDataUndecoded));

        let analysis =
            crate::analysis::analyze_package(&package, &bytes, crate::model::AssetView::Full);
        assert_eq!(analysis.status, crate::model::AnalysisStatus::Complete);
        assert!(analysis.capabilities.iter().any(|capability| {
            capability.kind == crate::model::CapabilityKind::BlueprintSparseClassData
                && capability.status == crate::model::AnalysisStatus::Complete
        }));
    }

    #[test]
    fn imported_script_struct_is_decoded_without_local_declarations() {
        let version = FUE5MainStreamObjectVersion::SparseClassDataStructSerialization;
        let (package, bytes) =
            fixture_with(-6, Some(37), false, version, true, Some("ScriptStruct"));
        let report = package.decode(&bytes, &DecodeOptions::full());
        let cdo = &report.exports[0];
        let sparse = cdo.sparse_class_data.as_ref().expect("imported sparse");
        assert_eq!(sparse.storage, SparseClassDataStorage::Serialized);
        assert_eq!(sparse.struct_index, -6);
        assert_eq!(
            sparse.struct_name.as_deref(),
            Some("/Script/Native.NativeSparse")
        );
        assert_eq!(sparse.properties[0].name, "Scale");
        assert_eq!(sparse.properties[0].value, 37_i32);
        assert!(cdo.post_property_tail.is_none());
        assert_eq!(cdo.unclassified_bytes, 0);

        let (package, bytes) = fixture_with(-6, None, false, version, false, Some("ScriptStruct"));
        let report = package.decode(&bytes, &DecodeOptions::full());
        let sparse = report.exports[0].sparse_class_data.as_ref().unwrap();
        assert_eq!(sparse.storage, SparseClassDataStorage::NotSerialized);
        assert!(report.exports[0].post_property_tail.is_none());
    }

    #[test]
    fn imported_non_script_struct_stays_opaque() {
        let version = FUE5MainStreamObjectVersion::SparseClassDataStructSerialization;
        let (package, bytes) = fixture_with(-6, Some(37), false, version, true, Some("Class"));
        let report = package.decode(&bytes, &DecodeOptions::full());
        let cdo = &report.exports[0];
        assert!(cdo.sparse_class_data.is_none());
        assert!(cdo.post_property_tail.is_some());
        assert_eq!(cdo.unclassified_bytes, 0);
        assert!(report.diagnostics.iter().any(|diagnostic| diagnostic.code
            == crate::diagnostic::DiagnosticCode::SparseClassDataUndecoded));
    }

    #[test]
    fn missing_custom_version_attempts_no_sparse_decode() {
        let (mut package, bytes) = fixture_with(0, None, false, 0, false, None);
        package
            .summary
            .custom_versions
            .retain(|version| version.key != FUE5MainStreamObjectVersion::GUID);
        assert!(!has_sparse_struct_pointer(&package));
        let analysis =
            crate::analysis::analyze_package(&package, &bytes, crate::model::AssetView::Full);
        assert!(analysis.exports[0].sparse_class_data.is_none());
        assert!(!analysis.diagnostics.iter().any(undecoded_diagnostic));
    }

    #[test]
    fn failed_sparse_decode_names_the_sparse_region_in_its_tail_reason() {
        let (package, bytes) = fixture(
            3,
            Some(37),
            true,
            FUE5MainStreamObjectVersion::SparseClassDataStructSerialization,
        );
        let analysis =
            crate::analysis::analyze_package(&package, &bytes, crate::model::AssetView::Full);
        assert!(analysis.diagnostics.iter().any(undecoded_diagnostic));
        let tail = analysis
            .known_opaque
            .iter()
            .find(|opaque| opaque.path.ends_with("/post_property_tail"))
            .expect("post-property tail");
        assert!(
            tail.reason.contains("saved CDO sparse class data"),
            "{}",
            tail.reason
        );
    }

    #[test]
    fn sparse_handler_fields_keep_saved_absence_instead_of_loaded_defaults() {
        let reflection = PackageReflection::from_classes(std::iter::empty());
        let property = PropertyEntry {
            name: "AnimGraphNode_Test".into(),
            type_str: "StructProperty".into(),
            array_index: 0,
            guid: None,
            value: crate::structured_value::json!({
                "@struct": "AnimNodeExposedValueHandler_PropertyAccess",
                "properties": [{"name": "CopyRecords", "value": [{
                    "@struct": "ExposedValueCopyRecord", "properties": [
                        {"name": "bOnlyUpdateWhenActive", "value": true}
                    ]
                }]}]
            }),
        };
        let handlers = input_handlers(&[property], 1, &reflection);
        assert_eq!(handlers.len(), 1);
        assert!(handlers[0].bound_function.is_none());
        assert!(handlers[0].function_target.is_none());
        assert_eq!(
            handlers[0].copy_records[0].only_update_when_active,
            Some(true)
        );
        assert!(handlers[0].copy_records[0].copy_index.is_none());
        assert!(handlers[0].copy_records[0].post_copy_operation.is_none());
    }
}
