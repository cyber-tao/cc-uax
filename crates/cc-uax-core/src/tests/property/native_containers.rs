use super::super::common::*;
use crate::name::NameMap;
use crate::pin::PinSerCtx;
use crate::property::{ParseCtx, PropertyParse, parse_properties_report};
use crate::reader::Reader;
use crate::structured_value::Value;
use crate::version::{
    FFortniteReleaseBranchCustomObjectVersion, FInstancedStructCustomVersion,
    FPropertyBagCustomVersion, FStateTreeInstanceStorageCustomVersion, SerializationPolicy, ue4,
    ue5,
};

#[derive(Clone, Copy, Debug)]
enum Shape {
    Property,
    Array,
    MapKey,
    MapValue,
}

struct Case {
    name: &'static str,
    policy: SerializationPolicy,
    values: [Vec<u8>; 2],
}

fn tagged_value(value: i32) -> Vec<u8> {
    let mut out = Vec::new();
    push_raw_name(&mut out, 7);
    push_raw_name(&mut out, 6);
    push_i32(&mut out, 0);
    push_i32(&mut out, 4);
    out.push(0);
    push_i32(&mut out, value);
    push_raw_name(&mut out, 0);
    out
}

fn instanced_value(value: i32, container: bool) -> Vec<u8> {
    let tagged = tagged_value(value);
    let mut out = Vec::new();
    if container {
        out.push(0);
        push_i32(&mut out, 1);
    }
    push_i32(&mut out, -1);
    push_i32(&mut out, tagged.len() as i32);
    out.extend(tagged);
    out
}

fn bag_value(value: i32) -> Vec<u8> {
    let tagged = tagged_value(value);
    let mut out = Vec::new();
    push_i32(&mut out, 1);
    push_i32(&mut out, 1);
    push_i32(&mut out, 0);
    out.extend([0u8; 16]);
    push_raw_name(&mut out, 7);
    out.push(3);
    out.push(0);
    push_i32(&mut out, 0);
    push_i32(&mut out, tagged.len() as i32);
    out.extend(tagged);
    out
}

fn pcg_value(seed: i32) -> Vec<u8> {
    let mut out = vec![1 << 5];
    for value in [0.0f64, 0.0, 0.0, 1.0, 1.0, 2.0, 3.0, 1.0, 1.0, 1.0] {
        out.extend(value.to_le_bytes());
    }
    push_i32(&mut out, seed);
    out
}

fn pcg_array_value(seed: i32) -> Vec<u8> {
    let mut out = Vec::new();
    push_i32(&mut out, 1);
    for width in [80, 4, 24, 24, 32, 4, 4, 8] {
        push_i32(&mut out, 1);
        out.extend(vec![0u8; width]);
        if width == 4 {
            let offset = out.len() - width;
            out[offset..].copy_from_slice(&seed.to_le_bytes());
        }
        push_i32(&mut out, 0);
    }
    out
}

fn cases() -> Vec<Case> {
    let mut cases = vec![
        Case {
            name: "InstancedStruct",
            policy: SerializationPolicy {
                instanced_struct_version: FInstancedStructCustomVersion::CustomVersionAdded,
                ..Default::default()
            },
            values: [instanced_value(17, false), instanced_value(29, false)],
        },
        Case {
            name: "InstancedStructContainer",
            policy: SerializationPolicy::default(),
            values: [instanced_value(17, true), instanced_value(29, true)],
        },
        Case {
            name: "PCGPoint",
            policy: SerializationPolicy {
                fortnite_release_version:
                    FFortniteReleaseBranchCustomObjectVersion::PCGPointStructuredSerializer,
                ..Default::default()
            },
            values: [pcg_value(17), pcg_value(29)],
        },
        Case {
            name: "PCGPointArray",
            policy: SerializationPolicy::default(),
            values: [pcg_array_value(17), pcg_array_value(29)],
        },
    ];
    for name in ["InstancedPropertyBag", "RigVMPropertyBag"] {
        cases.push(Case {
            name,
            policy: SerializationPolicy {
                property_bag_version: FPropertyBagCustomVersion::MetaClass,
                ..Default::default()
            },
            values: [bag_value(17), bag_value(29)],
        });
    }
    for name in [
        "PCGPoint",
        "StateTreeInstanceData",
        "StateTreeInstanceStorage",
    ] {
        cases.push(Case {
            name,
            policy: SerializationPolicy::default(),
            values: [tagged_value(17), tagged_value(29)],
        });
    }
    cases.push(Case {
        name: "StateTreeInstanceData",
        policy: SerializationPolicy {
            state_tree_instance_storage_version:
                FStateTreeInstanceStorageCustomVersion::AddedCustomSerialization,
            ..Default::default()
        },
        values: [tagged_value(17), tagged_value(29)],
    });
    cases
}

fn parse(case: &Case, shape: Shape, payload: &[u8]) -> PropertyParse {
    let names = NameMap {
        names: [
            "None",
            "Data",
            "StructProperty",
            case.name,
            "ArrayProperty",
            "MapProperty",
            "IntProperty",
            "Inner",
            "After",
        ]
        .map(str::to_owned)
        .to_vec(),
    };
    let mut data = Vec::new();
    push_raw_name(&mut data, 1);
    let type_node = |data: &mut Vec<u8>, name: i32, children: i32| {
        push_raw_name(data, name);
        push_i32(data, children);
    };
    match shape {
        Shape::Property => {}
        Shape::Array => type_node(&mut data, 4, 1),
        Shape::MapKey => type_node(&mut data, 5, 2),
        Shape::MapValue => {
            type_node(&mut data, 5, 2);
            type_node(&mut data, 6, 0);
        }
    }
    type_node(&mut data, 2, 1);
    type_node(&mut data, 3, 0);
    if matches!(shape, Shape::MapKey) {
        type_node(&mut data, 6, 0);
    }
    push_i32(&mut data, payload.len() as i32);
    data.push(0x08);
    data.extend_from_slice(payload);
    push_raw_name(&mut data, 8);
    type_node(&mut data, 6, 0);
    push_i32(&mut data, 4);
    data.push(0);
    push_i32(&mut data, 999);
    push_raw_name(&mut data, 0);

    let ctx = ParseCtx {
        names: &names,
        resolve_object: &|idx| crate::structured_value::json!({ "index": idx }),
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization: case.policy,
        file_version_ue4: ue4::VER_UE4_AUTOMATIC_VERSION,
        file_version_ue5: ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    };
    let mut reader = Reader::new(&data);
    let parsed = parse_properties_report(&mut reader, &ctx, data.len() as u64, "/test");
    assert_eq!(reader.pos(), data.len() as u64);
    assert_eq!(parsed.entries.len(), 2, "{} {shape:?}", case.name);
    assert_eq!(parsed.entries[1].value.as_i64(), Some(999));
    parsed
}

fn container_payload(values: &[Vec<u8>; 2], shape: Shape) -> Vec<u8> {
    let mut out = Vec::new();
    if matches!(shape, Shape::MapKey | Shape::MapValue) {
        push_i32(&mut out, 0);
    }
    push_i32(&mut out, 2);
    for (index, value) in values.iter().enumerate() {
        if matches!(shape, Shape::MapValue) {
            push_i32(&mut out, index as i32);
        }
        out.extend_from_slice(value);
        if matches!(shape, Shape::MapKey) {
            push_i32(&mut out, index as i32);
        }
    }
    out
}

fn marker(value: &Value) -> Option<i64> {
    value["seed"]
        .as_i64()
        .or_else(|| value["seed"]["default"].as_i64())
        .or_else(|| {
            let value = if value.get("storage").is_some() {
                &value["storage"]
            } else if value.get("items").is_some() {
                &value["items"][0]
            } else {
                value
            };
            value["properties"][0]["value"].as_i64()
        })
}

#[test]
fn empty_native_elements_leave_following_elements_readable() {
    for (name, policy, empty, full) in [
        (
            "InstancedStruct",
            SerializationPolicy {
                instanced_struct_version: FInstancedStructCustomVersion::CustomVersionAdded,
                ..Default::default()
            },
            vec![0; 8],
            instanced_value(29, false),
        ),
        (
            "InstancedStructContainer",
            SerializationPolicy::default(),
            vec![0; 5],
            instanced_value(29, true),
        ),
        (
            "InstancedPropertyBag",
            SerializationPolicy {
                property_bag_version: FPropertyBagCustomVersion::MetaClass,
                ..Default::default()
            },
            vec![0; 4],
            bag_value(29),
        ),
    ] {
        let case = Case {
            name,
            policy,
            values: [empty, full],
        };
        let parsed = parse(
            &case,
            Shape::Array,
            &container_payload(&case.values, Shape::Array),
        );
        assert!(
            parsed.diagnostics.is_empty(),
            "{name}: {:?}",
            parsed.diagnostics
        );
        assert_eq!(parsed.entries[0].value.as_array().unwrap().len(), 2);
        assert_eq!(marker(&parsed.entries[0].value[1]), Some(29));
    }
}

#[test]
fn native_container_elements_stop_at_their_own_end() {
    for case in cases() {
        let expected: Vec<Value> = case
            .values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let parsed = parse(&case, Shape::Property, value);
                assert!(
                    parsed.diagnostics.is_empty(),
                    "{}: {:?}",
                    case.name,
                    parsed.diagnostics
                );
                let decoded = parsed.entries[0].value.clone();
                assert_eq!(marker(&decoded), Some([17, 29][index]), "{}", case.name);
                decoded
            })
            .collect();
        for shape in [Shape::Array, Shape::MapKey, Shape::MapValue] {
            let parsed = parse(&case, shape, &container_payload(&case.values, shape));
            assert!(
                parsed.diagnostics.is_empty(),
                "{} {shape:?}: {:?}",
                case.name,
                parsed.diagnostics
            );
            let elements = parsed.entries[0]
                .value
                .as_array()
                .expect("decoded container");
            assert_eq!(elements.len(), 2);
            for (index, element) in elements.iter().enumerate() {
                let decoded = match shape {
                    Shape::MapKey => &element["key"],
                    Shape::MapValue => &element["value"],
                    _ => element,
                };
                assert_eq!(
                    decoded, &expected[index],
                    "{} {shape:?} element {index}",
                    case.name
                );
            }
        }
    }
}

#[test]
fn native_container_truncation_does_not_consume_the_next_property() {
    for case in cases() {
        for shape in [Shape::Property, Shape::Array, Shape::MapValue] {
            let mut payload = if matches!(shape, Shape::Property) {
                case.values[0].clone()
            } else {
                container_payload(&case.values, shape)
            };
            payload.pop();
            let parsed = parse(&case, shape, &payload);
            assert!(
                !parsed.diagnostics.is_empty()
                    || parsed.entries[0].value.get("serialized_data").is_some(),
                "{} {shape:?} accepted truncation: {:?}",
                case.name,
                parsed.entries
            );
        }
    }
}

#[test]
fn standalone_native_structs_still_report_unconsumed_bytes() {
    for case in cases() {
        let mut payload = case.values[0].clone();
        payload.push(0xaa);
        let parsed = parse(&case, Shape::Property, &payload);
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_str() == "property_value_incomplete"),
            "{} lost its whole-property end check: {:?}",
            case.name,
            parsed.diagnostics
        );
    }
}

#[test]
fn unknown_property_bag_element_boundaries_keep_the_whole_container_opaque() {
    let case = Case {
        name: "InstancedPropertyBag",
        policy: SerializationPolicy {
            property_bag_version: FPropertyBagCustomVersion::LatestVersion + 1,
            ..Default::default()
        },
        values: [bag_value(17), bag_value(29)],
    };
    for shape in [Shape::Array, Shape::MapKey, Shape::MapValue] {
        let parsed = parse(&case, shape, &container_payload(&case.values, shape));
        assert!(parsed.entries[0].value.is_opaque());
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("element boundary is unknown"))
        );
    }
    let parsed = parse(&case, Shape::Property, &case.values[0]);
    assert!(parsed.entries[0].value["serialized_data"].is_opaque());
}
