use super::super::common::*;
use crate::model::OpaqueReason;
use crate::name::NameMap;
use crate::pin::PinSerCtx;
use crate::property::{ParseCtx, PropertyParse, parse_properties, parse_properties_report};
use crate::reader::Reader;
use crate::version::SerializationPolicy;

fn push_test_struct_property(v: &mut Vec<u8>, property_idx: i32, struct_idx: i32, value: &[u8]) {
    push_raw_name(v, property_idx);
    push_raw_name(v, 1); // StructProperty
    push_i32(v, 1); // one type parameter
    push_raw_name(v, struct_idx);
    push_i32(v, 0);
    push_i32(v, value.len() as i32);
    v.push(0x08); // HasBinaryOrNativeSerialize
    v.extend_from_slice(value);
}

fn parse_test_native_struct(
    names: &NameMap,
    struct_idx: i32,
    none_idx: i32,
    value: &[u8],
    serialization: SerializationPolicy,
) -> PropertyParse {
    let data = build_struct_property(struct_idx, none_idx, value);
    let ctx = ParseCtx {
        names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization,
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&data);
    parse_properties_report(&mut reader, &ctx, data.len() as u64, "/test")
}

fn build_name_property_value(
    property_idx: i32,
    name_property_idx: i32,
    value_name_idx: i32,
    none_idx: i32,
) -> Vec<u8> {
    let mut value = Vec::new();
    push_raw_name(&mut value, property_idx);
    push_raw_name(&mut value, name_property_idx);
    push_i32(&mut value, 0); // type name inner param count
    push_i32(&mut value, 8); // RawName payload size
    value.push(0); // flags
    push_raw_name(&mut value, value_name_idx);
    push_raw_name(&mut value, none_idx);
    value
}

enum PcgTestKind {
    Transform,
    Float(f32),
    Vector([f64; 3]),
    Vector4([f64; 4]),
    Int32(i32),
    Int64(i64),
}

fn push_pcg_point_array_property(
    v: &mut Vec<u8>,
    kind: PcgTestKind,
    num_values: i32,
    allocated_count: i32,
) {
    push_i32(v, num_values);
    match kind {
        PcgTestKind::Transform => push_pcg_transform(v),
        PcgTestKind::Float(x) => push_f32(v, x),
        PcgTestKind::Vector(x) => push_pcg_vector(v, x),
        PcgTestKind::Vector4(x) => {
            for value in x {
                push_f64(v, value);
            }
        }
        PcgTestKind::Int32(x) => push_i32(v, x),
        PcgTestKind::Int64(x) => push_i64(v, x),
    }
    push_i32(v, allocated_count);
}

fn push_pcg_transform(v: &mut Vec<u8>) {
    for x in [0.0, 0.0, 0.0, 1.0] {
        push_f64(v, x);
    }
    push_pcg_vector(v, [1.0, 2.0, 3.0]);
    push_pcg_vector(v, [1.0, 1.0, 1.0]);
}

fn push_pcg_vector(v: &mut Vec<u8>, values: [f64; 3]) {
    for x in values {
        push_f64(v, x);
    }
}

fn parse_native_struct_at(
    names: &NameMap,
    struct_idx: i32,
    none_idx: i32,
    value: &[u8],
    file_version_ue5: i32,
) -> PropertyParse {
    // Below PROPERTY_TAG_COMPLETE_TYPE_NAME the tag is the legacy layout: type
    // name, size, array index, struct name + guid, HasPropertyGuid.
    let data = if file_version_ue5 >= crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME {
        build_struct_property(struct_idx, none_idx, value)
    } else {
        let mut d = Vec::new();
        push_legacy_tag_header(&mut d, 0, 1, value.len() as i32);
        push_raw_name(&mut d, struct_idx);
        push_guid(&mut d, 0, 0, 0, 0);
        push_legacy_tag_tail(&mut d, file_version_ue5);
        d.extend_from_slice(value);
        push_raw_name(&mut d, none_idx);
        d
    };
    let ctx = ParseCtx {
        names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&data);
    parse_properties_report(&mut reader, &ctx, data.len() as u64, "/test")
}

// The remaining `immutable` core math structs of NoExportTypes.h (5.0–5.8):
// the LWC-gated ones follow FVector's float/double switch at
// LARGE_WORLD_COORDINATES, the explicit-width ones are fixed. Missing arms sent
// every FPlane/FSphere/FIntRect value through the tagged fallback and reported
// it as an unparsed preview.
#[test]
fn remaining_immutable_math_structs_decode_at_both_lwc_widths() {
    let names = NameMap {
        names: vec![
            "Value".to_string(),          // 0
            "StructProperty".to_string(), // 1
            "None".to_string(),           // 2
            "Plane".to_string(),          // 3
            "Sphere".to_string(),         // 4
            "OrientedBox".to_string(),    // 5
            "IntRect".to_string(),        // 6
            "Int64Vector".to_string(),    // 7
            "PackedNormal".to_string(),   // 8
            "TwoVectors".to_string(),     // 9
        ],
    };
    let lwc = crate::version::ue5::LARGE_WORLD_COORDINATES;
    let coords = |values: &[f64], wide: bool| {
        let mut v = Vec::new();
        for value in values {
            if wide {
                push_f64(&mut v, *value);
            } else {
                push_f32(&mut v, *value as f32);
            }
        }
        v
    };
    for (version, wide) in [(lwc - 1, false), (lwc, true)] {
        let plane =
            parse_native_struct_at(&names, 3, 2, &coords(&[1.0, 2.0, 3.0, 4.0], wide), version);
        assert!(
            plane.diagnostics.is_empty(),
            "{version}: {:#?}",
            plane.diagnostics
        );
        assert_eq!(plane.entries[0].value["w"].as_f64(), Some(4.0), "{version}");

        let sphere =
            parse_native_struct_at(&names, 4, 2, &coords(&[1.0, 2.0, 3.0, 9.5], wide), version);
        assert!(sphere.diagnostics.is_empty(), "{version}");
        assert_eq!(
            sphere.entries[0].value["radius"].as_f64(),
            Some(9.5),
            "{version}"
        );

        let mut obb = Vec::new();
        for _ in 0..4 {
            obb.extend(coords(&[0.0, 1.0, 0.0], wide));
        }
        obb.extend(coords(&[2.0, 3.0, 4.0], wide));
        let obb = parse_native_struct_at(&names, 5, 2, &obb, version);
        assert!(
            obb.diagnostics.is_empty(),
            "{version}: {:#?}",
            obb.diagnostics
        );
        assert_eq!(
            obb.entries[0].value["extent_z"].as_f64(),
            Some(4.0),
            "{version}"
        );

        let two = parse_native_struct_at(
            &names,
            9,
            2,
            &coords(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], wide),
            version,
        );
        assert!(two.diagnostics.is_empty(), "{version}");
        assert_eq!(
            two.entries[0].value["v2"]["z"].as_f64(),
            Some(6.0),
            "{version}"
        );
    }
    // Reading the narrow form with the wide layout must not pass as decoded.
    let short = parse_native_struct_at(&names, 3, 2, &coords(&[1.0, 2.0, 3.0, 4.0], false), lwc);
    assert!(!short.diagnostics.is_empty());

    let mut rect = Vec::new();
    for value in [1i32, 2, 30, 40] {
        push_i32(&mut rect, value);
    }
    let rect = parse_native_struct_at(&names, 6, 2, &rect, lwc);
    assert!(rect.diagnostics.is_empty(), "{:#?}", rect.diagnostics);
    assert_eq!(rect.entries[0].value["max"]["y"].as_i64(), Some(40));

    let mut vec64 = Vec::new();
    for value in [1i64 << 40, 2, 3] {
        push_i64(&mut vec64, value);
    }
    let vec64 = parse_native_struct_at(&names, 7, 2, &vec64, lwc);
    assert!(vec64.diagnostics.is_empty());
    assert_eq!(vec64.entries[0].value["x"].as_i64(), Some(1 << 40));

    let packed = parse_native_struct_at(&names, 8, 2, &[1, 2, 3, 255], lwc);
    assert!(packed.diagnostics.is_empty());
    assert_eq!(packed.entries[0].value["w"].as_u64(), Some(255));
}

// `FUtf8String`/`FAnsiString` properties (UE5.5+) serialize a byte count that is
// never negative (String.cpp.inl, non-TCHAR `operator<<`), unlike `FString`
// whose negative count means UTF-16.
#[test]
fn utf8_and_ansi_string_properties_decode_and_reject_negative_lengths() {
    let names = NameMap {
        names: vec![
            "Label".to_string(),           // 0
            "Utf8StrProperty".to_string(), // 1
            "None".to_string(),            // 2
            "AnsiStrProperty".to_string(), // 3
        ],
    };
    let build = |type_idx: i32, len: i32, bytes: &[u8]| {
        let mut d = Vec::new();
        push_raw_name(&mut d, 0);
        push_raw_name(&mut d, type_idx);
        push_i32(&mut d, 0);
        push_i32(&mut d, 4 + bytes.len() as i32);
        d.push(0);
        push_i32(&mut d, len);
        d.extend_from_slice(bytes);
        push_raw_name(&mut d, 2);
        d
    };
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::AUTOMATIC_VERSION,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    for type_idx in [1, 3] {
        let d = build(type_idx, 3, b"hi\0");
        let mut reader = Reader::new(&d);
        let parsed = parse_properties_report(&mut reader, &ctx, d.len() as u64, "/test");
        assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
        assert_eq!(parsed.entries[0].value.as_str(), Some("hi"));
    }
    // A negative count is UTF-16 for FString; for a narrow string it is corrupt.
    let d = build(1, -3, &[b'h', 0, b'i', 0, 0, 0]);
    let mut reader = Reader::new(&d);
    let parsed = parse_properties_report(&mut reader, &ctx, d.len() as u64, "/test");
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "property_value_fallback"),
        "{:#?}",
        parsed.diagnostics
    );
}

#[test]
fn native_struct_array_falls_back_to_hex() {
    let names = NameMap {
        names: vec![
            "NativeArray".to_string(),
            "ArrayProperty".to_string(),
            "StructProperty".to_string(),
            "UnknownNative".to_string(),
            "None".to_string(),
        ],
    };

    let mut d = Vec::new();
    push_raw_name(&mut d, 0); // NativeArray
    push_raw_name(&mut d, 1); // ArrayProperty
    push_i32(&mut d, 1);
    push_raw_name(&mut d, 2); // StructProperty
    push_i32(&mut d, 1);
    push_raw_name(&mut d, 3); // UnknownNative
    push_i32(&mut d, 0);
    push_i32(&mut d, 8); // count + one opaque 4-byte element
    d.push(0x08); // binary/native value
    push_i32(&mut d, 1); // array count
    d.extend_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd]);
    push_raw_name(&mut d, 4); // None

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let opaque = entries[0].value.as_opaque().expect("the value falls back");
    // The tag's native flag proves `UnknownNative` has its own serializer.
    assert_eq!(opaque.reason, OpaqueReason::NativeSerializerUndecoded);
    assert_eq!(opaque.type_name.as_deref(), Some("UnknownNative"));
    assert_eq!(opaque.byte_range.preview, "01000000aabbccdd");
    assert_eq!(opaque.byte_range.size, 8);
}

#[test]
fn native_struct_box_decodes() {
    let names = NameMap {
        names: vec![
            "MyBox".to_string(),
            "StructProperty".to_string(),
            "Box".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    for x in [1.0, 2.0, 3.0, 4.0, 5.0, 6.0] {
        push_f64(&mut value, x);
    }
    value.push(1); // is_valid
    assert_eq!(value.len(), 49);
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["is_valid"].as_bool(), Some(true));
    assert_eq!(entries[0].value["min"]["x"].as_f64(), Some(1.0));
    assert_eq!(entries[0].value["max"]["z"].as_f64(), Some(6.0));
}

#[test]
fn native_vector_uses_f32_below_large_world_coordinates() {
    let names = NameMap {
        names: vec![
            "Location".to_string(),
            "StructProperty".to_string(),
            "Vector".to_string(),
            "None".to_string(),
        ],
    };
    let fv = crate::version::ue5::LARGE_WORLD_COORDINATES - 1;
    let mut d = Vec::new();
    push_legacy_tag_header(&mut d, 0, 1, 12);
    push_raw_name(&mut d, 2);
    d.extend_from_slice(&[0u8; 16]);
    push_legacy_tag_tail(&mut d, fv);
    push_f32(&mut d, 1.0);
    push_f32(&mut d, 2.0);
    push_f32(&mut d, 3.0);
    push_raw_name(&mut d, 3);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: fv,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&d);
    let entries = parse_properties(&mut reader, &ctx, d.len() as u64);
    assert_eq!(reader.pos(), d.len() as u64);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["x"].as_f64(), Some(1.0));
    assert_eq!(entries[0].value["y"].as_f64(), Some(2.0));
    assert_eq!(entries[0].value["z"].as_f64(), Some(3.0));
}

#[test]
fn native_vector_uses_f64_at_large_world_coordinates() {
    let names = NameMap {
        names: vec![
            "Location".to_string(),
            "StructProperty".to_string(),
            "Vector".to_string(),
            "None".to_string(),
        ],
    };
    let fv = crate::version::ue5::LARGE_WORLD_COORDINATES;
    let mut d = Vec::new();
    push_legacy_tag_header(&mut d, 0, 1, 24);
    push_raw_name(&mut d, 2);
    d.extend_from_slice(&[0u8; 16]);
    push_legacy_tag_tail(&mut d, fv);
    push_f64(&mut d, 1.0);
    push_f64(&mut d, 2.0);
    push_f64(&mut d, 3.0);
    push_raw_name(&mut d, 3);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: fv,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&d);
    let entries = parse_properties(&mut reader, &ctx, d.len() as u64);
    assert_eq!(reader.pos(), d.len() as u64);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["x"].as_f64(), Some(1.0));
    assert_eq!(entries[0].value["z"].as_f64(), Some(3.0));
}

#[test]
fn native_struct_box2f_decodes() {
    let names = NameMap {
        names: vec![
            "MyBox".to_string(),
            "StructProperty".to_string(),
            "Box2f".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    for x in [1.0f32, 2.0, 3.0, 4.0] {
        push_f32(&mut value, x);
    }
    value.push(1); // bIsValid (single uint8)
    assert_eq!(value.len(), 17);
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["min"]["x"].as_f64(), Some(1.0));
    assert_eq!(entries[0].value["max"]["y"].as_f64(), Some(4.0));
    assert_eq!(entries[0].value["is_valid"].as_bool(), Some(true));
}

// Wrap raw FText `value` bytes as a single TextProperty, parse it, return the value.

#[test]
fn native_struct_gameplay_tag_container_decodes() {
    let names = NameMap {
        names: vec![
            "Tags".to_string(),
            "StructProperty".to_string(),
            "GameplayTagContainer".to_string(),
            "Ability.Attack".to_string(),
            "Ability.Dash".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, 2); // tag count
    push_raw_name(&mut value, 3); // Ability.Attack
    push_raw_name(&mut value, 4); // Ability.Dash
    assert_eq!(value.len(), 4 + 2 * 8);
    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let tags = entries[0].value["tags"].as_array().unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0].as_str(), Some("Ability.Attack"));
    assert_eq!(tags[1].as_str(), Some("Ability.Dash"));
}

#[test]
fn native_struct_vector4f_decodes() {
    let names = NameMap {
        names: vec![
            "V".to_string(),
            "StructProperty".to_string(),
            "Vector4f".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    for x in [1.0f32, 2.0, 3.0, 4.0] {
        push_f32(&mut value, x);
    }
    assert_eq!(value.len(), 16);
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["x"].as_f64(), Some(1.0));
    assert_eq!(entries[0].value["w"].as_f64(), Some(4.0));
}

#[test]
fn native_struct_skeletal_mesh_sampling_lod_built_data_decodes() {
    let names = NameMap {
        names: vec![
            "Sampler".to_string(),
            "StructProperty".to_string(),
            "SkeletalMeshSamplingLODBuiltData".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, 1); // Prob count
    push_f32(&mut value, 0.25);
    push_i32(&mut value, 1); // Alias count
    push_i32(&mut value, 7);
    push_f32(&mut value, 2.5); // TotalWeight
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let sampler = &entries[0].value["area_weighted_triangle_sampler"];
    assert_eq!(sampler["prob"][0].as_f64(), Some(0.25));
    assert_eq!(sampler["alias"][0].as_i64(), Some(7));
    assert_eq!(sampler["total_weight"].as_f64(), Some(2.5));
    assert!(!entries[0].value.is_opaque());
}

#[test]
fn native_struct_niagara_variable_decodes() {
    let names = NameMap {
        names: vec![
            "Var".to_string(),             // 0 property name
            "StructProperty".to_string(),  // 1
            "NiagaraVariable".to_string(), // 2 struct name
            "Particles.Color".to_string(), // 3 FName Name
            "None".to_string(),            // 4 terminator
            "Flags".to_string(),           // 5 typedef property
            "IntProperty".to_string(),     // 6
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // Name = Particles.Color
    // FNiagaraTypeDefinition tagged properties: IntProperty Flags = 1, then None.
    push_raw_name(&mut value, 5); // Flags
    push_raw_name(&mut value, 6); // IntProperty
    push_i32(&mut value, 0); // type name inner param count
    push_i32(&mut value, 4); // size
    value.push(0); // flags
    push_i32(&mut value, 1); // value
    push_raw_name(&mut value, 4); // None (ends type definition)
    push_i32(&mut value, 0); // VarData count = 0
    let d = build_struct_property(2, 4, &value);

    // Niagara version below the gate must fall back to hex.
    let mut ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            niagara_version: 0,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);
    assert!(entries[0].value.is_opaque());

    // Modern Niagara version decodes Name + type definition + empty VarData.
    ctx.serialization.niagara_version = 64;
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);
    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["name"].as_str(), Some("Particles.Color"));
    assert_eq!(v["type"]["@struct"].as_str(), Some("NiagaraTypeDefinition"));
    let tprops = v["type"]["properties"].as_array().unwrap();
    assert_eq!(tprops.len(), 1);
    assert_eq!(tprops[0]["name"].as_str(), Some("Flags"));
    assert_eq!(tprops[0]["value"].as_i64(), Some(1));
    assert_eq!(v["data_size"].as_i64(), Some(0));
}

#[test]
fn native_struct_niagara_gpu_param_info_decodes() {
    let names = NameMap {
        names: vec![
            "GPU".to_string(),
            "StructProperty".to_string(),
            "NiagaraDataInterfaceGPUParamInfo".to_string(),
            "GetData".to_string(),
            "Key".to_string(),
            "Value".to_string(),
            "InputVar".to_string(),
            "OutputVar".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_fstring(&mut value, "DI_Spline");
    push_fstring(&mut value, "NiagaraDataInterfaceSpline");
    push_i32(&mut value, 1); // GeneratedFunctions count
    push_raw_name(&mut value, 3); // DefinitionName
    push_fstring(&mut value, "DI_Spline_GetData"); // InstanceName
    push_i32(&mut value, 1); // Specifiers count
    push_raw_name(&mut value, 4); // Key
    push_raw_name(&mut value, 5); // Value
    push_i32(&mut value, 1); // VariadicInputs count
    push_raw_name(&mut value, 6); // InputVar
    push_i32(&mut value, -2); // UnderlyingType import
    push_i32(&mut value, 1); // VariadicOutputs count
    push_raw_name(&mut value, 7); // OutputVar
    push_i32(&mut value, 0); // null UnderlyingType
    push_u16(&mut value, 3); // MiscUsageBitMask
    let d = build_struct_property(2, 8, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "idx": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            niagara_version:
                crate::version::FNiagaraCustomVersion::SerializeUsageBitMaskToGPUFunctionInfo,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert!(!entries[0].value.is_opaque());
    let v = &entries[0].value;
    assert_eq!(v["data_interface_hlsl_symbol"].as_str(), Some("DI_Spline"));
    assert_eq!(
        v["di_class_name"].as_str(),
        Some("NiagaraDataInterfaceSpline")
    );
    let f = &v["generated_functions"][0];
    assert_eq!(f["definition_name"].as_str(), Some("GetData"));
    assert_eq!(f["specifiers"][0]["key"].as_str(), Some("Key"));
    assert_eq!(
        f["variadic_inputs"][0]["underlying_type"]["idx"].as_i64(),
        Some(-2)
    );
    assert_eq!(f["misc_usage_bitmask"].as_u64(), Some(3));
}

#[test]
fn native_struct_spline_empty_decodes() {
    let names = NameMap {
        names: vec![
            "Spl".to_string(),
            "StructProperty".to_string(),
            "Spline".to_string(),
            "None".to_string(),
        ],
    };
    let value = vec![0u8]; // int8 implementation tag = 0 (empty spline)
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["implementation"].as_str(), Some("empty"));
}

#[test]
fn native_struct_gameplay_effect_version_decodes() {
    let names = NameMap {
        names: vec![
            "Ver".to_string(),
            "StructProperty".to_string(),
            "GameplayEffectVersion".to_string(),
            "None".to_string(),
        ],
    };
    let value = vec![2u8]; // EGameplayEffectVersion::AbilitiesComponent53
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["current_version"].as_u64(), Some(2));
    assert_eq!(
        entries[0].value["name"].as_str(),
        Some("AbilitiesComponent53")
    );
}

#[test]
fn native_struct_rich_curve_key_array_keeps_stride() {
    let names = NameMap {
        names: vec![
            "Keys".to_string(),
            "ArrayProperty".to_string(),
            "StructProperty".to_string(),
            "RichCurveKey".to_string(),
            "None".to_string(),
        ],
    };
    fn push_key(v: &mut Vec<u8>, interp: u8, time: f32, value: f32) {
        v.push(interp); // interp mode
        v.push(0); // tangent mode
        v.push(0); // tangent weight mode
        push_f32(v, time);
        push_f32(v, value);
        push_f32(v, 0.0); // arrive tangent
        push_f32(v, 0.0); // arrive tangent weight
        push_f32(v, 0.0); // leave tangent
        push_f32(v, 0.0); // leave tangent weight
    }
    let mut value = Vec::new();
    push_i32(&mut value, 2); // array count
    push_key(&mut value, 2, 0.0, 10.0);
    push_key(&mut value, 3, 1.0, 20.0);
    assert_eq!(value.len(), 4 + 2 * 27);

    let mut d = Vec::new();
    push_raw_name(&mut d, 0); // Keys
    push_raw_name(&mut d, 1); // ArrayProperty
    push_i32(&mut d, 1); // one param
    push_raw_name(&mut d, 2); // StructProperty
    push_i32(&mut d, 1); // one param
    push_raw_name(&mut d, 3); // RichCurveKey
    push_i32(&mut d, 0);
    push_i32(&mut d, value.len() as i32);
    d.push(0x08);
    d.extend_from_slice(&value);
    push_raw_name(&mut d, 4); // None

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let arr = entries[0].value.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["interp_mode"].as_u64(), Some(2));
    assert_eq!(arr[0]["value"].as_f64(), Some(10.0));
    assert_eq!(arr[1]["interp_mode"].as_u64(), Some(3));
    assert_eq!(arr[1]["value"].as_f64(), Some(20.0));
    assert_eq!(arr[1]["time"].as_f64(), Some(1.0));
}

#[test]
fn material_scalar_input_resolves_expression() {
    let names = NameMap {
        names: vec![
            "Input".to_string(),
            "StructProperty".to_string(),
            "ScalarMaterialInput".to_string(),
            "R".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, -5); // expression object index
    push_i32(&mut value, 1); // output index
    push_raw_name(&mut value, 3); // input name "R"
    for m in [1, 1, 0, 0, 0] {
        push_i32(&mut value, m); // mask, maskR..maskA
    }
    push_i32(&mut value, 1); // use constant (bool32)
    push_f32(&mut value, 0.5); // constant
    assert_eq!(value.len(), 44);
    let d = build_struct_property(2, 4, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            core_object_version: crate::version::FCoreObjectVersion::MaterialInputNativeSerialize,
            framework_object_version: crate::version::FFrameworkObjectVersion::PinsStoreFName,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["expression"]["index"].as_i64(), Some(-5));
    assert_eq!(v["input_name"].as_str(), Some("R"));
    assert_eq!(v["output_index"].as_i64(), Some(1));
    assert_eq!(v["use_constant"].as_bool(), Some(true));
    assert_eq!(v["constant"].as_f64(), Some(0.5));
    assert_eq!(v["mask"].as_array().unwrap().len(), 5);
}

#[test]
fn material_color_input_uses_packed_color_before_linear_color_version() {
    let names = NameMap {
        names: vec![
            "EmissiveColor".to_string(),
            "StructProperty".to_string(),
            "ColorMaterialInput".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, -5); // expression object index
    push_i32(&mut value, 0); // output index
    push_raw_name(&mut value, 3); // input name "None"
    for m in [0, 0, 0, 0, 0] {
        push_i32(&mut value, m);
    }
    push_i32(&mut value, 1); // use constant
    push_u32(&mut value, 0xAABBCCDD); // legacy FColor payload
    assert_eq!(value.len(), 44);
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            fortnite_main_version: 76,
            core_object_version: crate::version::FCoreObjectVersion::MaterialInputNativeSerialize,
            framework_object_version: crate::version::FFrameworkObjectVersion::PinsStoreFName,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["expression"]["index"].as_i64(), Some(-5));
    assert_eq!(v["use_constant"].as_bool(), Some(true));
    assert_eq!(v["constant"]["packed_bgra"].as_u64(), Some(0xAABBCCDD));
    assert!(!v.is_opaque());
}

#[test]
fn material_color_input_uses_linear_color_at_or_past_version() {
    // From FFortniteMainBranchObjectVersion::MaterialInputUsesLinearColor (171) the
    // FColorMaterialInput constant is serialized as FLinearColor (4 x f32) rather than a
    // packed FColor (u32).
    let names = NameMap {
        names: vec![
            "EmissiveColor".to_string(),
            "StructProperty".to_string(),
            "ColorMaterialInput".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, -5); // expression object index
    push_i32(&mut value, 0); // output index
    push_raw_name(&mut value, 3); // input name "None"
    for m in [0, 0, 0, 0, 0] {
        push_i32(&mut value, m);
    }
    push_i32(&mut value, 1); // use constant
    push_f32(&mut value, 0.25); // r
    push_f32(&mut value, 0.5); // g
    push_f32(&mut value, 0.75); // b
    push_f32(&mut value, 1.0); // a
    let d = build_struct_property(2, 3, &value);

    for version in [171, 180] {
        let ctx = ParseCtx {
            names: &names,
            resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
            pins: PinSerCtx::default(),
            soft_object_paths: &[],
            soft_object_paths_unavailable: false,
            serialization: crate::version::SerializationPolicy {
                fortnite_main_version: version,
                core_object_version:
                    crate::version::FCoreObjectVersion::MaterialInputNativeSerialize,
                framework_object_version: crate::version::FFrameworkObjectVersion::PinsStoreFName,
                ..Default::default()
            },
            file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            nested_diagnostics: Default::default(),
            nesting_depth: Default::default(),
        };
        let mut r = Reader::new(&d);
        let entries = parse_properties(&mut r, &ctx, d.len() as u64);

        assert_eq!(
            r.pos(),
            d.len() as u64,
            "version {version} must consume exactly"
        );
        let v = &entries[0].value;
        assert_eq!(v["constant"]["r"].as_f64(), Some(0.25));
        assert_eq!(v["constant"]["g"].as_f64(), Some(0.5));
        assert_eq!(v["constant"]["b"].as_f64(), Some(0.75));
        assert_eq!(v["constant"]["a"].as_f64(), Some(1.0));
    }
}

#[test]
fn native_struct_per_platform_float_decodes() {
    let names = NameMap {
        names: vec![
            "Scale".to_string(),
            "StructProperty".to_string(),
            "PerPlatformFloat".to_string(),
            "Mobile".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, 0); // bCooked = false
    push_f32(&mut value, 1.0); // default
    push_i32(&mut value, 1); // map count
    push_raw_name(&mut value, 3); // "Mobile"
    push_f32(&mut value, 0.5); // override value
    let d = build_struct_property(2, 4, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["default"].as_f64(), Some(1.0));
    let pp = v["per_platform"].as_array().unwrap();
    assert_eq!(pp.len(), 1);
    assert_eq!(pp[0]["platform"].as_str(), Some("Mobile"));
    assert_eq!(pp[0]["value"].as_f64(), Some(0.5));
}

#[test]
fn native_struct_per_platform_frame_rate_decodes() {
    let names = NameMap {
        names: vec![
            "Rate".to_string(),                 // 0 property name
            "StructProperty".to_string(),       // 1
            "PerPlatformFrameRate".to_string(), // 2 struct
            "Mobile".to_string(),               // 3 platform
            "None".to_string(),                 // 4
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, 0); // bCooked = false
    push_i32(&mut value, 30); // default numerator
    push_i32(&mut value, 1); // default denominator
    push_i32(&mut value, 1); // map count
    push_raw_name(&mut value, 3); // "Mobile"
    push_i32(&mut value, 60); // override numerator
    push_i32(&mut value, 1); // override denominator
    let d = build_struct_property(2, 4, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["default"]["numerator"].as_i64(), Some(30));
    assert_eq!(v["default"]["denominator"].as_i64(), Some(1));
    let pp = v["per_platform"].as_array().unwrap();
    assert_eq!(pp.len(), 1);
    assert_eq!(pp[0]["platform"].as_str(), Some("Mobile"));
    assert_eq!(pp[0]["value"]["numerator"].as_i64(), Some(60));
    assert_eq!(pp[0]["value"]["denominator"].as_i64(), Some(1));
}

#[test]
fn native_struct_movie_scene_frame_range_decodes() {
    let names = NameMap {
        names: vec![
            "Range".to_string(),
            "StructProperty".to_string(),
            "MovieSceneFrameRange".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    value.push(1); // lower bound type (inclusive)
    push_i32(&mut value, 10);
    value.push(2); // upper bound type (exclusive)
    push_i32(&mut value, 100);
    assert_eq!(value.len(), 10);
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["lower_bound"].as_i64(), Some(10));
    assert_eq!(v["upper_bound"].as_i64(), Some(100));
    assert_eq!(v["lower_bound_type"].as_u64(), Some(1));
    assert_eq!(v["upper_bound_type"].as_u64(), Some(2));
}

#[test]
fn native_struct_movie_scene_float_channel_decodes() {
    let names = NameMap {
        names: vec![
            "Channel".to_string(),
            "StructProperty".to_string(),
            "MovieSceneFloatChannel".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    value.push(4); // pre-infinity extrap
    value.push(4); // post-infinity extrap
    push_i32(&mut value, 4); // times element size
    push_i32(&mut value, 1); // times count
    push_i32(&mut value, 7); // frame number
    push_i32(&mut value, 28); // values element size
    push_i32(&mut value, 1); // values count
    // one 28-byte FMovieSceneFloatValue
    push_f32(&mut value, 1.5); // value (offset 0)
    push_f32(&mut value, 0.0); // arrive tangent
    push_f32(&mut value, 0.0); // leave tangent
    push_f32(&mut value, 0.0); // arrive tangent weight
    push_f32(&mut value, 0.0); // leave tangent weight
    value.push(0); // tangent weight mode (offset 20)
    value.extend_from_slice(&[0, 0, 0]); // tangent padding
    value.push(2); // interp mode (offset 24)
    value.push(1); // tangent mode (offset 25)
    value.push(0); // padding byte
    value.push(0); // unserialized padding
    push_f32(&mut value, 9.0); // default value
    push_i32(&mut value, 0); // has default value (false)
    push_i32(&mut value, 30); // tick numerator
    push_i32(&mut value, 1); // tick denominator
    push_i32(&mut value, 0); // show curve (false)
    assert_eq!(value.len(), 70);
    let d = build_struct_property(2, 3, &value);

    // bShowCurve is gated on FFortniteMainBranchObjectVersion >= 53.
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            fortnite_main_version: 53,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["times"].as_array().unwrap()[0].as_i64(), Some(7));
    let vals = v["values"].as_array().unwrap();
    assert_eq!(vals.len(), 1);
    assert_eq!(vals[0]["value"].as_f64(), Some(1.5));
    assert_eq!(vals[0]["interp_mode"].as_u64(), Some(2));
    assert_eq!(vals[0]["tangent_mode"].as_u64(), Some(1));
    assert_eq!(v["default_value"].as_f64(), Some(9.0));
    assert_eq!(v["tick_resolution"]["numerator"].as_i64(), Some(30));
    assert_eq!(v["show_curve"].as_bool(), Some(false));
}

#[test]
fn native_struct_movie_scene_float_channel_show_curve_version_gate() {
    // bShowCurve is present only when FFortniteMainBranchObjectVersion >= 53. At 52, or
    // with the GUID missing (-1), the trailing bool32 is absent and must not be read.
    let names = NameMap {
        names: vec![
            "Channel".to_string(),
            "StructProperty".to_string(),
            "MovieSceneFloatChannel".to_string(),
            "None".to_string(),
        ],
    };
    // (fortnite_main_version, show_curve bytes present, expected decoded show_curve)
    for (version, with_show_curve, expected) in [
        (52, false, None),      // threshold - 1
        (-1, false, None),      // missing GUID -> legacy layout
        (53, true, Some(true)), // threshold, present and true
    ] {
        let mut value = Vec::new();
        value.push(4); // pre-infinity extrap
        value.push(4); // post-infinity extrap
        push_i32(&mut value, 4); // times element size
        push_i32(&mut value, 1); // times count
        push_i32(&mut value, 7); // frame number
        push_i32(&mut value, 28); // values element size
        push_i32(&mut value, 1); // values count
        push_f32(&mut value, 1.5);
        push_f32(&mut value, 0.0);
        push_f32(&mut value, 0.0);
        push_f32(&mut value, 0.0);
        push_f32(&mut value, 0.0);
        value.push(0); // tangent weight mode
        value.extend_from_slice(&[0, 0, 0]); // tangent padding
        value.push(2); // interp mode
        value.push(1); // tangent mode
        value.push(0); // padding
        value.push(0); // unserialized padding
        push_f32(&mut value, 9.0); // default value
        push_i32(&mut value, 0); // has default value
        push_i32(&mut value, 30); // tick numerator
        push_i32(&mut value, 1); // tick denominator
        if with_show_curve {
            push_i32(&mut value, 1); // show_curve = true
        }
        let d = build_struct_property(2, 3, &value);
        let ctx = ParseCtx {
            names: &names,
            resolve_object: &|_idx: i32| crate::DecodedValue::Null,
            pins: PinSerCtx::default(),
            soft_object_paths: &[],
            soft_object_paths_unavailable: false,
            serialization: crate::version::SerializationPolicy {
                fortnite_main_version: version,
                ..Default::default()
            },
            file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            nested_diagnostics: Default::default(),
            nesting_depth: Default::default(),
        };
        let mut r = Reader::new(&d);
        let entries = parse_properties(&mut r, &ctx, d.len() as u64);

        assert_eq!(
            r.pos(),
            d.len() as u64,
            "version {version} must consume its bytes exactly"
        );
        let v = &entries[0].value;
        assert_eq!(
            v.get("show_curve").and_then(|s| s.as_bool()),
            expected,
            "version {version}"
        );
    }
}

#[test]
fn native_struct_instanced_struct_decodes() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "InstancedStruct".to_string(),
            "Inner".to_string(),
            "IntProperty".to_string(),
            "None".to_string(),
        ],
    };
    // Inner struct tagged properties: one IntProperty "Inner" = 99, then None.
    let mut inner = Vec::new();
    push_raw_name(&mut inner, 3); // Inner
    push_raw_name(&mut inner, 4); // IntProperty
    push_i32(&mut inner, 0); // type name inner param count
    push_i32(&mut inner, 4); // size
    inner.push(0); // flags
    push_i32(&mut inner, 99);
    push_raw_name(&mut inner, 5); // None

    let mut value = Vec::new();
    push_i32(&mut value, -7); // script struct object index
    push_i32(&mut value, inner.len() as i32); // serial size
    value.extend_from_slice(&inner);
    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            instanced_struct_version:
                crate::version::FInstancedStructCustomVersion::CustomVersionAdded,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["script_struct"]["index"].as_i64(), Some(-7));
    let props = v["properties"].as_array().unwrap();
    assert_eq!(props.len(), 1);
    assert_eq!(props[0]["name"].as_str(), Some("Inner"));
    assert_eq!(props[0]["value"].as_i64(), Some(99));
}

#[test]
fn native_struct_instanced_property_bag_decodes() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),                 // 0
            "StructProperty".to_string(),       // 1
            "InstancedPropertyBag".to_string(), // 2
            "Temperature".to_string(),          // 3
            "FloatProperty".to_string(),        // 4
            "None".to_string(),                 // 5
        ],
    };

    // Tagged-property data: one FloatProperty "Temperature" = 42.0, then None.
    let mut data = Vec::new();
    push_raw_name(&mut data, 3); // Temperature
    push_raw_name(&mut data, 4); // FloatProperty
    push_i32(&mut data, 0); // type name inner param count
    push_i32(&mut data, 4); // value size
    data.push(0); // flags
    push_f32(&mut data, 42.0);
    push_raw_name(&mut data, 5); // None

    // FInstancedPropertyBag body: bHasData, one property desc, serial size, data.
    let mut value = Vec::new();
    push_i32(&mut value, 1); // bHasData (bool32) = true
    push_i32(&mut value, 1); // desc count
    push_i32(&mut value, 0); // ValueTypeObject (null)
    value.extend_from_slice(&[0u8; 16]); // ID (FGuid)
    push_raw_name(&mut value, 3); // Name = Temperature
    value.push(8); // ValueType byte
    value.push(0); // ContainerTypes: NumContainers = 0
    push_i32(&mut value, 0); // bHasMetaData (bool32) = false
    push_i32(&mut value, data.len() as i32); // SerialSize
    value.extend_from_slice(&data);

    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            property_bag_version: crate::version::FPropertyBagCustomVersion::MetaClass,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["has_data"].as_bool(), Some(true));
    let descs = v["property_descs"].as_array().unwrap();
    assert_eq!(descs.len(), 1);
    assert_eq!(descs[0]["name"].as_str(), Some("Temperature"));
    let props = v["properties"].as_array().unwrap();
    assert_eq!(props.len(), 1);
    assert_eq!(props[0]["name"].as_str(), Some("Temperature"));
    assert_eq!(props[0]["value"].as_f64(), Some(42.0));
    // A validated body is decoded structurally rather than kept as opaque bytes.
    assert!(v.get("serialized_data").is_none());
}

#[test]
fn native_struct_instanced_property_bag_bad_size_falls_back_to_opaque() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "InstancedPropertyBag".to_string(),
            "Temperature".to_string(),
            "None".to_string(),
        ],
    };
    // Declare a serial size that does not match the remaining window; the decoder
    // must self-check and fall back to an opaque preview instead of misreporting.
    let mut value = Vec::new();
    push_i32(&mut value, 1); // bHasData
    push_i32(&mut value, 1); // desc count
    push_i32(&mut value, 0); // ValueTypeObject
    value.extend_from_slice(&[0u8; 16]); // ID
    push_raw_name(&mut value, 3); // Name
    value.push(8); // ValueType
    value.push(0); // NumContainers
    push_i32(&mut value, 0); // bHasMetaData
    push_i32(&mut value, 999); // SerialSize (wrong)
    value.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);

    let d = build_struct_property(2, 4, &value);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            property_bag_version: crate::version::FPropertyBagCustomVersion::MetaClass,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["has_data"].as_bool(), Some(true));
    let serialized = v["serialized_data"].as_opaque().expect("bag stays opaque");
    assert_eq!(serialized.reason, OpaqueReason::RegistryDependentPayload);
    assert_eq!(
        serialized.type_name.as_deref(),
        Some("InstancedPropertyBag")
    );
    assert_eq!(
        serialized.byte_range.end - serialized.byte_range.start,
        serialized.byte_range.size
    );
    assert!(v.get("property_descs").is_none());
}

/// Builds an `FInstancedPropertyBag` body with a single float desc for the given
/// custom version, appending the UE5.8 PropertyFlags/KeyType fields when needed.
fn property_bag_value(version: i32) -> Vec<u8> {
    let mut data = Vec::new();
    push_raw_name(&mut data, 3); // Temperature
    push_raw_name(&mut data, 4); // FloatProperty
    push_i32(&mut data, 0);
    push_i32(&mut data, 4);
    data.push(0);
    push_f32(&mut data, 42.0);
    push_raw_name(&mut data, 5); // None

    let mut value = Vec::new();
    push_i32(&mut value, 1); // bHasData
    push_i32(&mut value, 1); // desc count
    push_i32(&mut value, 0); // ValueTypeObject (null)
    value.extend_from_slice(&[0u8; 16]); // ID
    push_raw_name(&mut value, 3); // Name = Temperature
    value.push(8); // ValueType
    value.push(0); // NumContainers = 0
    push_i32(&mut value, 0); // bHasMetaData = false
    if version >= crate::version::FPropertyBagCustomVersion::PropertyFlags {
        value.extend_from_slice(&4u64.to_le_bytes()); // PropertyFlags = CPF_Edit
    }
    if version >= crate::version::FPropertyBagCustomVersion::KeyTypes {
        value.push(3); // KeyType
        push_i32(&mut value, 0); // KeyTypeObject (null)
    }
    push_i32(&mut value, data.len() as i32); // SerialSize
    value.extend_from_slice(&data);
    value
}

fn property_bag_names() -> NameMap {
    NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "InstancedPropertyBag".to_string(),
            "Temperature".to_string(),
            "FloatProperty".to_string(),
            "None".to_string(),
        ],
    }
}

#[test]
fn native_struct_property_bag_ue58_desc_fields_decode() {
    // Versions 4 and 5 append PropertyFlags and a key type per desc; both must be
    // consumed so the trailing SerialSize and tagged data still align.
    for version in [
        crate::version::FPropertyBagCustomVersion::PropertyFlags,
        crate::version::FPropertyBagCustomVersion::KeyTypes,
    ] {
        let names = property_bag_names();
        let value = property_bag_value(version);
        let d = build_struct_property(2, 5, &value);
        let ctx = ParseCtx {
            names: &names,
            resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
            pins: PinSerCtx::default(),
            soft_object_paths: &[],
            soft_object_paths_unavailable: false,
            serialization: crate::version::SerializationPolicy {
                property_bag_version: version,
                ..Default::default()
            },
            file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            nested_diagnostics: Default::default(),
            nesting_depth: Default::default(),
        };
        let mut r = Reader::new(&d);
        let entries = parse_properties(&mut r, &ctx, d.len() as u64);

        assert_eq!(entries.len(), 1);
        let v = &entries[0].value;
        assert!(
            v.get("serialized_data").is_none(),
            "version {version} should decode structurally"
        );
        let descs = v["property_descs"].as_array().unwrap();
        assert_eq!(descs[0]["name"].as_str(), Some("Temperature"));
        if version >= crate::version::FPropertyBagCustomVersion::KeyTypes {
            assert!(
                descs[0].get("key_type").is_some(),
                "version {version} desc must carry the map key type"
            );
        }
        let props = v["properties"].as_array().unwrap();
        assert_eq!(props[0]["value"].as_f64(), Some(42.0));
    }
}

#[test]
fn native_struct_property_bag_v1_container_types_decode() {
    // FPropertyBagCustomVersion::ContainerTypes (v1, UE5.1-5.2) stores a single
    // EPropertyBagContainerType byte per desc instead of the v2 counted array. Both the
    // None (0) and Array (1) cases must stay aligned through SerialSize and the data.
    for container_byte in [0u8, 1u8] {
        let names = property_bag_names();
        let mut data = Vec::new();
        push_raw_name(&mut data, 3); // Temperature
        push_raw_name(&mut data, 4); // FloatProperty
        push_i32(&mut data, 0);
        push_i32(&mut data, 4);
        data.push(0);
        push_f32(&mut data, 42.0);
        push_raw_name(&mut data, 5); // None

        let mut value = Vec::new();
        push_i32(&mut value, 1); // bHasData
        push_i32(&mut value, 1); // desc count
        push_i32(&mut value, 0); // ValueTypeObject (null)
        value.extend_from_slice(&[0u8; 16]); // ID
        push_raw_name(&mut value, 3); // Name = Temperature
        value.push(8); // ValueType
        value.push(container_byte); // v1 single EPropertyBagContainerType
        push_i32(&mut value, 0); // bHasMetaData = false
        push_i32(&mut value, data.len() as i32); // SerialSize
        value.extend_from_slice(&data);

        let d = build_struct_property(2, 5, &value);
        let ctx = ParseCtx {
            names: &names,
            resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
            pins: PinSerCtx::default(),
            soft_object_paths: &[],
            soft_object_paths_unavailable: false,
            serialization: crate::version::SerializationPolicy {
                property_bag_version: crate::version::FPropertyBagCustomVersion::ContainerTypes,
                ..Default::default()
            },
            file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            nested_diagnostics: Default::default(),
            nesting_depth: Default::default(),
        };
        let mut r = Reader::new(&d);
        let entries = parse_properties(&mut r, &ctx, d.len() as u64);

        assert_eq!(
            r.pos(),
            d.len() as u64,
            "v1 bag must consume its bytes exactly"
        );
        assert_eq!(entries.len(), 1);
        let v = &entries[0].value;
        assert!(
            v.get("serialized_data").is_none(),
            "v1 bag should decode structurally, not fall back to opaque"
        );
        let descs = v["property_descs"].as_array().unwrap();
        assert_eq!(descs[0]["name"].as_str(), Some("Temperature"));
        let containers = descs[0]["container_types"].as_array().unwrap();
        if container_byte == 0 {
            assert!(containers.is_empty(), "None container type records nothing");
        } else {
            assert_eq!(containers.len(), 1);
            assert_eq!(containers[0].as_u64(), Some(1));
        }
        let props = v["properties"].as_array().unwrap();
        assert_eq!(props[0]["value"].as_f64(), Some(42.0));
    }
}

#[test]
fn native_struct_property_bag_future_version_falls_back_with_reason() {
    let names = property_bag_names();
    // Bytes use the highest known (v5) layout, but the archive advertises a newer
    // version: the decoder must not guess -- it stays opaque and explains why.
    let value = property_bag_value(crate::version::FPropertyBagCustomVersion::KeyTypes);
    let d = build_struct_property(2, 5, &value);
    let future = crate::version::FPropertyBagCustomVersion::LatestVersion + 1;
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            property_bag_version: future,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    let v = &entries[0].value;
    assert!(v.get("property_descs").is_none());
    let serialized = v["serialized_data"]
        .as_opaque()
        .expect("future version stays opaque");
    assert_eq!(serialized.reason, OpaqueReason::RegistryDependentPayload);
    assert!(
        serialized
            .message
            .contains("exceeds the highest verified layout"),
        "message should flag the version: {}",
        serialized.message
    );
    assert!(serialized.byte_range.size > 0);
}

#[test]
fn native_struct_instanced_struct_missing_version_uses_legacy_prefix() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "InstancedStruct".to_string(),
            "None".to_string(),
        ],
    };

    for (has_editor_header, legacy_version) in [(false, 3_u8), (true, 7_u8)] {
        let mut value = Vec::new();
        if has_editor_header {
            value.extend_from_slice(&0xABAB_ABAB_u32.to_le_bytes());
        }
        value.push(legacy_version);
        push_i32(&mut value, -7);
        push_i32(&mut value, 0);

        // Missing GUID is represented by -1, which is also threshold - 1 for
        // FInstancedStructCustomVersion::CustomVersionAdded (0).
        let parsed = parse_test_native_struct(&names, 2, 3, &value, SerializationPolicy::default());

        assert!(parsed.diagnostics.is_empty());
        let decoded = &parsed.entries[0].value;
        assert_eq!(
            decoded["legacy_version"].as_u64(),
            Some(legacy_version as u64)
        );
        assert_eq!(
            decoded["legacy_editor_header"].as_bool(),
            Some(has_editor_header)
        );
        assert_eq!(decoded["script_struct"]["index"].as_i64(), Some(-7));
    }
}

#[test]
fn native_struct_instanced_struct_truncation_falls_back() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "InstancedStruct".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, -7); // Missing serialized-size field.
    let parsed = parse_test_native_struct(
        &names,
        2,
        3,
        &value,
        SerializationPolicy {
            instanced_struct_version:
                crate::version::FInstancedStructCustomVersion::CustomVersionAdded,
            ..Default::default()
        },
    );

    assert!(parsed.entries[0].value.is_opaque());
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "property_value_fallback")
    );
}

#[test]
fn native_struct_instanced_struct_container_decodes_items() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "InstancedStructContainer".to_string(),
            "Inner".to_string(),
            "IntProperty".to_string(),
            "None".to_string(),
        ],
    };
    // First item stores tagged properties, second is an empty/null item.
    let mut inner = Vec::new();
    push_raw_name(&mut inner, 3); // Inner
    push_raw_name(&mut inner, 4); // IntProperty
    push_i32(&mut inner, 0); // type name inner param count
    push_i32(&mut inner, 4); // size
    inner.push(0); // flags
    push_i32(&mut inner, 42);
    push_raw_name(&mut inner, 5); // None

    let mut value = Vec::new();
    value.push(0); // FInstancedStructContainer version
    push_i32(&mut value, 2); // item count
    push_i32(&mut value, -7); // item 0 script struct
    push_i32(&mut value, 0); // item 1 null script struct
    push_i32(&mut value, inner.len() as i32); // item 0 serial size
    value.extend_from_slice(&inner);
    push_i32(&mut value, 0); // item 1 serial size
    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["version"].as_u64(), Some(0));
    assert_eq!(v["item_count"].as_i64(), Some(2));
    assert_eq!(v["items"][0]["script_struct"]["index"].as_i64(), Some(-7));
    assert!(!v["items"][0].is_opaque());
    let props = v["items"][0]["properties"].as_array().unwrap();
    assert_eq!(props[0]["name"].as_str(), Some("Inner"));
    assert_eq!(props[0]["value"].as_i64(), Some(42));
    assert_eq!(v["items"][1]["serial_size"].as_i64(), Some(0));
}

#[test]
fn native_struct_state_tree_instance_data_decodes_storage() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "StateTreeInstanceData".to_string(),
            "InstanceStructs".to_string(),
            "InstancedStructContainer".to_string(),
            "None".to_string(),
        ],
    };
    let mut container = Vec::new();
    container.push(0); // FInstancedStructContainer version
    push_i32(&mut container, 0); // item count

    let mut storage = Vec::new();
    push_test_struct_property(&mut storage, 3, 4, &container);
    push_raw_name(&mut storage, 5); // None
    let d = build_struct_property(2, 5, &storage);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            state_tree_instance_storage_version:
                crate::version::FStateTreeInstanceStorageCustomVersion::AddedCustomSerialization,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let storage = &entries[0].value["storage"];
    assert_eq!(
        storage["@struct"].as_str(),
        Some("StateTreeInstanceStorage")
    );
    let props = storage["properties"].as_array().unwrap();
    assert_eq!(props[0]["name"].as_str(), Some("InstanceStructs"));
    assert_eq!(props[0]["value"]["item_count"].as_i64(), Some(0));
    assert!(!entries[0].value.is_opaque());
}

#[test]
fn native_struct_state_tree_threshold_minus_one_and_missing_version_use_legacy() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "StateTreeInstanceData".to_string(),
            "InstanceStorage_DEPRECATED".to_string(),
            "InstancedStruct".to_string(),
            "None".to_string(),
        ],
    };
    let mut instanced_struct = Vec::new();
    push_i32(&mut instanced_struct, 0); // null script struct
    push_i32(&mut instanced_struct, 0); // empty payload
    let mut legacy = Vec::new();
    push_test_struct_property(&mut legacy, 3, 4, &instanced_struct);
    push_raw_name(&mut legacy, 5);

    for state_tree_version in [
        crate::version::FStateTreeInstanceStorageCustomVersion::AddedCustomSerialization - 1,
        -1,
    ] {
        let parsed = parse_test_native_struct(
            &names,
            2,
            5,
            &legacy,
            SerializationPolicy {
                instanced_struct_version:
                    crate::version::FInstancedStructCustomVersion::CustomVersionAdded,
                state_tree_instance_storage_version: state_tree_version,
                ..Default::default()
            },
        );

        assert!(parsed.diagnostics.is_empty());
        let decoded = &parsed.entries[0].value;
        assert_eq!(decoded["serialization"].as_str(), Some("legacy_tagged"));
        assert_eq!(
            decoded["properties"][0]["name"].as_str(),
            Some("InstanceStorage_DEPRECATED")
        );
    }
}

#[test]
fn native_struct_state_tree_truncation_falls_back() {
    let names = NameMap {
        names: vec![
            "Data".to_string(),
            "StructProperty".to_string(),
            "StateTreeInstanceData".to_string(),
            "None".to_string(),
        ],
    };
    let parsed = parse_test_native_struct(
        &names,
        2,
        3,
        &[0xAA, 0xBB, 0xCC, 0xDD],
        SerializationPolicy {
            state_tree_instance_storage_version:
                crate::version::FStateTreeInstanceStorageCustomVersion::AddedCustomSerialization,
            ..Default::default()
        },
    );

    assert!(parsed.entries[0].value.is_opaque());
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("StateTreeInstanceStorage"))
    );
}

#[test]
fn pcg_input_and_output_selectors_parse_as_tagged_properties() {
    let names = NameMap {
        names: vec![
            "InputSelector".to_string(),
            "StructProperty".to_string(),
            "PCGAttributePropertyInputSelector".to_string(),
            "AttributeName".to_string(),
            "NameProperty".to_string(),
            "Height".to_string(),
            "OutputSelector".to_string(),
            "PCGAttributePropertyOutputSelector".to_string(),
            "None".to_string(),
        ],
    };
    let selector_value = build_name_property_value(3, 4, 5, 8);
    let mut d = Vec::new();
    push_test_struct_property(&mut d, 0, 2, &selector_value);
    push_test_struct_property(&mut d, 6, 7, &selector_value);
    push_raw_name(&mut d, 8); // None

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0].value["@struct"].as_str(),
        Some("PCGAttributePropertyInputSelector")
    );
    assert_eq!(
        entries[1].value["@struct"].as_str(),
        Some("PCGAttributePropertyOutputSelector")
    );
    for entry in &entries {
        let props = entry.value["properties"].as_array().unwrap();
        assert_eq!(props[0]["name"].as_str(), Some("AttributeName"));
        assert_eq!(props[0]["value"].as_str(), Some("Height"));
        assert!(!entry.value.is_opaque());
    }
}

#[test]
fn native_struct_pcg_point_array_decodes_channels() {
    let names = NameMap {
        names: vec![
            "PointArray".to_string(),
            "StructProperty".to_string(),
            "PCGPointArray".to_string(),
            "None".to_string(),
        ],
    };

    let mut value = Vec::new();
    push_i32(&mut value, 1); // NumPoints
    push_pcg_point_array_property(&mut value, PcgTestKind::Transform, 1, 0);
    push_pcg_point_array_property(&mut value, PcgTestKind::Float(0.5), 1, 0);
    push_pcg_point_array_property(&mut value, PcgTestKind::Vector([0.0, 0.0, 0.0]), 1, 0);
    push_pcg_point_array_property(&mut value, PcgTestKind::Vector([1.0, 1.0, 1.0]), 1, 0);
    push_pcg_point_array_property(&mut value, PcgTestKind::Vector4([1.0, 1.0, 1.0, 1.0]), 1, 0);
    push_pcg_point_array_property(&mut value, PcgTestKind::Float(0.0), 1, 0);
    push_pcg_point_array_property(&mut value, PcgTestKind::Int32(123), 1, 0);
    push_pcg_point_array_property(&mut value, PcgTestKind::Int64(456), 1, 0);
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["num_points"].as_i64(), Some(1));
    assert_eq!(v["transform"]["num_values"].as_i64(), Some(1));
    assert_eq!(
        v["transform"]["default"]["rotation"]["w"].as_f64(),
        Some(1.0)
    );
    assert_eq!(v["density"]["default"].as_f64(), Some(0.5));
    assert_eq!(v["seed"]["default"].as_i64(), Some(123));
    assert_eq!(v["metadata_entry"]["default"].as_i64(), Some(456));
    assert!(!v.is_opaque());
    assert!(v.get("payload_tail").is_none());
}

#[test]
fn native_struct_pcg_point_array_rejects_channel_count_mismatches() {
    let names = NameMap {
        names: vec![
            "PointArray".to_string(),
            "StructProperty".to_string(),
            "PCGPointArray".to_string(),
            "None".to_string(),
        ],
    };

    let mut num_values_mismatch = Vec::new();
    push_i32(&mut num_values_mismatch, 1); // NumPoints
    push_i32(&mut num_values_mismatch, 2); // Transform.NumValues

    let mut allocated_count_mismatch = Vec::new();
    push_i32(&mut allocated_count_mismatch, 1); // NumPoints
    push_pcg_point_array_property(&mut allocated_count_mismatch, PcgTestKind::Transform, 1, 2);
    push_pcg_transform(&mut allocated_count_mismatch);
    push_pcg_transform(&mut allocated_count_mismatch);

    for (value, expected_message) in [
        (
            num_values_mismatch,
            "NumValues 2 does not match NumPoints 1",
        ),
        (
            allocated_count_mismatch,
            "allocated value count 2 does not match NumValues 1",
        ),
    ] {
        let parsed = parse_test_native_struct(&names, 2, 3, &value, SerializationPolicy::default());
        assert!(parsed.entries[0].value.is_opaque());
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains(expected_message)),
            "missing diagnostic containing {expected_message:?}: {:?}",
            parsed.diagnostics
        );
    }
}

#[test]
fn native_struct_pcg_point_decodes_structured_mask() {
    let names = NameMap {
        names: vec![
            "Point".to_string(),
            "StructProperty".to_string(),
            "PCGPoint".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    value.push(1 << 4); // Steepness is serialized after the transform.
    push_pcg_transform(&mut value);
    push_f32(&mut value, 0.25);
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            fortnite_release_version: crate::version::FFortniteReleaseBranchCustomObjectVersion::PCGPointStructuredSerializer,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["serialize_mask"].as_u64(), Some(1 << 4));
    assert_eq!(v["transform"]["rotation"]["w"].as_f64(), Some(1.0));
    assert_eq!(v["density"].as_f64(), Some(1.0));
    assert_eq!(v["bounds_min"]["x"].as_f64(), Some(-1.0));
    assert_eq!(v["bounds_max"]["x"].as_f64(), Some(1.0));
    assert_eq!(v["color"]["w"].as_f64(), Some(1.0));
    assert_eq!(v["steepness"].as_f64(), Some(0.25));
    assert_eq!(v["seed"].as_i64(), Some(0));
    assert_eq!(v["metadata_entry"].as_i64(), Some(-1));
    assert!(!v.is_opaque());
}

#[test]
fn native_struct_pcg_point_threshold_minus_one_and_missing_version_use_legacy() {
    let names = NameMap {
        names: vec![
            "Point".to_string(),
            "StructProperty".to_string(),
            "PCGPoint".to_string(),
            "Density".to_string(),
            "FloatProperty".to_string(),
            "None".to_string(),
        ],
    };
    let mut legacy = Vec::new();
    push_raw_name(&mut legacy, 3); // Density
    push_raw_name(&mut legacy, 4); // FloatProperty
    push_i32(&mut legacy, 0); // no type parameters
    push_i32(&mut legacy, 4); // value size
    legacy.push(0); // tag flags
    push_f32(&mut legacy, 0.75);
    push_raw_name(&mut legacy, 5); // None

    for fortnite_release_version in [
        crate::version::FFortniteReleaseBranchCustomObjectVersion::PCGPointStructuredSerializer - 1,
        -1,
    ] {
        let parsed = parse_test_native_struct(
            &names,
            2,
            5,
            &legacy,
            SerializationPolicy {
                fortnite_release_version,
                ..Default::default()
            },
        );

        assert!(parsed.diagnostics.is_empty());
        let decoded = &parsed.entries[0].value;
        assert_eq!(decoded["serialization"].as_str(), Some("legacy_tagged"));
        assert_eq!(decoded["properties"][0]["name"].as_str(), Some("Density"));
        assert_eq!(decoded["properties"][0]["value"].as_f64(), Some(0.75));
    }
}

#[test]
fn native_struct_pcg_point_truncation_falls_back() {
    let names = NameMap {
        names: vec![
            "Point".to_string(),
            "StructProperty".to_string(),
            "PCGPoint".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = vec![1]; // Density bit set.
    push_pcg_transform(&mut value); // Density value is intentionally missing.
    let parsed = parse_test_native_struct(
        &names,
        2,
        3,
        &value,
        SerializationPolicy {
            fortnite_release_version: crate::version::FFortniteReleaseBranchCustomObjectVersion::PCGPointStructuredSerializer,
            ..Default::default()
        },
    );

    assert!(parsed.entries[0].value.is_opaque());
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "property_value_fallback")
    );
}

#[test]
fn niagara_variant_parses_as_tagged_properties() {
    let names = NameMap {
        names: vec![
            "Variant".to_string(),
            "StructProperty".to_string(),
            "NiagaraVariant".to_string(),
            "Object".to_string(),
            "ObjectProperty".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // Object
    push_raw_name(&mut value, 4); // ObjectProperty
    push_i32(&mut value, 0); // type name inner param count
    push_i32(&mut value, 4); // size
    value.push(0); // flags
    push_i32(&mut value, -9);
    push_raw_name(&mut value, 5); // None
    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["@struct"].as_str(), Some("NiagaraVariant"));
    let props = entries[0].value["properties"].as_array().unwrap();
    assert_eq!(props[0]["name"].as_str(), Some("Object"));
    assert_eq!(props[0]["value"]["index"].as_i64(), Some(-9));
    assert!(!entries[0].value.is_opaque());
}

#[test]
fn state_tree_reference_parses_as_tagged_properties() {
    let names = NameMap {
        names: vec![
            "Ref".to_string(),
            "StructProperty".to_string(),
            "StateTreeReference".to_string(),
            "StateTree".to_string(),
            "ObjectProperty".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // StateTree
    push_raw_name(&mut value, 4); // ObjectProperty
    push_i32(&mut value, 0); // type name inner param count
    push_i32(&mut value, 4); // size
    value.push(0); // flags
    push_i32(&mut value, -2);
    push_raw_name(&mut value, 5); // None
    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].value["@struct"].as_str(),
        Some("StateTreeReference")
    );
    let props = entries[0].value["properties"].as_array().unwrap();
    assert_eq!(props[0]["name"].as_str(), Some("StateTree"));
    assert_eq!(props[0]["value"]["index"].as_i64(), Some(-2));
    assert!(!entries[0].value.is_opaque());
}

#[test]
fn native_struct_edgraph_pin_type_decodes() {
    let names = NameMap {
        names: vec![
            "PinType".to_string(),
            "StructProperty".to_string(),
            "EdGraphPinType".to_string(),
            "int".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // category = "int"
    push_raw_name(&mut value, 4); // sub_category = "None"
    push_i32(&mut value, -9); // sub_category_object
    value.push(0); // container_type = None
    push_i32(&mut value, 0); // bIsReference
    push_i32(&mut value, 0); // bIsWeakPointer
    push_i32(&mut value, 0); // member parent
    push_raw_name(&mut value, 4); // member name = "None"
    value.extend_from_slice(&[0u8; 16]); // member guid
    push_i32(&mut value, 0); // bIsConst
    push_i32(&mut value, 0); // bIsUObjectWrapper
    push_i32(&mut value, 0); // bSerializeAsSinglePrecisionFloat
    assert_eq!(value.len(), 69);
    let d = build_struct_property(2, 4, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx {
            filter_editor_only: false,
            has_source_index: false,
            has_uobject_wrapper: true,
            has_single_precision_float: true,
            ..PinSerCtx::default()
        },
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["category"].as_str(), Some("int"));
    assert_eq!(v["sub_category_object"]["index"].as_i64(), Some(-9));
    assert_eq!(v["container_type"].as_str(), Some("none"));
    assert_eq!(v["is_reference"].as_bool(), Some(false));
    assert_eq!(v["is_weak_pointer"].as_bool(), Some(false));
    assert_eq!(v["is_const"].as_bool(), Some(false));
    assert_eq!(v["is_uobject_wrapper"].as_bool(), Some(false));
    assert_eq!(
        v["serialize_as_single_precision_float"].as_bool(),
        Some(false)
    );
}

#[test]
fn frame_rate_struct_parses_as_tagged_properties() {
    // TStructOpsTypeTraits<FFrameRate> keeps WithSerializer disabled (UE retains the
    // generic UPROPERTY layout for existing assets), so a StructProperty(FrameRate)
    // payload is tagged Numerator/Denominator properties, not 2 raw int32s.
    let names = NameMap {
        names: vec![
            "TickResolution".to_string(), // 0
            "StructProperty".to_string(), // 1
            "FrameRate".to_string(),      // 2
            "Numerator".to_string(),      // 3
            "IntProperty".to_string(),    // 4
            "Denominator".to_string(),    // 5
            "None".to_string(),           // 6
        ],
    };
    let mut value = Vec::new();
    for (name_idx, num) in [(3, 24000), (5, 1001)] {
        push_raw_name(&mut value, name_idx);
        push_raw_name(&mut value, 4); // IntProperty
        push_i32(&mut value, 0); // type name inner param count
        push_i32(&mut value, 4); // size
        value.push(0); // flags
        push_i32(&mut value, num);
    }
    push_raw_name(&mut value, 6); // None

    // The engine does not set HasBinaryOrNativeSerialize for FrameRate, so build the
    // tag with flags = 0 (unlike build_struct_property's 0x08).
    let mut d = Vec::new();
    push_raw_name(&mut d, 0); // TickResolution
    push_raw_name(&mut d, 1); // StructProperty
    push_i32(&mut d, 1); // one type parameter
    push_raw_name(&mut d, 2); // FrameRate
    push_i32(&mut d, 0);
    push_i32(&mut d, value.len() as i32);
    d.push(0); // flags
    d.extend_from_slice(&value);
    push_raw_name(&mut d, 6); // None

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["@struct"].as_str(), Some("FrameRate"));
    let props = v["properties"].as_array().unwrap();
    assert_eq!(props.len(), 2);
    assert_eq!(props[0]["name"].as_str(), Some("Numerator"));
    assert_eq!(props[0]["value"].as_i64(), Some(24000));
    assert_eq!(props[1]["name"].as_str(), Some("Denominator"));
    assert_eq!(props[1]["value"].as_i64(), Some(1001));
}

#[test]
fn cloth_lod_data_common_decodes_transition_payloads() {
    let names = NameMap {
        names: vec![
            "Cloth".to_string(),
            "StructProperty".to_string(),
            "ClothLODDataCommon".to_string(),
            "LODIndex".to_string(),
            "IntProperty".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // LODIndex
    push_raw_name(&mut value, 4); // IntProperty
    push_i32(&mut value, 0); // type name inner param count
    push_i32(&mut value, 4); // size
    value.push(0); // flags
    push_i32(&mut value, 1);
    push_raw_name(&mut value, 5); // None
    push_i32(&mut value, 1); // TransitionUpSkinData count
    push_mesh_to_mesh_vert_data(&mut value, 0.75);
    push_i32(&mut value, 0); // TransitionDownSkinData count
    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(r.pos(), d.len() as u64);
    let v = &entries[0].value;
    assert!(!v.is_opaque());
    assert_eq!(v["properties"][0]["name"].as_str(), Some("LODIndex"));
    assert_eq!(v["transition_up_skin_data"]["count"].as_i64(), Some(1));
    assert_eq!(
        v["transition_up_skin_data"]["sample"][0]["weight"].as_f64(),
        Some(0.75)
    );
    assert_eq!(v["transition_down_skin_data"]["count"].as_i64(), Some(0));
}

#[test]
fn groom_dataflow_settings_keeps_named_tail_payload() {
    let names = NameMap {
        names: vec![
            "Groom".to_string(),
            "StructProperty".to_string(),
            "GroomDataflowSettings".to_string(),
            "GroupIndex".to_string(),
            "IntProperty".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // GroupIndex
    push_raw_name(&mut value, 4); // IntProperty
    push_i32(&mut value, 0); // type name inner param count
    push_i32(&mut value, 4); // size
    value.push(0); // flags
    push_i32(&mut value, 3);
    push_raw_name(&mut value, 5); // None
    // An FManagedArrayCollection with one attribute, whose arrays stay opaque.
    push_i32(&mut value, 4);
    push_i32(&mut value, 0);
    push_i32(&mut value, 1);
    value.extend_from_slice(&[0xaa, 0xbb, 0xcc]);
    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(r.pos(), d.len() as u64);
    let v = &entries[0].value;
    assert!(!v.is_opaque());
    let tail = v["rest_collection"]["attributes"]
        .as_opaque()
        .expect("tail stays opaque");
    assert_eq!(tail.reason, OpaqueReason::PayloadTail);
    assert_eq!(tail.type_name.as_deref(), Some("ManagedArrayCollection"));
    assert_eq!(tail.byte_range.size, 3);
    assert_eq!(tail.byte_range.preview, "aabbcc");
}

#[test]
fn instanced_property_bag_empty_decodes() {
    let names = NameMap {
        names: vec![
            "Bag".to_string(),
            "StructProperty".to_string(),
            "InstancedPropertyBag".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, 0); // bHasData = false
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy {
            property_bag_version: crate::version::FPropertyBagCustomVersion::ContainerTypes,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["has_data"].as_bool(), Some(false));
    assert!(!entries[0].value.is_opaque());
}

#[test]
fn cloth_tether_data_decodes_batches() {
    let names = NameMap {
        names: vec![
            "Tethers".to_string(),
            "StructProperty".to_string(),
            "ClothTetherData".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // None (empty tagged-property block)
    push_i32(&mut value, 2); // batch count
    push_i32(&mut value, 0); // empty first batch
    push_i32(&mut value, 1); // second batch count
    push_i32(&mut value, 238);
    push_i32(&mut value, 0);
    push_f32(&mut value, 27.473572);
    let d = build_struct_property(2, 3, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert!(!v.is_opaque());
    assert_eq!(v["batch_count"].as_i64(), Some(2));
    assert_eq!(v["tether_count"].as_i64(), Some(1));
    assert_eq!(
        v["batch_sample"][1]["sample"][0]["start"].as_i64(),
        Some(238)
    );
    assert_eq!(v["batch_sample"][1]["sample"][0]["end"].as_i64(), Some(0));
    assert_eq!(
        v["batch_sample"][1]["sample"][0]["length"].as_f64(),
        Some(27.47357177734375)
    );
}

#[test]
fn native_struct_animation_attribute_identifier_decodes_inline_path() {
    let names = NameMap {
        names: vec![
            "Identifier".to_string(),                   // 0 property name
            "StructProperty".to_string(),               // 1
            "AnimationAttributeIdentifier".to_string(), // 2 struct type
            "MyAttribute".to_string(),                  // 3 Name
            "spine_01".to_string(),                     // 4 BoneName
            "None".to_string(),                         // 5 terminator
            "/Script/Engine".to_string(),               // 6 ScriptStructPath package
            "Vector".to_string(),                       // 7 ScriptStructPath asset
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // Name
    push_raw_name(&mut value, 4); // BoneName
    push_i32(&mut value, 7); // BoneIndex
    push_raw_name(&mut value, 6); // ScriptStructPath package name
    push_raw_name(&mut value, 7); // ScriptStructPath asset name
    push_fstring(&mut value, ""); // ScriptStructPath sub-path (empty)
    let d = build_struct_property(2, 5, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["name"].as_str(), Some("MyAttribute"));
    assert_eq!(v["bone_name"].as_str(), Some("spine_01"));
    assert_eq!(v["bone_index"].as_i64(), Some(7));
    assert_eq!(
        v["script_struct_path"]["asset_path"].as_str(),
        Some("/Script/Engine.Vector")
    );
}

#[test]
fn native_struct_animation_attribute_identifier_uses_soft_object_path_list() {
    let names = NameMap {
        names: vec![
            "Identifier".to_string(),                   // 0 property name
            "StructProperty".to_string(),               // 1
            "AnimationAttributeIdentifier".to_string(), // 2 struct type
            "MyAttribute".to_string(),                  // 3 Name
            "spine_01".to_string(),                     // 4 BoneName
            "None".to_string(),                         // 5 terminator
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // Name
    push_raw_name(&mut value, 4); // BoneName
    push_i32(&mut value, 2); // BoneIndex
    push_i32(&mut value, 0); // ScriptStructPath = index 0 into the soft-object-path list
    let d = build_struct_property(2, 5, &value);

    let soft_paths =
        vec![crate::structured_value::json!({ "asset_path": "/Script/Engine.Transform" })];
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &soft_paths,
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["bone_index"].as_i64(), Some(2));
    assert_eq!(
        v["script_struct_path"]["asset_path"].as_str(),
        Some("/Script/Engine.Transform")
    );
}

#[test]
fn native_struct_anim_sync_marker_falls_back_to_tagged_properties() {
    let names = NameMap {
        names: vec![
            "AuthoredSyncMarkers".to_string(), // 0 property name
            "StructProperty".to_string(),      // 1
            "AnimSyncMarker".to_string(),      // 2 struct type
            "MarkerName".to_string(),          // 3
            "NameProperty".to_string(),        // 4
            "Footstep_L".to_string(),          // 5 MarkerName value
            "Time".to_string(),                // 6
            "FloatProperty".to_string(),       // 7
            "None".to_string(),                // 8
        ],
    };
    // FAnimSyncMarker::Serialize calls SerializeTaggedProperties, so the payload
    // is a tagged-property block (MarkerName, Time) ending in a None tag.
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // MarkerName
    push_raw_name(&mut value, 4); // NameProperty
    push_i32(&mut value, 0); // type name inner param count
    push_i32(&mut value, 8); // size
    value.push(0); // flags
    push_raw_name(&mut value, 5); // "Footstep_L"
    push_raw_name(&mut value, 6); // Time
    push_raw_name(&mut value, 7); // FloatProperty
    push_i32(&mut value, 0); // type name inner param count
    push_i32(&mut value, 4); // size
    value.push(0); // flags
    push_f32(&mut value, 0.5);
    push_raw_name(&mut value, 8); // inner None
    let d = build_struct_property(2, 8, &value);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: crate::version::SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);

    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["@struct"].as_str(), Some("AnimSyncMarker"));
    let props = v["properties"].as_array().unwrap();
    assert_eq!(props.len(), 2);
    assert_eq!(props[0]["name"].as_str(), Some("MarkerName"));
    assert_eq!(props[0]["value"].as_str(), Some("Footstep_L"));
    assert_eq!(props[1]["name"].as_str(), Some("Time"));
    assert_eq!(props[1]["value"].as_f64(), Some(0.5));
}

#[test]
fn native_struct_expression_input_decodes() {
    let names = NameMap {
        names: vec![
            "Input".to_string(),
            "StructProperty".to_string(),
            "ExpressionInput".to_string(),
            "UV".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, -3);
    push_i32(&mut value, 2);
    push_raw_name(&mut value, 3);
    for m in [1, 1, 1, 0, 0] {
        push_i32(&mut value, m);
    }
    let d = build_struct_property(2, 4, &value);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy {
            core_object_version: crate::version::FCoreObjectVersion::MaterialInputNativeSerialize,
            framework_object_version: crate::version::FFrameworkObjectVersion::PinsStoreFName,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);
    assert_eq!(entries.len(), 1);
    let v = &entries[0].value;
    assert_eq!(v["expression"]["index"].as_i64(), Some(-3));
    assert_eq!(v["output_index"].as_i64(), Some(2));
    assert_eq!(v["input_name"].as_str(), Some("UV"));
    assert_eq!(r.pos(), d.len() as u64);
}

#[test]
fn native_struct_box3f_and_matrix_aliases_decode() {
    let names = NameMap {
        names: vec![
            "Bounds".to_string(),
            "StructProperty".to_string(),
            "Box3f".to_string(),
            "Xform".to_string(),
            "Matrix".to_string(),
            "None".to_string(),
        ],
    };
    let mut box_value = Vec::new();
    for x in [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0] {
        push_f32(&mut box_value, x);
    }
    box_value.push(1);
    let box_data = {
        let mut d = Vec::new();
        push_raw_name(&mut d, 0);
        push_raw_name(&mut d, 1);
        push_i32(&mut d, 1);
        push_raw_name(&mut d, 2);
        push_i32(&mut d, 0);
        push_i32(&mut d, box_value.len() as i32);
        d.push(0x08);
        d.extend_from_slice(&box_value);
        d
    };
    let mut matrix_value = Vec::new();
    for i in 0..16 {
        push_f64(&mut matrix_value, i as f64);
    }
    let mut d = box_data;
    push_raw_name(&mut d, 3);
    push_raw_name(&mut d, 1);
    push_i32(&mut d, 1);
    push_raw_name(&mut d, 4);
    push_i32(&mut d, 0);
    push_i32(&mut d, matrix_value.len() as i32);
    d.push(0x08);
    d.extend_from_slice(&matrix_value);
    push_raw_name(&mut d, 5);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].value["min"]["x"].as_f64(), Some(1.0));
    assert_eq!(entries[0].value["max"]["z"].as_f64(), Some(6.0));
    assert_eq!(entries[1].value["m"].as_array().unwrap().len(), 16);
    assert_eq!(r.pos(), d.len() as u64);
}

#[test]
fn native_struct_property_bag_v0_reads_inline_version_before_has_data() {
    let names = NameMap {
        names: vec![
            "Bag".to_string(),
            "StructProperty".to_string(),
            "InstancedPropertyBag".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    value.push(1u8); // obsolete EVersion
    push_i32(&mut value, 0); // bHasData
    let d = build_struct_property(2, 3, &value);

    for property_bag_version in [-1, 0] {
        let ctx = ParseCtx {
            names: &names,
            resolve_object: &|_idx: i32| crate::DecodedValue::Null,
            pins: PinSerCtx::default(),
            soft_object_paths: &[],
            soft_object_paths_unavailable: false,
            serialization: SerializationPolicy {
                property_bag_version,
                ..Default::default()
            },
            file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            nested_diagnostics: Default::default(),
            nesting_depth: Default::default(),
        };
        let mut r = Reader::new(&d);
        let entries = parse_properties(&mut r, &ctx, d.len() as u64);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].value["has_data"].as_bool(), Some(false));
        assert!(!entries[0].value.is_opaque());
        assert_eq!(r.pos(), d.len() as u64);
    }
}

#[test]
fn native_struct_rigvm_property_bag_alias_decodes() {
    let names = NameMap {
        names: vec![
            "Bag".to_string(),
            "StructProperty".to_string(),
            "RigVMPropertyBag".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, 0);
    let d = build_struct_property(2, 3, &value);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy {
            property_bag_version: crate::version::FPropertyBagCustomVersion::ContainerTypes,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["has_data"].as_bool(), Some(false));
}

// UE5.0-5.8 PerPlatformProperties.h declares only the Int/Float/Bool/FrameRate
// variants. `PerPlatformFString` is not an engine struct, so there is no layout
// to decode and the value has to stay an opaque preview rather than being read
// with a guessed one.
#[test]
fn a_struct_the_engine_does_not_define_is_not_decoded_natively() {
    let names = NameMap {
        names: vec![
            "Label".to_string(),
            "StructProperty".to_string(),
            "PerPlatformFString".to_string(),
            "IOS".to_string(),
            "None".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_i32(&mut value, 0);
    push_fstring(&mut value, "default");
    push_i32(&mut value, 1);
    push_raw_name(&mut value, 3);
    push_fstring(&mut value, "ios");
    let d = build_struct_property(2, 4, &value);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);
    assert_eq!(entries.len(), 1);
    assert!(entries[0].value.get("default").is_none());
    assert!(entries[0].value.is_opaque());
}

#[test]
fn native_struct_niagara_data_channel_variable_alias_decodes() {
    let names = NameMap {
        names: vec![
            "Var".to_string(),
            "StructProperty".to_string(),
            "NiagaraDataChannelVariable".to_string(),
            "Color".to_string(),
            "None".to_string(),
            "Flags".to_string(),
            "IntProperty".to_string(),
        ],
    };
    let mut value = Vec::new();
    push_raw_name(&mut value, 3);
    push_raw_name(&mut value, 5);
    push_raw_name(&mut value, 6);
    push_i32(&mut value, 0);
    push_i32(&mut value, 4);
    value.push(0);
    push_i32(&mut value, 1);
    push_raw_name(&mut value, 4);
    let d = build_struct_property(2, 4, &value);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy {
            niagara_version: crate::version::FNiagaraCustomVersion::VariablesUseTypeDefRegistry,
            ..Default::default()
        },
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);
    let entries = parse_properties(&mut r, &ctx, d.len() as u64);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value["name"].as_str(), Some("Color"));
    assert!(!entries[0].value.is_opaque());
}

// FTransform is the one core math struct UE does not serialize in binary form:
// its USTRUCT is not `immutable` and TTransformStructOpsTypeTraits leaves
// `WithSerializer` commented out in every UE5.0-5.8 branch, so UE writes a tagged
// Rotation/Translation/Scale3D block. Reading it as three packed vectors yields
// denormal garbage and desynchronises whatever follows.
#[test]
fn transform_struct_is_decoded_as_tagged_properties_not_packed_vectors() {
    let names = NameMap {
        names: vec![
            "Value".to_string(),          // 0
            "StructProperty".to_string(), // 1
            "Transform".to_string(),      // 2
            "None".to_string(),           // 3
            "Translation".to_string(),    // 4
            "Vector".to_string(),         // 5
        ],
    };

    // A tagged FTransform carrying just Translation, as UE would write it.
    let mut value = Vec::new();
    push_raw_name(&mut value, 4); // Translation
    push_raw_name(&mut value, 1); // StructProperty
    push_i32(&mut value, 1); // one type parameter
    push_raw_name(&mut value, 5); // Vector
    push_i32(&mut value, 0);
    push_i32(&mut value, 24); // three doubles
    value.push(0x08); // HasBinaryOrNativeSerialize
    push_f64(&mut value, 1.0);
    push_f64(&mut value, 2.0);
    push_f64(&mut value, 3.0);
    push_raw_name(&mut value, 3); // None ends the struct

    let parse = parse_test_native_struct(&names, 2, 3, &value, SerializationPolicy::default());

    assert_eq!(parse.entries.len(), 1, "{:#?}", parse.entries);
    let decoded = &parse.entries[0].value;
    assert_eq!(decoded["@struct"].as_str(), Some("Transform"));
    assert_eq!(
        decoded["properties"][0]["name"].as_str(),
        Some("Translation")
    );
    assert_eq!(decoded["properties"][0]["value"]["z"].as_f64(), Some(3.0));
    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
}

// The explicit float/double variants *are* immutable, so they keep the packed
// binary layout and must not be moved onto the tagged path with FTransform.
#[test]
fn explicit_transform_variants_keep_their_binary_layout() {
    let names = NameMap {
        names: vec![
            "Value".to_string(),          // 0
            "StructProperty".to_string(), // 1
            "Transform3f".to_string(),    // 2
            "None".to_string(),           // 3
            "Transform3d".to_string(),    // 4
        ],
    };

    let mut single = Vec::new();
    for x in 0..10 {
        push_f32(&mut single, x as f32);
    }
    let parse = parse_test_native_struct(&names, 2, 3, &single, SerializationPolicy::default());
    assert_eq!(parse.entries.len(), 1, "{:#?}", parse.entries);
    assert_eq!(parse.entries[0].value["rotation"]["x"].as_f64(), Some(0.0));
    assert_eq!(parse.entries[0].value["scale3d"]["z"].as_f64(), Some(9.0));

    let mut double = Vec::new();
    for x in 0..10 {
        push_f64(&mut double, x as f64);
    }
    let parse = parse_test_native_struct(&names, 4, 3, &double, SerializationPolicy::default());
    assert_eq!(parse.entries.len(), 1, "{:#?}", parse.entries);
    assert_eq!(
        parse.entries[0].value["translation"]["x"].as_f64(),
        Some(4.0)
    );
    assert_eq!(parse.entries[0].value["scale3d"]["z"].as_f64(), Some(9.0));
}

// ---- Animation native structs -------------------------------------------------

/// Name table shared by the animation struct tests; `struct_name` sits at 2.
fn anim_names(struct_name: &str) -> NameMap {
    NameMap {
        names: [
            "Prop",                                   // 0
            "StructProperty",                         // 1
            struct_name,                              // 2
            "None",                                   // 3
            "Idle",                                   // 4
            "Spine",                                  // 5
            "/Script/Engine.FloatAnimationAttribute", // 6
            "/Script/Engine",                         // 7
            "FloatAnimationAttribute",                // 8
            "Value",                                  // 9
            "FloatProperty",                          // 10
            "Foo",                                    // 11
            "IntProperty",                            // 12
            "MapProperty",                            // 13
            "AttributeCurves",                        // 14
            "AnimationAttributeIdentifier",           // 15
            "AttributeCurve",                         // 16
            "ActorLocator",                           // 17
            "ArrayProperty",                          // 18
            "Expression",                             // 19
            "ObjectProperty",                         // 20
        ]
        .iter()
        .map(|name| name.to_string())
        .collect(),
    }
}

/// Decodes `value` as the struct at name index 2, in the tag layout the package
/// version implies: a legacy tag below 1012, a flagged complete-type-name tag from it.
fn parse_anim_struct_value(
    struct_name: &str,
    file_version_ue4: i32,
    file_version_ue5: i32,
    serialization: SerializationPolicy,
    soft_object_paths: &[crate::DecodedValue],
    value: &[u8],
) -> PropertyParse {
    let names = anim_names(struct_name);
    let data = if file_version_ue5 >= crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME {
        build_struct_property(2, 3, value)
    } else {
        let mut d = Vec::new();
        push_legacy_tag_header(&mut d, 0, 1, value.len() as i32);
        push_raw_name(&mut d, 2);
        push_guid(&mut d, 0, 0, 0, 0);
        push_legacy_tag_tail(&mut d, file_version_ue5);
        d.extend_from_slice(value);
        push_raw_name(&mut d, 3);
        d
    };
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths,
        soft_object_paths_unavailable: false,
        serialization,
        file_version_ue4,
        file_version_ue5,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&data);
    parse_properties_report(&mut reader, &ctx, data.len() as u64, "/test")
}

fn push_bulk_array(v: &mut Vec<u8>, element_bytes: i32, count: i32, data_bytes: usize) {
    push_i32(v, element_bytes);
    push_i32(v, count);
    v.extend(std::iter::repeat_n(0x11u8, data_bytes));
}

fn raw_track_policy(release_stream: i32) -> SerializationPolicy {
    SerializationPolicy {
        ue5_release_stream_version: release_stream,
        ..Default::default()
    }
}

fn raw_track_payload() -> Vec<u8> {
    let mut v = Vec::new();
    push_bulk_array(&mut v, 12, 2, 24);
    push_bulk_array(&mut v, 16, 1, 16);
    push_bulk_array(&mut v, 12, 2, 24);
    v
}

#[test]
fn raw_anim_sequence_track_reports_key_counts_and_consumes_its_window() {
    let parse = parse_anim_struct_value(
        "RawAnimSequenceTrack",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        raw_track_policy(
            crate::version::FUE5ReleaseStreamObjectVersion::RawAnimSequenceTrackSerializer,
        ),
        &[],
        &raw_track_payload(),
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["@struct"].as_str(), Some("RawAnimSequenceTrack"));
    assert_eq!(v["serialization"].as_str(), Some("bulk"));
    assert_eq!(v["pos_keys"].as_i64(), Some(2));
    assert_eq!(v["rot_keys"].as_i64(), Some(1));
    assert_eq!(v["scale_keys"].as_i64(), Some(2));
}

#[test]
fn raw_anim_sequence_track_without_scale_keys_before_nonuniform_scale() {
    let mut payload = Vec::new();
    push_bulk_array(&mut payload, 12, 1, 12);
    push_bulk_array(&mut payload, 16, 1, 16);
    let parse = parse_anim_struct_value(
        "RawAnimSequenceTrack",
        crate::version::ue4::VER_UE4_ANIM_SUPPORT_NONUNIFORM_SCALE_ANIMATION - 1,
        crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        raw_track_policy(
            crate::version::FUE5ReleaseStreamObjectVersion::RawAnimSequenceTrackSerializer,
        ),
        &[],
        &payload,
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    assert_eq!(parse.entries[0].value["pos_keys"].as_i64(), Some(1));
    assert_eq!(parse.entries[0].value["scale_keys"].as_i64(), Some(0));
}

#[test]
fn raw_anim_sequence_track_is_tagged_below_the_serializer_version() {
    let mut block = Vec::new();
    push_raw_name(&mut block, 11); // Foo
    push_raw_name(&mut block, 12); // IntProperty
    push_i32(&mut block, 0);
    push_i32(&mut block, 4);
    block.push(0);
    push_i32(&mut block, 5);
    push_raw_name(&mut block, 3);
    for version in [
        crate::version::FUE5ReleaseStreamObjectVersion::RawAnimSequenceTrackSerializer - 1,
        -1,
    ] {
        let parse = parse_anim_struct_value(
            "RawAnimSequenceTrack",
            crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            raw_track_policy(version),
            &[],
            &block,
        );

        assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
        let v = &parse.entries[0].value;
        assert_eq!(v["@struct"].as_str(), Some("RawAnimSequenceTrack"));
        assert!(v.get("serialization").is_none());
        assert_eq!(v["properties"][0]["value"].as_i64(), Some(5));
    }
}

#[test]
fn raw_anim_sequence_track_rejects_a_wrong_element_size_and_truncation() {
    let serializer = crate::version::FUE5ReleaseStreamObjectVersion::RawAnimSequenceTrackSerializer;
    let mut wrong_size = Vec::new();
    push_bulk_array(&mut wrong_size, 16, 1, 16); // PosKeys are 12-byte FVector3f
    let mut truncated = Vec::new();
    push_bulk_array(&mut truncated, 12, 2, 12); // two keys declared, one present
    for payload in [wrong_size, truncated] {
        let parse = parse_anim_struct_value(
            "RawAnimSequenceTrack",
            crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            raw_track_policy(serializer),
            &[],
            &payload,
        );

        assert!(
            parse.entries[0].value.is_opaque(),
            "{:#?}",
            parse.entries[0].value
        );
    }
}

fn smart_name_payload(uid: Option<u16>, with_guid: bool) -> Vec<u8> {
    let mut v = Vec::new();
    push_raw_name(&mut v, 4); // Idle
    if let Some(uid) = uid {
        push_u16(&mut v, uid);
    }
    if with_guid {
        push_guid(&mut v, 1, 2, 3, 4);
    }
    v
}

#[test]
fn smart_name_uid_and_guid_follow_the_anim_phys_version() {
    use crate::version::FAnimPhysObjectVersion::{
        RemoveUIDFromSmartNameSerialize as REMOVE_UID,
        SmartNameRefactorForDeterministicCooking as REFACTOR,
    };
    // (AnimPhys version, UID present, GUID present)
    let cases = [
        (REMOVE_UID - 1, true, true),
        (REMOVE_UID, false, true),
        (REFACTOR - 1, false, true),
        (REFACTOR, false, false),
        (-1, true, true),
    ];
    for (version, has_uid, has_guid) in cases {
        let parse = parse_anim_struct_value(
            "SmartName",
            crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            SerializationPolicy {
                anim_phys_version: version,
                ..Default::default()
            },
            &[],
            &smart_name_payload(has_uid.then_some(7), has_guid),
        );

        assert!(
            parse.diagnostics.is_empty(),
            "version {version}: {:#?}",
            parse.diagnostics
        );
        let v = &parse.entries[0].value;
        assert_eq!(
            v["@struct"].as_str(),
            Some("SmartName"),
            "version {version}"
        );
        assert_eq!(
            v["display_name"].as_str(),
            Some("Idle"),
            "version {version}"
        );
        assert_eq!(v["uid"].as_i64(), has_uid.then_some(7), "version {version}");
    }
}

#[test]
fn smart_name_with_an_invalid_name_cannot_be_a_decoded_value() {
    let mut payload = smart_name_payload(Some(7), true);
    put_i32(&mut payload, 0, 999);
    let parsed = parse_anim_struct_value(
        "SmartName",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        SerializationPolicy::default(),
        &[],
        &payload,
    );
    assert!(parsed.entries[0].value.is_opaque());
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|d| d.message.contains("invalid FName"))
    );
}

#[test]
fn smart_name_truncated_before_its_guid_fails() {
    let parse = parse_anim_struct_value(
        "SmartName",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        SerializationPolicy::default(),
        &[],
        &smart_name_payload(Some(7), false),
    );

    assert!(parse.entries[0].value.is_opaque());
}

fn attribute_identifier_head(v: &mut Vec<u8>) {
    push_raw_name(v, 4); // Name
    push_raw_name(v, 5); // BoneName
    push_i32(v, 3); // BoneIndex
}

#[test]
fn animation_attribute_identifier_reads_an_inline_soft_path() {
    let mut payload = Vec::new();
    attribute_identifier_head(&mut payload);
    push_raw_name(&mut payload, 6); // pre-1007: one FName for the whole asset path
    push_i32(&mut payload, 0); // empty sub path
    let parse = parse_anim_struct_value(
        "AnimationAttributeIdentifier",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::LARGE_WORLD_COORDINATES,
        SerializationPolicy::default(),
        &[],
        &payload,
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["name"].as_str(), Some("Idle"));
    assert_eq!(v["bone_name"].as_str(), Some("Spine"));
    assert_eq!(v["bone_index"].as_i64(), Some(3));
    assert_eq!(
        v["script_struct_path"]["asset_path"].as_str(),
        Some("/Script/Engine.FloatAnimationAttribute")
    );
}

#[test]
fn animation_attribute_identifier_reads_a_soft_path_list_index() {
    let mut payload = Vec::new();
    attribute_identifier_head(&mut payload);
    push_i32(&mut payload, 0); // index into the package's soft object path list
    let paths = [crate::structured_value::json!({
        "asset_path": "/Script/Engine.FloatAnimationAttribute"
    })];
    let parse = parse_anim_struct_value(
        "AnimationAttributeIdentifier",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::DATA_RESOURCES,
        SerializationPolicy::default(),
        &paths,
        &payload,
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    assert_eq!(
        parse.entries[0].value["script_struct_path"]["asset_path"].as_str(),
        Some("/Script/Engine.FloatAnimationAttribute")
    );
}

fn push_float_attribute_block(v: &mut Vec<u8>, value: f32) {
    push_raw_name(v, 9); // Value
    push_raw_name(v, 10); // FloatProperty
    push_i32(v, 0);
    push_i32(v, 4);
    v.push(0);
    push_f32(v, value);
    push_raw_name(v, 3); // None
}

fn push_float_attribute_path(v: &mut Vec<u8>) {
    push_raw_name(v, 7); // /Script/Engine
    push_raw_name(v, 8); // FloatAnimationAttribute
    push_i32(v, 0); // empty sub path
}

fn attribute_curve_payload() -> Vec<u8> {
    let mut v = Vec::new();
    push_i32(&mut v, 2);
    push_f32(&mut v, 0.5);
    push_f32(&mut v, 1.5);
    push_float_attribute_path(&mut v);
    push_float_attribute_block(&mut v, 2.0);
    push_float_attribute_block(&mut v, 4.0);
    v
}

#[test]
fn attribute_curve_reads_a_tagged_value_per_key() {
    let parse = parse_anim_struct_value(
        "AttributeCurve",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        SerializationPolicy::default(),
        &[],
        &attribute_curve_payload(),
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["@struct"].as_str(), Some("AttributeCurve"));
    assert_eq!(
        v["script_struct"]["asset_path"].as_str(),
        Some("/Script/Engine.FloatAnimationAttribute")
    );
    assert_eq!(v["keys"][0]["time"].as_f64(), Some(0.5));
    assert_eq!(
        v["keys"][0]["value"]["@struct"].as_str(),
        Some("FloatAnimationAttribute")
    );
    assert_eq!(
        v["keys"][0]["value"]["properties"][0]["value"].as_f64(),
        Some(2.0)
    );
    assert_eq!(v["keys"][1]["time"].as_f64(), Some(1.5));
    assert_eq!(
        v["keys"][1]["value"]["properties"][0]["value"].as_f64(),
        Some(4.0)
    );
}

#[test]
fn attribute_curve_with_a_null_path_has_keys_and_no_values() {
    let mut payload = Vec::new();
    push_i32(&mut payload, 2);
    push_f32(&mut payload, 0.5);
    push_f32(&mut payload, 1.5);
    push_raw_name(&mut payload, 3); // package None
    push_raw_name(&mut payload, 3); // asset None
    push_i32(&mut payload, 0);
    let parse = parse_anim_struct_value(
        "AttributeCurve",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        SerializationPolicy::default(),
        &[],
        &payload,
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["keys"].as_array().unwrap().len(), 2);
    assert!(v["keys"][0]["value"].is_null());
    assert!(v["keys"][1]["value"].is_null());
}

#[test]
fn attribute_curve_with_a_truncated_second_value_fails() {
    let mut payload = attribute_curve_payload();
    payload.truncate(payload.len() - 6); // cut into the second block's value
    let parse = parse_anim_struct_value(
        "AttributeCurve",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        SerializationPolicy::default(),
        &[],
        &payload,
    );

    assert!(parse.entries[0].value.is_opaque());
}

#[test]
fn a_legacy_attribute_curves_map_decodes_end_to_end() {
    let ue5 = 1009;
    let names = anim_names("unused");
    let mut payload = Vec::new();
    push_i32(&mut payload, 0); // NumToRemove
    push_i32(&mut payload, 1); // Num
    // Key: FAnimationAttributeIdentifier with a two-name soft path (>= 1007).
    attribute_identifier_head(&mut payload);
    push_float_attribute_path(&mut payload);
    // Value: FAttributeCurve with one key whose value is a legacy tagged block.
    push_i32(&mut payload, 1);
    push_f32(&mut payload, 0.25);
    push_float_attribute_path(&mut payload);
    push_legacy_tag_header(&mut payload, 9, 10, 4); // Value: FloatProperty
    push_legacy_tag_tail(&mut payload, ue5);
    push_f32(&mut payload, 3.0);
    push_raw_name(&mut payload, 3); // None

    let mut d = Vec::new();
    push_legacy_tag_header(&mut d, 14, 13, payload.len() as i32); // AttributeCurves: MapProperty
    push_raw_name(&mut d, 1); // key type StructProperty (no struct name)
    push_raw_name(&mut d, 1); // value type StructProperty (no struct name)
    d.push(0); // HasPropertyGuid
    d.extend_from_slice(&payload);
    push_raw_name(&mut d, 3);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: ue5,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&d);

    let parse = parse_properties_report(&mut reader, &ctx, d.len() as u64, "/test");

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let entry = &parse.entries[0].value[0];
    assert_eq!(entry["key"]["name"].as_str(), Some("Idle"));
    assert_eq!(
        entry["value"]["keys"][0]["value"]["properties"][0]["value"].as_f64(),
        Some(3.0)
    );
}

// ---- Remaining native structs and material-input gates -------------------------

/// `Foo: IntProperty = value` as a complete-type-name tagged block ending in `None`.
fn push_foo_block(v: &mut Vec<u8>, value: i32) {
    push_raw_name(v, 11); // Foo
    push_raw_name(v, 12); // IntProperty
    push_i32(v, 0);
    push_i32(v, 4);
    v.push(0);
    push_i32(v, value);
    push_raw_name(v, 3); // None
}

fn parse_flagged_struct(
    struct_name: &str,
    serialization: SerializationPolicy,
    value: &[u8],
) -> PropertyParse {
    parse_anim_struct_value(
        struct_name,
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        serialization,
        &[],
        value,
    )
}

#[test]
fn nav_agent_selector_reads_its_packed_bits() {
    let parse = parse_flagged_struct(
        "NavAgentSelector",
        SerializationPolicy::default(),
        &0x0000_0005u32.to_le_bytes(),
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["@struct"].as_str(), Some("NavAgentSelector"));
    assert_eq!(v["packed_bits"].as_u64(), Some(5));
}

#[test]
fn nav_agent_selector_truncation_fails() {
    let parse = parse_flagged_struct("NavAgentSelector", SerializationPolicy::default(), &[1, 0]);

    assert!(parse.entries[0].value.is_opaque());
}

fn nanite_policy(fortnite_release_version: i32) -> SerializationPolicy {
    SerializationPolicy {
        fortnite_release_version,
        ..Default::default()
    }
}

#[test]
fn material_override_nanite_reads_the_legacy_layout_below_version_11() {
    let mut payload = Vec::new();
    push_float_attribute_path(&mut payload); // OverrideMaterialRef, two-name form at 1009
    push_i32(&mut payload, 1); // bEnableOverride
    push_i32(&mut payload, -3); // OverrideMaterial
    let below =
        crate::version::FFortniteReleaseBranchCustomObjectVersion::NaniteMaterialOverrideUsesEditorOnly - 1;
    for version in [below, -1] {
        let parse = parse_anim_struct_value(
            "MaterialOverrideNanite",
            crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            crate::version::ue5::DATA_RESOURCES,
            nanite_policy(version),
            &[],
            &payload,
        );

        assert!(
            parse.diagnostics.is_empty(),
            "version {version}: {:#?}",
            parse.diagnostics
        );
        let v = &parse.entries[0].value;
        assert_eq!(v["@struct"].as_str(), Some("MaterialOverrideNanite"));
        assert_eq!(v["enable_override"].as_bool(), Some(true));
        assert_eq!(
            v["override_material_ref"]["asset_path"].as_str(),
            Some("/Script/Engine.FloatAnimationAttribute")
        );
    }
}

#[test]
fn material_override_nanite_reads_a_flag_and_a_tagged_block_from_version_11() {
    let at = crate::version::FFortniteReleaseBranchCustomObjectVersion::NaniteMaterialOverrideUsesEditorOnly;

    let mut editor = Vec::new();
    push_i32(&mut editor, 0); // bSerializeAsCookedData
    push_foo_block(&mut editor, 5);
    let parse = parse_flagged_struct("MaterialOverrideNanite", nanite_policy(at), &editor);
    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["cooked"].as_bool(), Some(false));
    assert!(v.get("override_material").is_none());
    assert_eq!(v["properties"][0]["value"].as_i64(), Some(5));

    let mut cooked = Vec::new();
    push_i32(&mut cooked, 1);
    push_i32(&mut cooked, -3); // OverrideMaterial
    push_foo_block(&mut cooked, 6);
    let parse = parse_flagged_struct("MaterialOverrideNanite", nanite_policy(at), &cooked);
    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["cooked"].as_bool(), Some(true));
    assert!(v.as_object().unwrap().contains_key("override_material"));
    assert_eq!(v["properties"][0]["value"].as_i64(), Some(6));
}

fn font_policy(editor_version: i32) -> SerializationPolicy {
    SerializationPolicy {
        editor_version,
        ..Default::default()
    }
}

#[test]
fn font_data_is_tagged_below_added_font_face_assets() {
    let mut block = Vec::new();
    push_foo_block(&mut block, 5);
    for version in [
        crate::version::FEditorObjectVersion::AddedFontFaceAssets - 1,
        -1,
    ] {
        let parse = parse_flagged_struct("FontData", font_policy(version), &block);

        assert!(
            parse.diagnostics.is_empty(),
            "version {version}: {:#?}",
            parse.diagnostics
        );
        let v = &parse.entries[0].value;
        assert_eq!(v["@struct"].as_str(), Some("FontData"));
        assert_eq!(v["properties"][0]["value"].as_i64(), Some(5));
    }
}

#[test]
fn font_data_reads_the_cooked_flag_then_a_tagged_block() {
    let at = crate::version::FEditorObjectVersion::AddedFontFaceAssets;
    let mut uncooked = Vec::new();
    push_i32(&mut uncooked, 0);
    push_foo_block(&mut uncooked, 5);
    let parse = parse_flagged_struct("FontData", font_policy(at), &uncooked);
    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["@struct"].as_str(), Some("FontData"));
    assert_eq!(v["properties"][0]["value"].as_i64(), Some(5));

    let mut cooked = Vec::new();
    push_i32(&mut cooked, 1);
    cooked.extend_from_slice(&[0; 8]);
    let parse = parse_flagged_struct("FontData", font_policy(at), &cooked);
    let opaque = parse.entries[0].value.as_opaque().expect("falls back");
    assert!(
        opaque
            .message
            .contains("cooked FFontData payload in an editor package"),
        "{}",
        opaque.message
    );
}

#[test]
fn a_none_locator_fragment_is_empty() {
    let mut payload = Vec::new();
    push_raw_name(&mut payload, 3); // None
    let parse = parse_flagged_struct(
        "UniversalObjectLocatorFragment",
        SerializationPolicy::default(),
        &payload,
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(
        v["@struct"].as_str(),
        Some("UniversalObjectLocatorFragment")
    );
    assert!(v["fragment_type"].is_null());
}

#[test]
fn a_locator_fragment_reads_its_tagged_payload() {
    let mut payload = Vec::new();
    push_raw_name(&mut payload, 17); // ActorLocator
    push_foo_block(&mut payload, 5);
    let parse = parse_flagged_struct(
        "UniversalObjectLocatorFragment",
        SerializationPolicy::default(),
        &payload,
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["fragment_type"].as_str(), Some("ActorLocator"));
    assert_eq!(v["payload"]["properties"][0]["value"].as_i64(), Some(5));
}

#[test]
fn a_locator_fragment_with_a_non_tagged_payload_falls_back_naming_its_type() {
    let mut payload = Vec::new();
    push_raw_name(&mut payload, 17); // ActorLocator
    payload.extend_from_slice(&[0xFF; 12]);
    let parse = parse_flagged_struct(
        "UniversalObjectLocatorFragment",
        SerializationPolicy::default(),
        &payload,
    );

    let opaque = parse.entries[0].value.as_opaque().expect("falls back");
    assert!(
        opaque.message.contains("ActorLocator"),
        "{}",
        opaque.message
    );
}

#[test]
fn an_array_of_locator_fragments_decodes_every_fragment() {
    let mut payload = Vec::new();
    push_i32(&mut payload, 2);
    push_raw_name(&mut payload, 17); // ActorLocator
    push_foo_block(&mut payload, 5);
    push_raw_name(&mut payload, 3); // an empty fragment
    let names = anim_names("UniversalObjectLocatorFragment");
    let mut d = Vec::new();
    push_raw_name(&mut d, 0); // Prop
    push_raw_name(&mut d, 18); // ArrayProperty
    push_i32(&mut d, 1);
    push_raw_name(&mut d, 1); // StructProperty
    push_i32(&mut d, 1);
    push_raw_name(&mut d, 2); // UniversalObjectLocatorFragment
    push_i32(&mut d, 0);
    push_i32(&mut d, payload.len() as i32);
    d.push(0x08);
    d.extend_from_slice(&payload);
    push_raw_name(&mut d, 3);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&d);

    let parse = parse_properties_report(&mut reader, &ctx, d.len() as u64, "/test");

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v[0]["fragment_type"].as_str(), Some("ActorLocator"));
    assert_eq!(v[0]["payload"]["properties"][0]["value"].as_i64(), Some(5));
    assert!(v[1]["fragment_type"].is_null());
}

fn material_input_policy(core: i32, framework: i32) -> SerializationPolicy {
    SerializationPolicy {
        core_object_version: core,
        framework_object_version: framework,
        ..Default::default()
    }
}

#[test]
fn material_inputs_are_tagged_below_core_material_input_native_serialize() {
    let mut block = Vec::new();
    push_legacy_tag_header(&mut block, 19, 20, 4); // Expression: ObjectProperty
    push_legacy_tag_tail(&mut block, 1009);
    push_i32(&mut block, 7);
    push_raw_name(&mut block, 3); // None
    let parse = parse_anim_struct_value(
        "ShadingModelMaterialInput",
        crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        crate::version::ue5::DATA_RESOURCES,
        material_input_policy(
            crate::version::FCoreObjectVersion::MaterialInputNativeSerialize - 1,
            crate::version::FFrameworkObjectVersion::PinsStoreFName,
        ),
        &[],
        &block,
    );

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["@struct"].as_str(), Some("ShadingModelMaterialInput"));
    assert_eq!(v["properties"][0]["name"].as_str(), Some("Expression"));
}

#[test]
fn material_input_name_is_an_fstring_below_pins_store_fname() {
    let build = |input_name: &dyn Fn(&mut Vec<u8>)| {
        let mut v = Vec::new();
        push_i32(&mut v, -5); // expression
        push_i32(&mut v, 1); // output index
        input_name(&mut v);
        for m in [1, 1, 0, 0, 0] {
            push_i32(&mut v, m);
        }
        push_i32(&mut v, 1); // use constant
        push_u32(&mut v, 9); // constant
        v
    };
    let core = crate::version::FCoreObjectVersion::MaterialInputNativeSerialize;
    let pins = crate::version::FFrameworkObjectVersion::PinsStoreFName;

    let as_string = build(&|v| push_fstring(v, "R"));
    let parse = parse_flagged_struct(
        "ShadingModelMaterialInput",
        material_input_policy(core, pins - 1),
        &as_string,
    );
    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["input_name"].as_str(), Some("R"));
    assert_eq!(v["constant"].as_u64(), Some(9));

    let as_name = build(&|v| push_raw_name(v, 4)); // Idle
    let parse = parse_flagged_struct(
        "ShadingModelMaterialInput",
        material_input_policy(core, pins),
        &as_name,
    );
    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    assert_eq!(parse.entries[0].value["input_name"].as_str(), Some("Idle"));

    // A package without the framework version reads -1: the FString layout.
    let parse = parse_flagged_struct(
        "ShadingModelMaterialInput",
        material_input_policy(core, -1),
        &as_string,
    );
    assert_eq!(parse.entries[0].value["input_name"].as_str(), Some("R"));
}

// ---- FontCharacter, CacheEventTrack and the Groom rest collection ----------------

fn push_font_character(v: &mut Vec<u8>, start_u: i32) {
    for value in [start_u, 2, 3, 4] {
        push_i32(v, value);
    }
    v.push(5); // TextureIndex
    push_i32(v, -6); // VerticalOffset
}

#[test]
fn font_character_array_decodes_in_a_legacy_package() {
    let names = NameMap {
        names: [
            "Characters",
            "ArrayProperty",
            "StructProperty",
            "FontCharacter",
            "None",
        ]
        .map(str::to_string)
        .to_vec(),
    };
    let ue5 = crate::version::ue5::LARGE_WORLD_COORDINATES;
    let mut elements = Vec::new();
    push_font_character(&mut elements, 1);
    push_font_character(&mut elements, 7);
    let mut payload = Vec::new();
    push_i32(&mut payload, 2);
    push_legacy_tag_header(&mut payload, 0, 2, elements.len() as i32);
    push_raw_name(&mut payload, 3); // struct name
    push_guid(&mut payload, 0, 0, 0, 0);
    push_legacy_tag_tail(&mut payload, ue5);
    payload.extend_from_slice(&elements);
    let mut d = Vec::new();
    push_legacy_tag_header(&mut d, 0, 1, payload.len() as i32);
    push_raw_name(&mut d, 2); // inner type StructProperty
    push_legacy_tag_tail(&mut d, ue5);
    d.extend_from_slice(&payload);
    push_raw_name(&mut d, 4);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: ue5,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut r = Reader::new(&d);

    let parse = parse_properties_report(&mut r, &ctx, d.len() as u64, "/test");

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let items = parse.entries[0].value.as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[1]["@struct"].as_str(), Some("FontCharacter"));
    assert_eq!(items[1]["start_u"].as_i64(), Some(7));
    assert_eq!(items[1]["u_size"].as_i64(), Some(3));
    assert_eq!(items[1]["texture_index"].as_u64(), Some(5));
    assert_eq!(items[1]["vertical_offset"].as_i64(), Some(-6));
}

#[test]
fn font_character_decodes_as_a_flagged_struct_and_truncation_falls_back() {
    let names = NameMap {
        names: ["Prop", "StructProperty", "FontCharacter", "None"]
            .map(str::to_string)
            .to_vec(),
    };
    let mut value = Vec::new();
    push_font_character(&mut value, 9);
    let parse = parse_test_native_struct(&names, 2, 3, &value, SerializationPolicy::default());
    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    assert_eq!(parse.entries[0].value["start_u"].as_i64(), Some(9));
    assert_eq!(parse.entries[0].value["v_size"].as_i64(), Some(4));

    let parse = parse_test_native_struct(
        &names,
        2,
        3,
        &value[..value.len() - 1],
        SerializationPolicy::default(),
    );
    assert!(parse.entries[0].value.is_opaque());
}

fn chaos_names() -> NameMap {
    NameMap {
        names: [
            "Prop",            // 0
            "StructProperty",  // 1
            "CacheEventTrack", // 2
            "None",            // 3
            "Name",            // 4
            "NameProperty",    // 5
            "Struct",          // 6
            "ObjectProperty",  // 7
            "TimeStamps",      // 8
            "ArrayProperty",   // 9
            "FloatProperty",   // 10
            "Flag",            // 11
            "IntProperty",     // 12
            "Track",           // 13
        ]
        .map(str::to_string)
        .to_vec(),
    }
}

/// A track's tagged block (`Struct` is object index -1, named by the resolver),
/// followed by one `Flag` event block per entry of `events`.
fn cache_event_track(timestamps: Option<&[f32]>, with_struct: bool, events: &[i32]) -> Vec<u8> {
    let mut v = Vec::new();
    push_raw_name(&mut v, 4);
    push_raw_name(&mut v, 5);
    push_i32(&mut v, 0);
    push_i32(&mut v, 8);
    v.push(0);
    push_raw_name(&mut v, 13);
    if with_struct {
        push_raw_name(&mut v, 6);
        push_raw_name(&mut v, 7);
        push_i32(&mut v, 0);
        push_i32(&mut v, 4);
        v.push(0);
        push_i32(&mut v, -1);
    }
    if let Some(stamps) = timestamps {
        push_raw_name(&mut v, 8);
        push_raw_name(&mut v, 9);
        push_i32(&mut v, 1);
        push_raw_name(&mut v, 10);
        push_i32(&mut v, 0);
        push_i32(&mut v, 4 + 4 * stamps.len() as i32);
        v.push(0);
        push_i32(&mut v, stamps.len() as i32);
        for stamp in stamps {
            push_f32(&mut v, *stamp);
        }
    }
    push_raw_name(&mut v, 3);
    for event in events {
        push_raw_name(&mut v, 11);
        push_raw_name(&mut v, 12);
        push_i32(&mut v, 0);
        push_i32(&mut v, 4);
        v.push(0);
        push_i32(&mut v, *event);
        push_raw_name(&mut v, 3);
    }
    v
}

fn parse_cache_event_track(value: &[u8]) -> PropertyParse {
    let names = chaos_names();
    let data = build_struct_property(2, 3, value);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx: i32| match idx {
            0 => crate::DecodedValue::Null,
            _ => crate::structured_value::json!({
                "ref": "/Script/ChaosCaching.EnableStateEvent",
                "index": idx,
            }),
        },
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&data);
    parse_properties_report(&mut reader, &ctx, data.len() as u64, "/test")
}

#[test]
fn cache_event_track_reads_one_tagged_event_per_timestamp() {
    let parse = parse_cache_event_track(&cache_event_track(Some(&[0.5, 1.5]), true, &[7, 8]));

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let v = &parse.entries[0].value;
    assert_eq!(v["@struct"].as_str(), Some("CacheEventTrack"));
    let events = v["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["@struct"].as_str(), Some("EnableStateEvent"));
    assert_eq!(events[0]["properties"][0]["value"].as_i64(), Some(7));
    assert_eq!(events[1]["properties"][0]["value"].as_i64(), Some(8));
}

#[test]
fn cache_event_track_without_timestamps_has_no_events() {
    let parse = parse_cache_event_track(&cache_event_track(None, true, &[]));

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    assert_eq!(
        parse.entries[0].value["events"].as_array().unwrap().len(),
        0
    );
}

#[test]
fn cache_event_track_without_a_struct_reads_cache_event_base_events() {
    let parse = parse_cache_event_track(&cache_event_track(Some(&[0.5]), false, &[3]));

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    assert_eq!(
        parse.entries[0].value["events"][0]["@struct"].as_str(),
        Some("CacheEventBase")
    );
}

#[test]
fn cache_event_track_with_a_truncated_event_falls_back() {
    let mut payload = cache_event_track(Some(&[0.5, 1.5]), true, &[7, 8]);
    payload.truncate(payload.len() - 3);

    assert!(
        parse_cache_event_track(&payload).entries[0]
            .value
            .is_opaque()
    );
}

#[test]
fn legacy_event_tracks_decode_only_under_the_chaos_cache_class() {
    let names = NameMap {
        names: [
            "EventTracks",
            "MapProperty",
            "NameProperty",
            "StructProperty",
            "None",
            "Track",
            "TimeStamps",
            "ArrayProperty",
            "FloatProperty",
            "Flag",
            "IntProperty",
        ]
        .map(str::to_string)
        .to_vec(),
    };
    let ue5 = crate::version::ue5::LARGE_WORLD_COORDINATES;
    let mut payload = Vec::new();
    push_i32(&mut payload, 0); // NumToRemove
    push_i32(&mut payload, 1);
    push_raw_name(&mut payload, 5); // key
    // value: a track with one timestamp, then its one event block
    push_legacy_tag_header(&mut payload, 6, 7, 8);
    push_raw_name(&mut payload, 8); // inner type FloatProperty
    push_legacy_tag_tail(&mut payload, ue5);
    push_i32(&mut payload, 1);
    push_f32(&mut payload, 0.5);
    push_raw_name(&mut payload, 4);
    push_legacy_tag_header(&mut payload, 9, 10, 4);
    push_legacy_tag_tail(&mut payload, ue5);
    push_i32(&mut payload, 3);
    push_raw_name(&mut payload, 4);
    let mut d = Vec::new();
    push_legacy_tag_header(&mut d, 0, 1, payload.len() as i32);
    push_raw_name(&mut d, 2); // key type NameProperty
    push_raw_name(&mut d, 3); // value type StructProperty, no struct name
    d.push(0); // HasPropertyGuid
    d.extend_from_slice(&payload);
    push_raw_name(&mut d, 4);
    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|_idx: i32| crate::DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: SerializationPolicy::default(),
        file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: crate::version::ue5::LARGE_WORLD_COORDINATES,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let end = d.len() as u64;

    let mut r = Reader::new(&d);
    let owned = crate::property::parse_object_properties_report(
        &mut r,
        &ctx,
        end,
        "/properties",
        crate::property::BlockOwner::Class {
            name: "/Script/ChaosCaching.ChaosCache",
            reflected: None,
        },
    );
    assert!(owned.diagnostics.is_empty(), "{:#?}", owned.diagnostics);
    assert_eq!(
        owned.entries[0].value[0]["value"]["@struct"].as_str(),
        Some("CacheEventTrack")
    );

    let mut r = Reader::new(&d);
    let other = crate::property::parse_object_properties_report(
        &mut r,
        &ctx,
        end,
        "/properties",
        crate::property::BlockOwner::Class {
            name: "/Game/BP.BP_C",
            reflected: None,
        },
    );
    // Without the owner the value is an unnamed tagged struct that stops at the
    // track's own block, so the events are left undecoded.
    assert_ne!(
        other.entries[0].value[0]["value"]["@struct"].as_str(),
        Some("CacheEventTrack")
    );
    assert!(
        other
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "property_value_incomplete"),
        "{:#?}",
        other.diagnostics
    );
}

fn parse_groom_settings(collection: &[u8]) -> PropertyParse {
    let mut value = Vec::new();
    push_raw_name(&mut value, 3); // an empty tagged block
    value.extend_from_slice(collection);
    parse_flagged_struct(
        "GroomDataflowSettings",
        SerializationPolicy::default(),
        &value,
    )
}

#[test]
fn groom_rest_collection_without_groups_or_attributes_decodes_fully() {
    let mut collection = Vec::new();
    push_i32(&mut collection, 4); // Version
    push_i32(&mut collection, 0); // groups
    push_i32(&mut collection, 0); // attributes
    let parse = parse_groom_settings(&collection);

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let rest = &parse.entries[0].value["rest_collection"];
    assert_eq!(rest["version"].as_i64(), Some(4));
    assert_eq!(rest["attribute_count"].as_i64(), Some(0));
    assert!(rest.get("attributes").is_none());
}

#[test]
fn groom_rest_collection_reads_its_groups() {
    let mut collection = Vec::new();
    push_i32(&mut collection, 4);
    push_i32(&mut collection, 1);
    push_raw_name(&mut collection, 4); // Idle
    push_i32(&mut collection, 4); // ignored constant
    push_i32(&mut collection, 12); // Size
    push_i32(&mut collection, 0);
    let parse = parse_groom_settings(&collection);

    assert!(parse.diagnostics.is_empty(), "{:#?}", parse.diagnostics);
    let group = &parse.entries[0].value["rest_collection"]["groups"][0];
    assert_eq!(group["name"].as_str(), Some("Idle"));
    assert_eq!(group["size"].as_i64(), Some(12));
}

#[test]
fn groom_rest_collection_attributes_stay_an_opaque_payload_tail() {
    let mut collection = Vec::new();
    push_i32(&mut collection, 4);
    push_i32(&mut collection, 0);
    push_i32(&mut collection, 1); // attributes
    collection.extend_from_slice(&[0xAB; 10]);
    let parse = parse_groom_settings(&collection);

    let attributes = parse.entries[0].value["rest_collection"]["attributes"]
        .as_opaque()
        .expect("opaque attributes");
    assert_eq!(attributes.reason, OpaqueReason::PayloadTail);
    assert_eq!(attributes.byte_range.size, 10);
    assert_eq!(
        parse.entries[0].value["rest_collection"]["attribute_count"].as_i64(),
        Some(1)
    );
}

#[test]
fn groom_rest_collection_truncated_after_its_version_falls_back() {
    let parse = parse_groom_settings(&4i32.to_le_bytes());

    assert!(parse.entries[0].value.is_opaque());
}

// ---- Structs Unreal serializes natively that have no decoder ------------------

/// `ConcertByteArray` has `WithSerializer = true` in UE and no decoder here.
const UNDECODED_NATIVE_STRUCT: &str = "ConcertByteArray";

fn native_gap_names(struct_name: &str) -> NameMap {
    NameMap {
        names: ["Prop", "StructProperty", struct_name, "None"]
            .map(str::to_string)
            .to_vec(),
    }
}

fn fallback_codes(parse: &PropertyParse) -> Vec<&str> {
    parse
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect()
}

#[test]
fn an_undecoded_native_struct_is_named_before_and_after_tag_version_1012() {
    let names = native_gap_names(UNDECODED_NATIVE_STRUCT);
    let payload = [0xFFu8; 16];
    let legacy = parse_native_struct_at(&names, 2, 3, &payload, 1004);
    let flagged = parse_test_native_struct(&names, 2, 3, &payload, SerializationPolicy::default());

    for (label, parse) in [("legacy", legacy), ("flagged", flagged)] {
        assert_eq!(
            fallback_codes(&parse),
            ["native_struct_undecoded"],
            "{label}: {:#?}",
            parse.diagnostics
        );
        let opaque = parse.entries[0].value.as_opaque().expect(label);
        assert_eq!(
            opaque.reason,
            OpaqueReason::NativeSerializerUndecoded,
            "{label}"
        );
        assert_eq!(
            opaque.type_name.as_deref(),
            Some(UNDECODED_NATIVE_STRUCT),
            "{label}"
        );
        assert_eq!(opaque.byte_range.size, 16, "{label}");
    }
}

#[test]
fn a_struct_outside_the_inventory_falls_back_generically_unless_the_tag_flags_it_native() {
    let names = native_gap_names("NoSuchStruct");
    let payload = [0xFFu8; 16];
    let legacy = parse_native_struct_at(&names, 2, 3, &payload, 1004);
    let flagged = parse_test_native_struct(&names, 2, 3, &payload, SerializationPolicy::default());

    assert_eq!(fallback_codes(&legacy), ["property_value_fallback"]);
    let opaque = legacy.entries[0].value.as_opaque().expect("legacy");
    assert_eq!(opaque.reason, OpaqueReason::UndecodedValue);

    // The native flag in the tag proves UE wrote the struct with its own serializer,
    // whether or not the generated inventory lists it.
    assert_eq!(fallback_codes(&flagged), ["native_struct_undecoded"]);
    let opaque = flagged.entries[0].value.as_opaque().expect("flagged");
    assert_eq!(opaque.reason, OpaqueReason::NativeSerializerUndecoded);
    assert_eq!(opaque.type_name.as_deref(), Some("NoSuchStruct"));
}

#[test]
fn a_decoder_that_declines_this_version_is_not_a_missing_decoder() {
    // `FontData` is decoded from `FEditorObjectVersion::AddedFontFaceAssets`; below
    // it UE writes it tagged, the decoder declines, and a payload that is not a
    // tagged block is a failed decode, not an undecoded native struct.
    let names = native_gap_names("FontData");
    let parse = parse_native_struct_at(&names, 2, 3, &[0xFFu8; 16], 1004);

    assert_eq!(fallback_codes(&parse), ["property_value_fallback"]);
    assert_eq!(
        parse.entries[0].value.as_opaque().unwrap().reason,
        OpaqueReason::UndecodedValue
    );
}

#[test]
fn a_native_struct_whose_decoder_fails_still_falls_back_generically() {
    // `Guid` is in the native inventory and cc-uax decodes it; a truncated value is
    // a decoder failure, not a missing decoder.
    let names = native_gap_names("Guid");
    let parse =
        parse_test_native_struct(&names, 2, 3, &[1, 2, 3, 4], SerializationPolicy::default());

    assert_eq!(fallback_codes(&parse), ["property_value_fallback"]);
    assert_eq!(
        parse.entries[0].value.as_opaque().unwrap().reason,
        OpaqueReason::UndecodedValue
    );
}
