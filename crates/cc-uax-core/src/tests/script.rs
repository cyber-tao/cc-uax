use super::common::*;
use crate::model::{
    ScriptBytecodeOperandValue, ScriptCodeOffsetRole, ScriptIntegerRole, ScriptPropertyReference,
};
use crate::name::NameMap;
use crate::object::{ObjectImport, PackageIndex};
use crate::package::Package;
use crate::reader::Reader;
use crate::script::bytecode::{
    BytecodeContext, ScriptRefKind, TextLiteralLayout, disassemble, layout_candidates,
};
use crate::script::expr_token::{
    self, EX_Context, EX_EndFunctionParms, EX_EndOfScript, EX_FinalFunction, EX_IntConst,
    EX_IntOne, EX_Let, EX_LocalVariable, EX_NameConst, EX_Nothing, EX_ObjectConst, EX_Return,
    EX_Self, EX_SoftObjectConst, EX_StringConst, EX_SwitchValue, EX_TextConst,
    EX_UnicodeStringConst, EX_VectorConst,
};
use crate::script::field::{FieldContext, decode_property_list};
use crate::script::{ScriptStructContext, decode_script_struct};
use crate::version::{
    FCoreObjectVersion, FFortniteMainBranchObjectVersion, FFrameworkObjectVersion,
    FReleaseObjectVersion, VersionContext, ue4, ue5,
};

#[test]
fn opcode_names_come_from_the_generated_expr_token_table() {
    assert_eq!(expr_token::name(EX_EndOfScript), Some("EX_EndOfScript"));
    assert_eq!(expr_token::name(0x03), None);
}

fn names() -> NameMap {
    NameMap {
        names: vec![
            "None".into(),              // 0
            "MyFunc".into(),            // 1
            "Target".into(),            // 2
            "ObjectProperty".into(),    // 3
            "ArrayProperty".into(),     // 4
            "Items".into(),             // 5
            "IntProperty".into(),       // 6
            "Package".into(),           // 7
            "/Game/Fx/NS_Spark".into(), // 8
        ],
    }
}

/// A package whose single import is `/Game/Fx/NS_Spark`, so object references in
/// a test stream resolve to a readable name.
fn package() -> Package {
    let base = Package::parse(&build_minimal_package()).unwrap();
    Package {
        summary: base.summary,
        names: names(),
        imports: vec![ObjectImport {
            class_package: raw(0),
            class_name: raw(7),
            outer_index: PackageIndex(0),
            object_name: raw(8),
            package_name: None,
        }],
        exports: Vec::new(),
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    }
}

fn raw(index: i32) -> crate::reader::RawName {
    crate::reader::RawName { index, number: 0 }
}

/// The fixture package's summary carries no custom versions and sets
/// FilterEditorOnly, so the modern editor-package layout is selected explicitly
/// here rather than inherited from it.
fn editor_struct_ctx(package: &Package) -> ScriptStructContext<'_> {
    ScriptStructContext {
        filter_editor_only: false,
        framework_version: FFrameworkObjectVersion::RemoveUField_Next,
        core_object_version: FCoreObjectVersion::FProperties,
        release_object_version: FReleaseObjectVersion::FFieldPathOwnerSerialization,
        ..ScriptStructContext::new(package, &VersionContext::from_summary(&package.summary))
    }
}

fn bytecode_ctx<'a>(package: &'a Package, file_version_ue5: i32) -> BytecodeContext<'a> {
    BytecodeContext {
        package,
        capture_operations: false,
        file_version_ue5,
        release_object_version: FReleaseObjectVersion::FFieldPathOwnerSerialization,
        fortnite_main_version: -1,
        text_literals: TextLiteralLayout::WithDevNotes,
        layout: crate::script::bytecode::layout_candidates(
            crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            FCoreObjectVersion::FProperties,
        )[0],
    }
}

fn run(
    script: &[u8],
    package: &Package,
    file_version_ue5: i32,
) -> crate::script::bytecode::BytecodeSummary {
    run_with(script, &bytecode_ctx(package, file_version_ue5))
}

fn run_with(script: &[u8], ctx: &BytecodeContext<'_>) -> crate::script::bytecode::BytecodeSummary {
    let mut reader = Reader::new(script);
    let (summary, failure) = disassemble(&mut reader, script.len() as u64, ctx);
    assert!(failure.is_none(), "stream should disassemble: {failure:?}");
    summary
}

fn fails_with(script: &[u8], ctx: &BytecodeContext<'_>) -> String {
    let mut reader = Reader::new(script);
    let (_, failure) = disassemble(&mut reader, script.len() as u64, ctx);
    failure.expect("stream should fail to disassemble")
}

/// An `FFieldPath` as `FPropertyProxyArchive` writes it: the path names, then the
/// owning struct.
fn push_field_path(script: &mut Vec<u8>, names: &[i32]) {
    push_i32(script, names.len() as i32);
    for name in names {
        push_raw_name(script, *name);
    }
    push_i32(script, 0); // owner
}

#[test]
fn invalid_script_names_fail_with_or_without_operation_capture() {
    let package = package();
    let mut ctx = bytecode_ctx(&package, ue5::AUTOMATIC_VERSION);
    for capture in [false, true] {
        ctx.capture_operations = capture;
        let mut literal = vec![EX_NameConst];
        push_raw_name(&mut literal, 999);
        assert!(fails_with(&literal, &ctx).contains("invalid FName"));
        let mut variable = vec![EX_LocalVariable];
        push_field_path(&mut variable, &[2]);
        put_i32(&mut variable, 9, -1); // negative suffix on a valid name
        assert!(fails_with(&variable, &ctx).contains("invalid FName"));
    }
}

#[test]
fn consumes_every_expression_and_agrees_with_both_declared_sizes() {
    let package = package();
    let mut script = Vec::new();
    script.push(EX_LocalVariable);
    push_field_path(&mut script, &[2]);
    script.push(EX_IntConst);
    push_i32(&mut script, 7);
    script.push(EX_NameConst);
    push_raw_name(&mut script, 1);
    script.push(EX_ObjectConst);
    push_i32(&mut script, -1);
    script.push(EX_EndOfScript);

    let summary = run(&script, &package, ue5::AUTOMATIC_VERSION);

    assert_eq!(summary.expressions, 5);
    // Disk: 1+16 | 1+4 | 1+8 | 1+4 | 1  = 37 bytes, all consumed by the walk.
    assert_eq!(script.len(), 37);
    // In-memory: a field path is one 8-byte pointer and a name is 12 bytes, so
    // the executed buffer is wider than the file.
    assert_eq!(summary.icode, (1 + 8) + (1 + 4) + (1 + 12) + (1 + 8) + 1);
    assert_eq!(summary.opcodes.get("EX_ObjectConst"), Some(&1));
    assert!(
        summary
            .references
            .contains(&(ScriptRefKind::Object, "/Game/Fx/NS_Spark".to_string()))
    );
}

#[test]
fn a_call_consumes_parameters_up_to_its_terminator() {
    let package = package();
    let mut script = Vec::new();
    script.push(EX_FinalFunction);
    push_i32(&mut script, -1); // stack node
    script.push(EX_IntConst);
    push_i32(&mut script, 1);
    script.push(EX_Nothing);
    script.push(EX_EndFunctionParms);

    let summary = run(&script, &package, ue5::AUTOMATIC_VERSION);

    assert_eq!(summary.expressions, 4);
    assert_eq!(summary.opcodes.get("EX_FinalFunction"), Some(&1));
    assert!(
        summary
            .references
            .contains(&(ScriptRefKind::Function, "/Game/Fx/NS_Spark".to_string()))
    );
}

// The only layout gate a reader has to honour inside an expression: below
// LARGE_WORLD_COORDINATES a vector constant is three floats, at and above it
// three doubles.
#[test]
fn vector_constants_follow_the_large_world_coordinates_gate() {
    let package = package();
    let narrow = {
        let mut script = vec![EX_VectorConst];
        script.extend_from_slice(&[0u8; 12]);
        script
    };
    let wide = {
        let mut script = vec![EX_VectorConst];
        script.extend_from_slice(&[0u8; 24]);
        script
    };

    run(&narrow, &package, ue5::LARGE_WORLD_COORDINATES - 1);
    run(&wide, &package, ue5::LARGE_WORLD_COORDINATES);

    // Reading the narrow form with the wide layout overruns the declared size.
    fails_with(
        &narrow,
        &bytecode_ctx(&package, ue5::LARGE_WORLD_COORDINATES),
    );
}

/// UE5.8 inserted `LocalizedTextWithNotes` into the middle of
/// `EBlueprintTextLiteralType` (Script.h), so `InvariantText`, `LiteralString`
/// and `StringTableEntry` moved up by one. A 5.0–5.7 invariant literal read with
/// the 5.8 table becomes four sub-expressions instead of one and the walk fails.
#[test]
fn text_literal_kinds_follow_the_saving_engine_numbering() {
    let package = package();
    // `EX_TextConst` with an invariant string: kind byte, then one EX_StringConst.
    let invariant = |kind: u8| {
        let mut script = vec![EX_TextConst, kind, EX_StringConst];
        script.extend_from_slice(b"hi\0");
        script
    };
    // A string-table entry: kind byte, object pointer, then table id and key.
    let string_table = |kind: u8| {
        let mut script = vec![EX_TextConst, kind];
        push_i32(&mut script, -1);
        script.push(EX_StringConst);
        script.extend_from_slice(b"/Game/T\0");
        script.push(EX_StringConst);
        script.extend_from_slice(b"Key\0");
        script
    };
    let before = BytecodeContext {
        text_literals: TextLiteralLayout::BeforeDevNotes,
        ..bytecode_ctx(&package, ue5::AUTOMATIC_VERSION)
    };
    let after = bytecode_ctx(&package, ue5::AUTOMATIC_VERSION);

    // 5.0–5.7 numbering: InvariantText = 2, StringTableEntry = 4.
    assert_eq!(run_with(&invariant(2), &before).expressions, 2);
    assert_eq!(run_with(&string_table(4), &before).expressions, 3);
    // 5.8 numbering: InvariantText = 3, StringTableEntry = 5.
    assert_eq!(run_with(&invariant(3), &after).expressions, 2);
    assert_eq!(run_with(&string_table(5), &after).expressions, 3);
    // Cross-reading fails instead of silently mis-sizing the literal. (Kind 3 is
    // one string under both numberings — LiteralString before, InvariantText
    // after — which is why the old table survived on some assets.)
    fails_with(&invariant(2), &after);
    fails_with(&string_table(4), &after);
    assert!(fails_with(&string_table(5), &before).contains("unknown EBlueprintTextLiteralType"));
}

#[test]
fn text_literal_layout_is_selected_by_saving_engine_or_dev_notes_version() {
    use TextLiteralLayout::{BeforeDevNotes, WithDevNotes};
    let dev_notes = FFortniteMainBranchObjectVersion::AddDevNotesToFText;
    assert_eq!(TextLiteralLayout::for_package(5, 7, -1), BeforeDevNotes);
    assert_eq!(
        TextLiteralLayout::for_package(5, 7, dev_notes - 1),
        BeforeDevNotes
    );
    assert_eq!(
        TextLiteralLayout::for_package(5, 7, dev_notes),
        WithDevNotes
    );
    assert_eq!(TextLiteralLayout::for_package(5, 8, -1), WithDevNotes);
    assert_eq!(TextLiteralLayout::for_package(6, 0, -1), WithDevNotes);
}

/// The expressions decoded before a failure are still evidence: keeping them
/// means a broken literal deep in a function does not erase the calls and
/// references its first half made.
#[test]
fn a_failed_walk_keeps_the_expressions_decoded_before_it_stopped() {
    let package = package();
    let mut script = Vec::new();
    script.push(EX_ObjectConst);
    push_i32(&mut script, -1);
    script.push(0x7F); // not an opcode
    let mut reader = Reader::new(&script);
    let (summary, failure) = disassemble(
        &mut reader,
        script.len() as u64,
        &bytecode_ctx(&package, ue5::AUTOMATIC_VERSION),
    );
    assert!(failure.is_some());
    assert_eq!(summary.expressions, 1);
    assert!(
        summary
            .references
            .contains(&(ScriptRefKind::Object, "/Game/Fx/NS_Spark".to_string()))
    );
}

#[test]
fn a_soft_object_constant_yields_the_path_its_string_literal_holds() {
    let package = package();
    let mut script = vec![EX_SoftObjectConst, EX_StringConst];
    script.extend_from_slice(b"/Game/Runtime/Loaded.Loaded\0");

    let summary = run(&script, &package, ue5::AUTOMATIC_VERSION);

    assert!(summary.references.contains(&(
        ScriptRefKind::SoftObject,
        "/Game/Runtime/Loaded.Loaded".to_string()
    )));
}

#[test]
fn a_unicode_string_constant_ends_at_its_two_byte_terminator() {
    let package = package();
    let mut script = vec![EX_UnicodeStringConst];
    for unit in "Hi".encode_utf16() {
        push_u16(&mut script, unit);
    }
    push_u16(&mut script, 0);
    script.push(EX_EndOfScript);

    let summary = run(&script, &package, ue5::AUTOMATIC_VERSION);

    assert_eq!(summary.expressions, 2);
    assert_eq!(summary.opcodes.get("EX_UnicodeStringConst"), Some(&1));
}

// EX_SwitchValue reads its case count first and then that many triples; getting
// the count wrong silently desynchronizes the rest of the function.
#[test]
fn switch_value_reads_exactly_its_declared_case_count() {
    let package = package();
    let mut script = vec![EX_SwitchValue];
    push_u16(&mut script, 2); // cases
    push_i32(&mut script, 0); // end offset
    script.push(EX_Nothing); // index term
    for _ in 0..2 {
        script.push(EX_Nothing); // case index value
        push_i32(&mut script, 0); // next-case offset
        script.push(EX_Nothing); // case term
    }
    script.push(EX_Nothing); // default term

    let summary = run(&script, &package, ue5::AUTOMATIC_VERSION);

    assert_eq!(summary.expressions, 1 + 1 + 4 + 1);
}

#[test]
fn an_unknown_opcode_stops_the_walk_instead_of_guessing_a_width() {
    let package = package();
    let script = [0xFEu8, 0x00, 0x00];

    let error = fails_with(&script, &bytecode_ctx(&package, ue5::AUTOMATIC_VERSION));

    assert!(error.contains("unknown script opcode 0xFE"));
}

#[test]
fn a_truncated_expression_is_an_error_rather_than_a_short_read() {
    let package = package();
    // EX_IntConst promises four bytes and only two are present.
    let script = [EX_IntConst, 0x01, 0x02];

    fails_with(&script, &bytecode_ctx(&package, ue5::AUTOMATIC_VERSION));
}

#[test]
fn a_call_missing_its_terminator_reports_the_missing_opcode() {
    let package = package();
    let mut script = vec![EX_FinalFunction];
    push_i32(&mut script, 0);
    script.push(EX_Nothing);

    let error = fails_with(&script, &bytecode_ctx(&package, ue5::AUTOMATIC_VERSION));

    assert!(error.contains("EX_EndFunctionParms"));
}

/// One `FField`: name, editor flags, no metadata, then `FProperty`'s fixed block.
fn push_field_header(data: &mut Vec<u8>, name: i32) {
    push_raw_name(data, name);
    push_u32(data, 0); // FField flags (present when editor data is kept)
    push_u32(data, 0); // bHasMetaData, written as a 32-bit legacy bool
    push_i32(data, 1); // ArrayDim
    push_i32(data, 8); // ElementSize
    push_u64(data, 0x0000_0004); // PropertyFlags
    push_u16(data, 0); // RepIndex
    push_raw_name(data, 0); // RepNotifyFunc = None
    data.push(0); // BlueprintReplicationCondition
}

#[test]
fn child_properties_decode_with_their_nested_inner_fields() {
    let package = package();
    let ctx = FieldContext {
        package: &package,
        filter_editor_only: false,
    };
    let mut data = Vec::new();
    push_i32(&mut data, 2); // ChildProperties count

    push_raw_name(&mut data, 3); // ObjectProperty
    push_field_header(&mut data, 2); // Target
    push_i32(&mut data, -1); // PropertyClass

    push_raw_name(&mut data, 4); // ArrayProperty
    push_field_header(&mut data, 5); // Items
    push_raw_name(&mut data, 6); // Inner type: IntProperty
    push_field_header(&mut data, 5);

    let mut reader = Reader::new(&data);
    let fields =
        decode_property_list(&mut reader, data.len() as u64, &ctx).expect("fields should decode");

    assert_eq!(reader.pos(), data.len() as u64);
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "Target");
    assert_eq!(fields[0].type_name, "ObjectProperty");
    assert_eq!(fields[0].type_object.as_deref(), Some("/Game/Fx/NS_Spark"));
    assert_eq!(fields[1].type_name, "ArrayProperty");
    assert_eq!(fields[1].inner.len(), 1);
    assert_eq!(fields[1].inner[0].type_name, "IntProperty");
}

#[test]
fn child_properties_require_a_positive_array_dimension() {
    let package = package();
    let ctx = FieldContext {
        package: &package,
        filter_editor_only: false,
    };
    for dimension in [i32::MIN, -1, 0, 1, 3] {
        let mut data = Vec::new();
        push_i32(&mut data, 1);
        push_raw_name(&mut data, 6); // IntProperty
        let dimension_offset = data.len() + 16;
        push_field_header(&mut data, 2);
        put_i32(&mut data, dimension_offset, dimension);
        let result = decode_property_list(&mut Reader::new(&data), data.len() as u64, &ctx);
        if dimension <= 0 {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("ArrayDim must be positive"),
                "dimension {dimension}"
            );
        } else {
            assert_eq!(result.unwrap()[0].array_dim, dimension);
        }
    }
}

#[test]
fn an_unrecognized_property_type_is_refused_rather_than_skipped() {
    let package = package();
    let ctx = FieldContext {
        package: &package,
        filter_editor_only: false,
    };
    let mut data = Vec::new();
    push_i32(&mut data, 1);
    push_raw_name(&mut data, 5); // "Items" is not a field class name
    push_field_header(&mut data, 2);

    let mut reader = Reader::new(&data);
    let error = decode_property_list(&mut reader, data.len() as u64, &ctx)
        .expect_err("an unknown field width would desynchronize everything after it");

    assert!(format!("{error:#}").contains("unknown property type `Items`"));
}

#[test]
fn a_function_struct_decodes_its_shape_script_and_flags() {
    let package = package();
    let ctx = editor_struct_ctx(&package);

    let script = vec![EX_Return, EX_Nothing, EX_EndOfScript];

    let mut data = Vec::new();
    push_i32(&mut data, -1); // SuperStruct
    push_i32(&mut data, 0); // Children count
    push_i32(&mut data, 1); // ChildProperties count
    push_raw_name(&mut data, 3); // ObjectProperty
    push_field_header(&mut data, 2); // Target
    push_i32(&mut data, 0); // PropertyClass
    push_i32(&mut data, 3); // BytecodeBufferSize
    push_i32(&mut data, script.len() as i32); // SerializedScriptSize
    data.extend_from_slice(&script);
    push_u32(&mut data, 0x0000_0800); // FunctionFlags: Event
    push_i32(&mut data, 0); // EventGraphFunction
    push_i32(&mut data, 0); // EventGraphCallOffset

    let mut reader = Reader::new(&data);
    let decoded = decode_script_struct(
        &mut reader,
        data.len() as u64,
        "/Script/CoreUObject.Function",
        &ctx,
    )
    .expect("the function struct should decode");

    assert_eq!(decoded.end, data.len() as u64);
    assert_eq!(decoded.super_struct.as_deref(), Some("/Game/Fx/NS_Spark"));
    assert_eq!(decoded.properties.len(), 1);
    let code = decoded.bytecode.expect("the function carries script");
    assert!(code.failure.is_none());
    assert!(code.sizes_agree());
    assert_eq!(code.serialized_size, 3);
    let function = decoded
        .function
        .expect("a Function export has UFunction data");
    assert_eq!(
        crate::script::function_flag_names(function.flags),
        ["Event"]
    );
}

// FUNC_Net inserts a replication offset before the event-graph fields; missing it
// shifts everything after it.
#[test]
fn a_networked_function_reads_its_replication_offset() {
    let package = package();
    let ctx = editor_struct_ctx(&package);

    let mut data = Vec::new();
    push_i32(&mut data, 0); // SuperStruct
    push_i32(&mut data, 0); // Children count
    push_i32(&mut data, 0); // ChildProperties count
    push_i32(&mut data, 0); // BytecodeBufferSize
    push_i32(&mut data, 0); // SerializedScriptSize
    push_u32(&mut data, 0x0000_0040); // FunctionFlags: Net
    push_u16(&mut data, 0); // RepOffset
    push_i32(&mut data, 0); // EventGraphFunction
    push_i32(&mut data, 0); // EventGraphCallOffset

    let mut reader = Reader::new(&data);
    let decoded = decode_script_struct(
        &mut reader,
        data.len() as u64,
        "/Script/CoreUObject.Function",
        &ctx,
    )
    .expect("a networked function should decode");

    assert_eq!(decoded.end, data.len() as u64);
    assert!(decoded.bytecode.is_none());
}

// Below FCoreObjectVersion::FProperties there is no ChildProperties block at all,
// and a missing custom version selects that older layout.
#[test]
fn a_package_without_the_fproperties_version_has_no_child_properties_block() {
    let package = package();
    let ctx = ScriptStructContext {
        core_object_version: FCoreObjectVersion::FProperties - 1,
        ..editor_struct_ctx(&package)
    };

    let mut data = Vec::new();
    push_i32(&mut data, 0); // SuperStruct
    push_i32(&mut data, 0); // Children count
    push_i32(&mut data, 0); // BytecodeBufferSize
    push_i32(&mut data, 0); // SerializedScriptSize
    push_u32(&mut data, 0); // FunctionFlags
    push_i32(&mut data, 0); // EventGraphFunction
    push_i32(&mut data, 0); // EventGraphCallOffset

    let mut reader = Reader::new(&data);
    let decoded = decode_script_struct(
        &mut reader,
        data.len() as u64,
        "/Script/CoreUObject.Function",
        &ctx,
    )
    .expect("the legacy layout should decode");

    assert_eq!(decoded.end, data.len() as u64);
    assert!(decoded.properties.is_empty());
}

#[test]
fn a_generated_class_decodes_its_uclass_block() {
    let package = package();
    let ctx = editor_struct_ctx(&package);

    let mut data = Vec::new();
    push_i32(&mut data, 0); // SuperStruct
    push_i32(&mut data, 0); // Children count
    push_i32(&mut data, 0); // ChildProperties count
    push_i32(&mut data, 0); // BytecodeBufferSize
    push_i32(&mut data, 0); // SerializedScriptSize
    // UClass::Serialize
    push_i32(&mut data, 1); // FuncMap count
    push_raw_name(&mut data, 1); // MyFunc
    push_i32(&mut data, 0); // function object
    push_u32(&mut data, 0); // ClassFlags
    push_i32(&mut data, 0); // ClassWithin
    push_raw_name(&mut data, 0); // ClassConfigName
    push_i32(&mut data, -1); // ClassGeneratedBy
    push_i32(&mut data, 1); // Interfaces count
    push_i32(&mut data, -1); // interface class
    push_i32(&mut data, 0); // pointer offset
    push_u32(&mut data, 0); // bImplementedByK2
    push_u32(&mut data, 0); // bDeprecatedForceScriptOrder
    push_raw_name(&mut data, 0); // reserved name
    push_u32(&mut data, 0); // bCooked
    push_i32(&mut data, -1); // ClassDefaultObject

    let mut reader = Reader::new(&data);
    let decoded = decode_script_struct(
        &mut reader,
        data.len() as u64,
        "/Script/Engine.BlueprintGeneratedClass",
        &ctx,
    )
    .expect("a generated class should decode");

    assert_eq!(decoded.end, data.len() as u64);
    assert_eq!(decoded.super_struct_index, 0);
    assert!(decoded.super_struct.is_none());
    assert!(decoded.function.is_none());
    let class = decoded.class.expect("a class export has UClass data");
    assert_eq!(class.functions.len(), 1);
    assert_eq!(class.functions[0].0, "MyFunc");
    assert_eq!(
        class.class_generated_by.as_deref(),
        Some("/Game/Fx/NS_Spark")
    );
    assert_eq!(class.interfaces, ["/Game/Fx/NS_Spark"]);
    assert_eq!(class.default_object.as_deref(), Some("/Game/Fx/NS_Spark"));
}

// The reflection walk follows a class to its super class by the raw package
// index, which the resolved name alone cannot give back: a positive index is an
// export of this package, a negative one an import the walk cannot enter.
#[test]
fn a_generated_class_records_its_super_struct_index() {
    let package = package();
    let ctx = editor_struct_ctx(&package);
    for super_struct in [-1, 3] {
        let mut data = Vec::new();
        push_i32(&mut data, super_struct); // SuperStruct
        push_i32(&mut data, 0); // Children count
        push_i32(&mut data, 0); // ChildProperties count
        push_i32(&mut data, 0); // BytecodeBufferSize
        push_i32(&mut data, 0); // SerializedScriptSize
        push_i32(&mut data, 0); // FuncMap count
        push_u32(&mut data, 0); // ClassFlags
        push_i32(&mut data, 0); // ClassWithin
        push_raw_name(&mut data, 0); // ClassConfigName
        push_i32(&mut data, 0); // ClassGeneratedBy
        push_i32(&mut data, 0); // Interfaces count
        push_u32(&mut data, 0); // bDeprecatedForceScriptOrder
        push_raw_name(&mut data, 0); // reserved name
        push_u32(&mut data, 0); // bCooked
        push_i32(&mut data, 0); // ClassDefaultObject

        let mut reader = Reader::new(&data);
        let decoded = decode_script_struct(
            &mut reader,
            data.len() as u64,
            "/Script/Engine.BlueprintGeneratedClass",
            &ctx,
        )
        .expect("a generated class should decode");

        assert_eq!(decoded.super_struct_index, super_struct);
        assert!(decoded.super_struct.is_some());
    }
}

fn ue4_struct_ctx(package: &Package, file_version_ue4: i32) -> ScriptStructContext<'_> {
    ScriptStructContext {
        file_version_ue4,
        ..editor_struct_ctx(package)
    }
}

fn empty_struct_block(data: &mut Vec<u8>) {
    push_i32(data, 0); // SuperStruct
    push_i32(data, 0); // Children count
    push_i32(data, 0); // ChildProperties count
    push_i32(data, 0); // BytecodeBufferSize
    push_i32(data, 0); // SerializedScriptSize
}

#[test]
fn the_event_graph_pair_of_a_function_follows_its_ue4_version() {
    let package = package();
    for (ue4, has_pair) in [
        (
            ue4::VER_UE4_SERIALIZE_BLUEPRINT_EVENTGRAPH_FASTCALLS_IN_UFUNCTION - 1,
            false,
        ),
        (
            ue4::VER_UE4_SERIALIZE_BLUEPRINT_EVENTGRAPH_FASTCALLS_IN_UFUNCTION,
            true,
        ),
    ] {
        let mut data = Vec::new();
        empty_struct_block(&mut data);
        push_u32(&mut data, 0); // FunctionFlags
        if has_pair {
            push_i32(&mut data, -1); // EventGraphFunction
            push_i32(&mut data, 7); // EventGraphCallOffset
        }
        let mut reader = Reader::new(&data);
        let decoded = decode_script_struct(
            &mut reader,
            data.len() as u64,
            "/Script/CoreUObject.Function",
            &ue4_struct_ctx(&package, ue4),
        )
        .unwrap_or_else(|error| panic!("{ue4}: {error:#}"));
        let function = decoded.function.unwrap();
        assert_eq!(decoded.end, data.len() as u64, "{ue4}");
        assert_eq!(
            function.event_graph_call_offset,
            if has_pair { 7 } else { 0 }
        );
        assert_eq!(function.event_graph_function.is_some(), has_pair);
    }
}

fn class_block(ue4: i32) -> Vec<u8> {
    let mut data = Vec::new();
    empty_struct_block(&mut data);
    push_i32(&mut data, 0); // FuncMap count
    push_u32(&mut data, 0); // ClassFlags
    push_i32(&mut data, 0); // ClassWithin
    push_raw_name(&mut data, 0); // ClassConfigName
    let interfaces = |data: &mut Vec<u8>| {
        push_i32(data, 1);
        push_i32(data, -1); // interface class
        push_i32(data, 0);
        push_u32(data, 0);
    };
    if ue4 < ue4::VER_UE4_UCLASS_SERIALIZE_INTERFACES_AFTER_LINKING {
        interfaces(&mut data);
        push_i32(&mut data, 0); // ClassGeneratedBy
    } else {
        push_i32(&mut data, 0); // ClassGeneratedBy
        interfaces(&mut data);
    }
    push_u32(&mut data, 0); // bDeprecatedForceScriptOrder
    push_raw_name(&mut data, 0); // reserved name
    if ue4 >= ue4::VER_UE4_ADD_COOKED_TO_UCLASS {
        push_u32(&mut data, 0); // bCooked
    }
    push_i32(&mut data, -1); // ClassDefaultObject
    data
}

#[test]
fn class_interfaces_and_the_cooked_flag_follow_their_ue4_versions() {
    let package = package();
    for ue4 in [
        ue4::VER_UE4_ADD_COOKED_TO_UCLASS - 1,
        ue4::VER_UE4_ADD_COOKED_TO_UCLASS,
        ue4::VER_UE4_UCLASS_SERIALIZE_INTERFACES_AFTER_LINKING - 1,
        ue4::VER_UE4_UCLASS_SERIALIZE_INTERFACES_AFTER_LINKING,
    ] {
        let data = class_block(ue4);
        let mut reader = Reader::new(&data);
        let decoded = decode_script_struct(
            &mut reader,
            data.len() as u64,
            "/Script/Engine.BlueprintGeneratedClass",
            &ue4_struct_ctx(&package, ue4),
        )
        .unwrap_or_else(|error| panic!("{ue4}: {error:#}"));
        let class = decoded.class.unwrap();
        assert_eq!(decoded.end, data.len() as u64, "{ue4}");
        assert_eq!(class.interfaces, ["/Game/Fx/NS_Spark"], "{ue4}");
        assert!(class.class_generated_by.is_none(), "{ue4}");
        assert_eq!(
            class.default_object.as_deref(),
            Some("/Game/Fx/NS_Spark"),
            "{ue4}"
        );
    }
}

#[test]
fn field_flags_are_absent_only_from_a_filter_editor_only_package_saved_by_5_8() {
    for (minor, has_flags) in [(7, true), (8, false)] {
        let mut package = package();
        package.summary.engine_version.major = 5;
        package.summary.engine_version.minor = minor;
        let ctx = FieldContext {
            package: &package,
            filter_editor_only: true,
        };
        let mut data = Vec::new();
        push_i32(&mut data, 1);
        push_raw_name(&mut data, 6); // IntProperty
        push_raw_name(&mut data, 2); // Target
        if has_flags {
            push_u32(&mut data, 0);
        }
        push_u32(&mut data, 0); // bHasMetaData
        push_i32(&mut data, 1); // ArrayDim
        push_i32(&mut data, 4); // ElementSize
        push_u64(&mut data, 0);
        push_u16(&mut data, 0);
        push_raw_name(&mut data, 0);
        data.push(0);
        let mut reader = Reader::new(&data);
        let fields = decode_property_list(&mut reader, data.len() as u64, &ctx)
            .unwrap_or_else(|error| panic!("5.{minor}: {error:#}"));
        assert_eq!(fields[0].name, "Target");
        assert_eq!(reader.pos(), data.len() as u64, "5.{minor}");
    }
}

fn layout_ctx<'a>(
    package: &'a Package,
    file_version_ue4: i32,
    core_object_version: i32,
) -> BytecodeContext<'a> {
    BytecodeContext {
        layout: layout_candidates(file_version_ue4, core_object_version)[0],
        ..bytecode_ctx(package, 0)
    }
}

#[test]
fn a_uproperty_pointer_is_an_object_index_below_fproperties() {
    let package = package();
    let mut script = vec![EX_Let];
    push_i32(&mut script, -1); // UProperty*
    script.push(EX_LocalVariable);
    push_i32(&mut script, -1);
    script.push(EX_IntConst);
    push_i32(&mut script, 5);
    script.push(EX_EndOfScript);
    let ctx = layout_ctx(
        &package,
        ue4::VER_UE4_AUTOMATIC_VERSION,
        FCoreObjectVersion::FProperties - 1,
    );
    let summary = run_with(&script, &ctx);
    assert_eq!(summary.expressions, 4);
    // 1 + 8 | 1 + 8 | 1 + 4 | 1
    assert_eq!(summary.icode, 24);
    assert_eq!(script.len(), 1 + 4 + 1 + 4 + 1 + 4 + 1);
}

#[test]
fn a_4_8_stream_has_no_let_property_and_a_context_type_byte() {
    let package = package();
    let latest_4_8 = release_ue4_latest((4, 8));
    let mut script = vec![EX_Let];
    script.push(EX_LocalVariable);
    push_i32(&mut script, -1);
    script.push(EX_IntConst);
    push_i32(&mut script, 1);
    script.push(EX_Context);
    script.push(EX_Self);
    push_u32(&mut script, 0); // code skip
    push_i32(&mut script, -1); // r-value property
    script.push(0x20); // r-value property type
    script.push(EX_Nothing);
    script.push(EX_EndOfScript);
    let ctx = layout_ctx(&package, latest_4_8, FCoreObjectVersion::FProperties - 1);
    assert!(!ctx.layout.let_property && ctx.layout.context_type_byte);
    let summary = run_with(&script, &ctx);
    assert_eq!(summary.expressions, 7);
}

#[test]
fn text_const_has_a_literal_byte_only_from_4_12() {
    let package = package();
    let three_strings = |script: &mut Vec<u8>| {
        for _ in 0..3 {
            script.push(EX_StringConst);
            script.extend_from_slice(b"x\0");
        }
    };
    let mut old = vec![EX_TextConst];
    three_strings(&mut old);
    old.push(EX_EndOfScript);
    let ctx = layout_ctx(
        &package,
        release_ue4_latest((4, 10)),
        FCoreObjectVersion::FProperties - 1,
    );
    assert_eq!(run_with(&old, &ctx).expressions, 5);

    let mut new = vec![EX_TextConst, 1]; // LocalizedText
    three_strings(&mut new);
    new.push(EX_EndOfScript);
    let ctx = layout_ctx(
        &package,
        release_ue4_latest((4, 12)) + 1,
        FCoreObjectVersion::FProperties - 1,
    );
    assert_eq!(run_with(&new, &ctx).expressions, 5);
}

#[test]
fn a_version_between_two_releases_falls_back_to_the_layout_both_sizes_agree_with() {
    let package = package();
    let between = release_ue4_latest((4, 8)) + 1;
    assert!(layout_candidates(between, FCoreObjectVersion::FProperties - 1).len() == 2);

    // An old-layout `EX_Context`: r-value property then a type byte that the new
    // layout would read as an `EX_Jump` and overrun.
    let mut script = vec![EX_Context, EX_Self];
    push_u32(&mut script, 0);
    push_i32(&mut script, -1);
    script.push(0x06);
    script.push(EX_IntOne);
    script.push(EX_EndOfScript);
    let mut data = Vec::new();
    push_i32(&mut data, 0); // SuperStruct
    push_i32(&mut data, 0); // Children count
    push_i32(&mut data, 17); // BytecodeBufferSize (old layout: 1+1+4+8+1+1+1)
    push_i32(&mut data, script.len() as i32);
    data.extend_from_slice(&script);
    push_u32(&mut data, 0); // FunctionFlags
    push_i32(&mut data, 0);
    push_i32(&mut data, 0);
    let ctx = ScriptStructContext {
        core_object_version: FCoreObjectVersion::FProperties - 1,
        ..ue4_struct_ctx(&package, between)
    };
    let mut reader = Reader::new(&data);
    let decoded = decode_script_struct(
        &mut reader,
        data.len() as u64,
        "/Script/CoreUObject.Function",
        &ctx,
    )
    .unwrap();
    let code = decoded.bytecode.unwrap();
    assert!(code.failure.is_none(), "{:?}", code.failure);
    assert!(code.sizes_agree());
    assert!(code.fallback);
    assert!(!code.layout.let_property && code.layout.context_type_byte);
}
/// The newest `FileVersionUE4` a release writes, from the generated tables.
fn release_ue4_latest(release: (u16, u16)) -> i32 {
    let position = crate::version::RELEASES
        .iter()
        .position(|candidate| *candidate == release)
        .unwrap();
    ue4::LATEST_BY_RELEASE[position]
}

fn detailed_run(script: &[u8], package: &Package) -> crate::script::bytecode::BytecodeSummary {
    let ctx = BytecodeContext {
        capture_operations: true,
        ..bytecode_ctx(package, ue5::AUTOMATIC_VERSION)
    };
    run_with(script, &ctx)
}

#[test]
fn ordered_bytecode_distinguishes_three_saved_ubergraph_entrypoints() {
    let package = package();
    let streams: Vec<_> = [3713, 3483, 3232]
        .into_iter()
        .map(|entrypoint| {
            let mut script = vec![
                expr_token::EX_Tracepoint,
                expr_token::EX_WireTracepoint,
                expr_token::EX_Tracepoint,
                expr_token::EX_LocalFinalFunction,
            ];
            push_i32(&mut script, -1);
            script.push(EX_IntConst);
            push_i32(&mut script, entrypoint);
            script.extend([
                EX_EndFunctionParms,
                expr_token::EX_WireTracepoint,
                EX_Return,
                EX_Nothing,
                EX_EndOfScript,
            ]);
            detailed_run(&script, &package)
        })
        .collect();
    for stream in &streams {
        assert_eq!(stream.opcodes, streams[0].opcodes);
        assert_eq!(stream.references, streams[0].references);
        assert_eq!(stream.expressions, 10);
        assert_eq!(stream.icode, 22);
    }
    let constants: Vec<_> = streams
        .iter()
        .map(|stream| {
            let operations = stream.operations.as_ref().unwrap();
            let call = &operations[3];
            assert_eq!(
                (call.serialized_offset, call.vm_offset, call.depth),
                (3, 3, 0)
            );
            assert_eq!((call.serialized_end_offset, call.vm_end_offset), (14, 18));
            let constant = &operations[4];
            assert_eq!(
                (
                    constant.serialized_offset,
                    constant.vm_offset,
                    constant.depth
                ),
                (8, 12, 1)
            );
            assert_eq!(
                (
                    constant.operands[0].serialized_offset,
                    constant.operands[0].vm_offset
                ),
                (9, 13)
            );
            match &constant.operands[0].value {
                ScriptBytecodeOperandValue::Integer {
                    value,
                    bits: 32,
                    signed: true,
                    role: ScriptIntegerRole::Constant,
                } => value.clone(),
                other => panic!("expected an exact entrypoint literal: {other:?}"),
            }
        })
        .collect();
    assert_eq!(constants, ["3713", "3483", "3232"]);
}

#[test]
fn ordered_bytecode_preserves_sequence_when_histograms_are_identical() {
    let package = package();
    let build = |values: [i32; 2]| {
        let mut script = Vec::new();
        for value in values {
            script.push(EX_IntConst);
            push_i32(&mut script, value);
        }
        script.push(EX_EndOfScript);
        detailed_run(&script, &package)
    };
    let first = build([4, 9]);
    let second = build([9, 4]);
    assert_eq!(first.opcodes, second.opcodes);
    assert_eq!(first.references, second.references);
    assert_eq!(first.icode, second.icode);
    assert_ne!(first.operations, second.operations);
}

#[test]
fn ordered_bytecode_marks_branch_roles_without_inventing_dynamic_targets() {
    let package = package();
    let mut script = vec![expr_token::EX_Jump];
    push_u32(&mut script, 5);
    script.push(expr_token::EX_ComputedJump);
    script.push(EX_LocalVariable);
    push_field_path(&mut script, &[2]);
    script.push(EX_EndOfScript);
    let first = detailed_run(&script, &package);
    let mut changed = script.clone();
    changed[1..5].copy_from_slice(&6u32.to_le_bytes());
    let second = detailed_run(&changed, &package);
    assert_eq!(first.opcodes, second.opcodes);
    assert_ne!(first.operations, second.operations);
    let operations = first.operations.unwrap();
    assert_eq!(
        operations[0].operands[0].value,
        ScriptBytecodeOperandValue::CodeOffset {
            value: 5,
            role: ScriptCodeOffsetRole::AbsoluteTarget,
        }
    );
    assert_eq!(operations[1].opcode, "EX_ComputedJump");
    assert!(operations[1].operands.is_empty());
    assert_eq!(operations[2].depth, 1);
    assert_eq!(
        operations[2].operands[0].value,
        ScriptBytecodeOperandValue::PropertyReference {
            reference: ScriptPropertyReference::FieldPath {
                path: vec!["Target".into()],
                owner_index: Some(0),
                owner: None
            }
        }
    );
}

#[test]
fn detailed_float_constants_preserve_nan_payloads_and_negative_zero() {
    let package = package();
    let mut script = vec![expr_token::EX_FloatConst];
    push_u32(&mut script, 0x7fc0_1234);
    script.push(expr_token::EX_DoubleConst);
    script.extend_from_slice(&0x8000_0000_0000_0000u64.to_le_bytes());
    script.push(EX_EndOfScript);
    let operations = detailed_run(&script, &package).operations.unwrap();
    assert_eq!(
        operations[0].operands[0].value,
        ScriptBytecodeOperandValue::Float {
            bits: 32,
            value: "NaN".into(),
            raw_bits: "7fc01234".into(),
        }
    );
    assert_eq!(
        operations[1].operands[0].value,
        ScriptBytecodeOperandValue::Float {
            bits: 64,
            value: "-0".into(),
            raw_bits: "8000000000000000".into(),
        }
    );
}

#[test]
fn detailed_capture_is_optional_and_does_not_change_summary_evidence() {
    let package = package();
    let mut script = vec![EX_ObjectConst];
    push_i32(&mut script, -1);
    script.push(EX_EndOfScript);
    let summary = run(&script, &package, ue5::AUTOMATIC_VERSION);
    let details = detailed_run(&script, &package);
    assert!(summary.operations.is_none());
    assert_eq!(summary.icode, details.icode);
    assert_eq!(summary.expressions, details.expressions);
    assert_eq!(summary.opcodes, details.opcodes);
    assert_eq!(summary.references, details.references);
    assert_eq!(details.operations.unwrap().len(), 2);
}

#[test]
fn detailed_partial_operations_stop_at_unknown_and_truncated_payloads() {
    let package = package();
    let ctx = BytecodeContext {
        capture_operations: true,
        ..bytecode_ctx(&package, ue5::AUTOMATIC_VERSION)
    };
    let script = [EX_IntOne, 0x03, EX_ObjectConst, 0xff, 0xff, 0xff, 0xff];
    let mut reader = Reader::new(&script);
    let (summary, failure) = disassemble(&mut reader, script.len() as u64, &ctx);
    assert!(failure.unwrap().contains("unknown script opcode 0x03"));
    assert_eq!(reader.pos(), 2);
    assert!(summary.references.is_empty());
    let operations = summary.operations.unwrap();
    assert_eq!(operations.len(), 2);
    assert!(operations[0].complete);
    assert!(!operations[1].complete);
    assert_eq!(operations[1].opcode_value, 0x03);
    let script = [EX_Return, EX_IntConst, 1, 2];
    let mut reader = Reader::new(&script);
    let (summary, failure) = disassemble(&mut reader, script.len() as u64, &ctx);
    assert!(failure.is_some());
    let operations = summary.operations.unwrap();
    assert_eq!(operations.len(), 2);
    assert!(operations.iter().all(|operation| !operation.complete));
    assert_eq!(operations[1].depth, 1);
    assert_eq!(operations[1].serialized_end_offset, 2);
}

#[test]
fn detailed_ue4_operands_preserve_legacy_property_indices_and_name_widths() {
    let package = package();
    let mut script = vec![EX_LocalVariable];
    push_i32(&mut script, -1);
    script.push(EX_NameConst);
    push_raw_name(&mut script, 2);
    script.push(EX_EndOfScript);
    let ctx = BytecodeContext {
        capture_operations: true,
        ..layout_ctx(
            &package,
            release_ue4_latest((4, 4)),
            FCoreObjectVersion::FProperties - 1,
        )
    };
    let operations = run_with(&script, &ctx).operations.unwrap();
    assert_eq!(
        (
            operations[0].serialized_end_offset,
            operations[0].vm_end_offset
        ),
        (5, 9)
    );
    assert_eq!(
        operations[0].operands[0].value,
        ScriptBytecodeOperandValue::PropertyReference {
            reference: ScriptPropertyReference::LegacyObject {
                package_index: -1,
                target: Some("/Game/Fx/NS_Spark".into())
            }
        }
    );
    assert_eq!(
        (
            operations[1].serialized_end_offset,
            operations[1].vm_end_offset
        ),
        (14, 18)
    );
    assert_eq!(
        operations[1].operands[0].value,
        ScriptBytecodeOperandValue::Name {
            value: "Target".into()
        }
    );
}

#[test]
fn detailed_string_constants_retain_raw_bytes_when_display_is_lossy() {
    let package = package();
    let mut script = vec![EX_StringConst, 0xff, 0, EX_UnicodeStringConst];
    push_u16(&mut script, 0xd800);
    push_u16(&mut script, 0);
    script.push(EX_EndOfScript);
    let operations = detailed_run(&script, &package).operations.unwrap();
    assert!(matches!(&operations[0].operands[0].value,
        ScriptBytecodeOperandValue::String { encoding: crate::model::ScriptStringEncoding::Ansi,
            value, bytes_hex } if value == "\u{fffd}" && bytes_hex == "ff"));
    assert!(matches!(&operations[1].operands[0].value,
        ScriptBytecodeOperandValue::String { encoding: crate::model::ScriptStringEncoding::Utf16Le,
            value, bytes_hex } if value == "\u{fffd}" && bytes_hex == "00d8"));
    assert_eq!(
        (
            operations[1].serialized_offset,
            operations[1].serialized_end_offset
        ),
        (3, 8)
    );
}

#[test]
fn detailed_offsets_are_relative_to_the_script_region_not_the_package() {
    let package = package();
    let mut data = vec![0xff, 0xff];
    data.push(EX_LocalVariable);
    push_i32(&mut data, 1);
    push_raw_name(&mut data, 2);
    push_i32(&mut data, -1);
    data.push(EX_EndOfScript);
    let ctx = BytecodeContext {
        capture_operations: true,
        ..bytecode_ctx(&package, ue5::AUTOMATIC_VERSION)
    };
    let mut reader = Reader::new(&data);
    reader.seek(2).unwrap();
    let (summary, failure) = disassemble(&mut reader, data.len() as u64, &ctx);
    assert!(failure.is_none());
    let operations = summary.operations.unwrap();
    assert_eq!(
        (operations[0].serialized_offset, operations[0].vm_offset),
        (0, 0)
    );
    assert_eq!(
        (
            operations[0].serialized_end_offset,
            operations[0].vm_end_offset
        ),
        (17, 9)
    );
    assert_eq!(
        operations[0].operands[0].value,
        ScriptBytecodeOperandValue::PropertyReference {
            reference: ScriptPropertyReference::FieldPath {
                path: vec!["Target".into()],
                owner_index: Some(-1),
                owner: Some("/Game/Fx/NS_Spark".into()),
            }
        }
    );
}

// Ordered operations are a full-view detail: the logic view keeps the bytecode
// summary and references but neither the operations nor their capability.
#[test]
fn bytecode_operations_are_captured_only_by_the_full_view() {
    use crate::model::{AnalysisStatus, AssetView, CapabilityKind};
    use crate::version::FUE5MainStreamObjectVersion;

    let mut builder = PackageBuilder::new(ue5::AUTOMATIC_VERSION, (5, 7));
    builder.package_flags = 0;
    builder.custom_versions = vec![
        (FCoreObjectVersion::GUID, FCoreObjectVersion::FProperties),
        (
            FFrameworkObjectVersion::GUID,
            FFrameworkObjectVersion::RemoveUField_Next,
        ),
        (
            FUE5MainStreamObjectVersion::GUID,
            FUE5MainStreamObjectVersion::SparseClassDataStructSerialization,
        ),
    ];
    let none = builder.name("None") as i32;
    let function_class = builder.script_class("/Script/CoreUObject", "Function");
    let function_name = builder.name("ReceiveTick");
    let script = [EX_Return, EX_Nothing, EX_EndOfScript];

    let mut payload = vec![0];
    push_raw_name(&mut payload, none);
    let property_end = payload.len() as u64;
    push_i32(&mut payload, 0); // UObject GUID
    push_i32(&mut payload, 0); // SuperStruct
    push_i32(&mut payload, 0); // Children count
    push_i32(&mut payload, 0); // ChildProperties count
    push_i32(&mut payload, script.len() as i32); // BytecodeBufferSize
    push_i32(&mut payload, script.len() as i32); // SerializedScriptSize
    payload.extend_from_slice(&script);
    push_u32(&mut payload, 0); // FunctionFlags
    push_i32(&mut payload, 0); // EventGraphFunction
    push_i32(&mut payload, 0); // EventGraphCallOffset
    builder.exports = vec![ExportSpec {
        class_index: function_class,
        outer_index: 0,
        object_name: function_name,
        payload,
        script_range: Some((0, property_end)),
    }];
    let bytes = builder.build();
    let package = Package::parse(&bytes).unwrap();

    let logic = crate::analysis::analyze_package(&package, &bytes, AssetView::Logic);
    let code = logic.exports[0]
        .script
        .as_ref()
        .and_then(|script| script.bytecode.as_ref())
        .expect("the logic view keeps the bytecode summary");
    assert!(code.operations.is_none());
    assert!(
        !logic
            .capabilities
            .iter()
            .any(|capability| capability.kind == CapabilityKind::BlueprintBytecodeOperations)
    );

    let full = crate::analysis::analyze_package(&package, &bytes, AssetView::Full);
    let code = full.exports[0]
        .script
        .as_ref()
        .and_then(|script| script.bytecode.as_ref())
        .expect("the full view keeps the bytecode summary");
    assert!(code.operations.is_some());
    assert!(full.capabilities.iter().any(|capability| {
        capability.kind == CapabilityKind::BlueprintBytecodeOperations
            && capability.status == AnalysisStatus::Complete
    }));
}
