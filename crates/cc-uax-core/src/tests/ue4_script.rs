//! A pre-4.25 class whose variables are `UProperty` exports: the field chain runs
//! through `UField::Next` (functions included) and feeds the package's reflection.

use super::common::*;
use crate::PackageView;
use crate::model::AssetView;
use crate::version::ue4;

const UE4: i32 = ue4::VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT - 5; // 504, a 4.12 package

fn push_object_block(builder: &mut PackageBuilder, out: &mut Vec<u8>) {
    let none = builder.name("None") as i32;
    push_raw_name(out, none);
    push_i32(out, 0); // object GUID flag
}

/// `UField::Next`, `ArrayDim`, `PropertyFlags` and `RepNotifyFunc`.
fn push_uproperty_block(builder: &mut PackageBuilder, out: &mut Vec<u8>, next: i32) {
    let none = builder.name("None") as i32;
    push_object_block(builder, out);
    push_i32(out, next);
    push_i32(out, 1);
    push_u64(out, 0x0000_0004);
    push_raw_name(out, none);
}

fn package_bytes() -> Vec<u8> {
    let mut builder = PackageBuilder::new_ue4(-6, UE4, (4, 12));
    let generated_class = builder.script_class("/Script/Engine", "BlueprintGeneratedClass");
    let function = builder.script_class("/Script/CoreUObject", "Function");
    let map_property = builder.script_class("/Script/CoreUObject", "MapProperty");
    let int_property = builder.script_class("/Script/CoreUObject", "IntProperty");
    let name_property = builder.script_class("/Script/CoreUObject", "NameProperty");
    let struct_property = builder.script_class("/Script/CoreUObject", "StructProperty");
    let linear_color = builder.script_class("/Script/CoreUObject", "LinearColor");

    // 1: the class. Children head: ColorMap (export 2).
    let mut class = Vec::new();
    push_object_block(&mut builder, &mut class);
    push_i32(&mut class, 0); // UField::Next
    push_i32(&mut class, 0); // SuperStruct
    push_i32(&mut class, 2); // Children: the head of the Next list
    push_i32(&mut class, 0); // BytecodeBufferSize
    push_i32(&mut class, 0); // SerializedScriptSize
    push_i32(&mut class, 0); // FuncMap count
    push_u32(&mut class, 0); // ClassFlags
    push_i32(&mut class, 0); // ClassWithin
    let none = builder.name("None") as i32;
    push_raw_name(&mut class, none); // ClassConfigName
    push_i32(&mut class, 0); // ClassGeneratedBy
    push_i32(&mut class, 0); // Interfaces count
    push_u32(&mut class, 0); // bDeprecatedForceScriptOrder
    push_raw_name(&mut class, none);
    push_u32(&mut class, 0); // bCooked
    push_i32(&mut class, 0); // ClassDefaultObject
    let class_name = builder.name("BP_Test_C");
    push_export(&mut builder, generated_class, 0, class_name, class);

    // 2: ColorMap -> 3 (a function) -> 4 (Count).
    let mut color_map = Vec::new();
    push_uproperty_block(&mut builder, &mut color_map, 3);
    push_i32(&mut color_map, 5); // KeyProp
    push_i32(&mut color_map, 6); // ValueProp
    let color_map_name = builder.name("ColorMap");
    push_export(&mut builder, map_property, 1, color_map_name, color_map);

    // 3: a function, which carries `Next` too.
    let mut function_block = Vec::new();
    push_object_block(&mut builder, &mut function_block);
    push_i32(&mut function_block, 4); // UField::Next
    push_i32(&mut function_block, 0); // SuperStruct
    push_i32(&mut function_block, 0); // Children
    push_i32(&mut function_block, 0);
    push_i32(&mut function_block, 0);
    push_u32(&mut function_block, 0); // FunctionFlags
    push_i32(&mut function_block, 0); // EventGraphFunction
    push_i32(&mut function_block, 0); // EventGraphCallOffset
    let function_name = builder.name("MyFunc");
    push_export(&mut builder, function, 1, function_name, function_block);

    // 4: Count.
    let mut count = Vec::new();
    push_uproperty_block(&mut builder, &mut count, 0);
    let count_name = builder.name("Count");
    push_export(&mut builder, int_property, 1, count_name, count);

    // 5 and 6: the key and value of ColorMap, owned by the map property.
    let mut key = Vec::new();
    push_uproperty_block(&mut builder, &mut key, 0);
    let key_name = builder.name("ColorMap_Key");
    push_export(&mut builder, name_property, 2, key_name, key);
    let mut value = Vec::new();
    push_uproperty_block(&mut builder, &mut value, 0);
    push_i32(&mut value, linear_color); // Struct
    let value_name = builder.name("ColorMap_Value");
    push_export(&mut builder, struct_property, 2, value_name, value);

    // 7: an instance whose legacy map tag names no key or value type (below
    // `VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT`).
    let map_type = builder.name("MapProperty") as i32;
    let color_map_tag = builder.name("ColorMap") as i32;
    let red = builder.name("Red") as i32;
    let mut payload = Vec::new();
    push_i32(&mut payload, 0); // NumToRemove
    push_i32(&mut payload, 1);
    push_raw_name(&mut payload, red);
    for channel in [1.0f32, 0.5, 0.25, 1.0] {
        push_f32(&mut payload, channel);
    }
    let mut instance = Vec::new();
    push_legacy_tag_header(&mut instance, color_map_tag, map_type, payload.len() as i32);
    push_legacy_tag_tail(&mut instance, 0);
    instance.extend_from_slice(&payload);
    push_object_block(&mut builder, &mut instance);
    // The object block wrote `None` after the tag; the tag loop needs it there.
    let instance_name = builder.name("Default__BP_Test_C");
    push_export(&mut builder, 1, 0, instance_name, instance);
    builder.build()
}

fn push_export(
    builder: &mut PackageBuilder,
    class_index: i32,
    outer_index: i32,
    object_name: usize,
    payload: Vec<u8>,
) {
    builder.exports.push(ExportSpec {
        class_index,
        outer_index,
        object_name,
        payload,
        script_range: None,
    });
}

#[test]
fn the_field_chain_lists_the_uproperty_exports_in_order_and_feeds_reflection() {
    let bytes = package_bytes();
    let analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);

    let class = analysis.exports[0].script.as_ref().expect("class block");
    let names: Vec<_> = class.properties.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["ColorMap", "Count"], "{:#?}", analysis.diagnostics);
    assert_eq!(class.children.len(), 3, "the chain includes the function");
    let color_map = &class.properties[0];
    assert_eq!(color_map.type_name, "MapProperty");
    let inner: Vec<_> = color_map
        .inner
        .iter()
        .map(|p| p.type_name.as_str())
        .collect();
    assert_eq!(inner, ["NameProperty", "StructProperty"]);
    assert_eq!(
        color_map.inner[1].type_object.as_deref(),
        Some("/Script/CoreUObject.LinearColor")
    );

    // The instance's map names no types; the class's property declares them.
    let instance = &analysis.exports[6];
    let value = &instance.properties[0].value;
    assert!(
        !value.is_opaque(),
        "{value:#?}\n{:#?}",
        analysis.diagnostics
    );
    assert!(
        analysis
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != "field_chain_broken"),
        "{:#?}",
        analysis.diagnostics
    );
}

#[test]
fn the_logic_view_lists_the_uproperty_exports_of_a_class() {
    let bytes = package_bytes();
    let analysis = PackageView::parse(&bytes)
        .unwrap()
        .analyze(AssetView::Logic);
    let class = analysis.exports[0].script.as_ref().expect("class block");
    let names: Vec<_> = class.properties.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["ColorMap", "Count"], "{:#?}", analysis.diagnostics);
}

#[test]
fn uproperty_declarations_require_a_positive_array_dimension() {
    let original = package_bytes();
    let package = crate::Package::parse(&original).unwrap();
    let dimension_offset = package.exports[3].serial_offset as usize + 16;
    for dimension in [i32::MIN, -1, 0, 1, 3] {
        let mut bytes = original.clone();
        put_i32(&mut bytes, dimension_offset, dimension);
        let analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
        if dimension <= 0 {
            assert_eq!(analysis.status, crate::AnalysisStatus::Partial);
            assert!(
                analysis.diagnostics.iter().any(|diagnostic| {
                    diagnostic.code == "uproperty_undecoded"
                        && diagnostic.message.contains("ArrayDim must be positive")
                }),
                "{:#?}",
                analysis.diagnostics
            );
        } else {
            let class = analysis.exports[0].script.as_ref().unwrap();
            assert_eq!(class.properties[1].array_dim, dimension);
        }
    }
}

#[test]
fn a_function_below_the_script_offset_decodes_the_same_bytecode_in_logic_and_full() {
    use crate::version::{FCoreObjectVersion, FFrameworkObjectVersion};
    let mut builder = PackageBuilder::new(1004, (5, 0));
    builder.custom_versions = vec![
        (FCoreObjectVersion::GUID, FCoreObjectVersion::FProperties),
        (
            FFrameworkObjectVersion::GUID,
            FFrameworkObjectVersion::RemoveUField_Next,
        ),
    ];
    let function = builder.script_class("/Script/CoreUObject", "Function");
    let mut payload = Vec::new();
    push_object_block(&mut builder, &mut payload);
    push_i32(&mut payload, 0); // SuperStruct
    push_i32(&mut payload, 0); // Children count
    push_i32(&mut payload, 0); // ChildProperties count
    push_i32(&mut payload, 1); // BytecodeBufferSize
    push_i32(&mut payload, 1); // SerializedScriptSize
    payload.push(crate::script::expr_token::EX_EndOfScript);
    push_u32(&mut payload, 0); // FunctionFlags
    push_i32(&mut payload, 0);
    push_i32(&mut payload, 0);
    let name = builder.name("MyFunc");
    push_export(&mut builder, function, 0, name, payload);
    let bytes = builder.build();

    let expressions = |view| {
        let analysis = PackageView::parse(&bytes).unwrap().analyze(view);
        analysis.exports[0]
            .script
            .as_ref()
            .and_then(|script| script.bytecode.as_ref())
            .unwrap_or_else(|| panic!("{view:?}: {:#?}", analysis.diagnostics))
            .expressions
    };
    assert_eq!(expressions(AssetView::Logic), 1);
    assert_eq!(expressions(AssetView::Full), 1);
}
