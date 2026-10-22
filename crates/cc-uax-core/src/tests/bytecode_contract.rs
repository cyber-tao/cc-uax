use crate::{ScriptBytecodeInfo, ScriptBytecodeOperation};
use serde_json_crate::{Value, json};

fn operation(opcode: &str, offset: u64, operand: Value) -> Value {
    json!({
        "serialized_offset": offset,
        "vm_offset": offset,
        "serialized_end_offset": offset + 9,
        "vm_end_offset": offset + 9,
        "depth": 0,
        "opcode": opcode,
        "opcode_value": 0,
        "complete": true,
        "operands": [operand]
    })
}

fn operand(value: Value) -> Value {
    let mut result = json!({
        "serialized_offset": 1,
        "vm_offset": 1,
        "serialized_end_offset": 9,
        "vm_end_offset": 9
    });
    result
        .as_object_mut()
        .unwrap()
        .extend(value.as_object().unwrap().clone());
    result
}

#[test]
fn typed_bytecode_operand_json_preserves_exact_values_and_property_variants() {
    let input = json!([
        operation(
            "EX_LocalVariable",
            0,
            operand(json!({
                "kind": "property_reference", "representation": "field_path",
                "path": ["Temp", "Value"], "owner_index": -1,
                "owner": "/Script/Engine.Actor"
            }))
        ),
        operation(
            "EX_LocalVariable",
            9,
            operand(json!({
                "kind": "property_reference", "representation": "legacy_object",
                "package_index": 4, "target": "BP_C.Temp"
            }))
        ),
        operation(
            "EX_UInt64Const",
            18,
            operand(json!({
                "kind": "integer", "signed": false, "bits": 64,
                "value": "18446744073709551615", "role": "constant"
            }))
        ),
        operation(
            "EX_DoubleConst",
            27,
            operand(json!({
                "kind": "float", "bits": 64, "value": "NaN",
                "raw_bits": "7ff8000000001234"
            }))
        ),
        operation(
            "EX_FloatConst",
            36,
            operand(json!({
                "kind": "float", "bits": 32, "value": "-0",
                "raw_bits": "80000000"
            }))
        )
    ]);
    let typed: Vec<ScriptBytecodeOperation> = serde_json_crate::from_value(input.clone()).unwrap();
    assert_eq!(serde_json_crate::to_value(&typed).unwrap(), input);
    let encoded = serde_json_crate::to_string(&typed).unwrap();
    assert!(encoded.contains("18446744073709551615"));
    let decoded: Vec<ScriptBytecodeOperation> = serde_json_crate::from_str(&encoded).unwrap();
    assert_eq!(typed, decoded);
}

fn code(values: &[i32]) -> ScriptBytecodeInfo {
    let operations: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            serde_json_crate::from_value(operation(
                "EX_IntConst",
                index as u64 * 5,
                operand(json!({
                    "kind": "integer", "signed": true, "bits": 32,
                    "value": value.to_string(), "role": "constant"
                })),
            ))
            .unwrap()
        })
        .collect();
    ScriptBytecodeInfo {
        buffer_size: values.len() as u32 * 5,
        serialized_size: values.len() as u32 * 5,
        undecoded_reason: None,
        expressions: values.len(),
        opcodes: [("EX_IntConst".into(), values.len())].into(),
        references: Vec::new(),
        operations: Some(operations),
    }
}

#[test]
fn same_histogram_different_constants_or_order_remain_distinct_after_json_roundtrip() {
    let first = code(&[3713, 3483]);
    let reordered = code(&[3483, 3713]);
    let changed = code(&[3713, 3232]);
    for other in [&reordered, &changed] {
        assert_eq!(first.buffer_size, other.buffer_size);
        assert_eq!(first.opcodes, other.opcodes);
        assert_eq!(first.references, other.references);
        assert_ne!(first.operations, other.operations);
        let first_json = serde_json_crate::to_string(&first).unwrap();
        let other_json = serde_json_crate::to_string(other).unwrap();
        assert_ne!(first_json, other_json);
        let first_roundtrip: ScriptBytecodeInfo = serde_json_crate::from_str(&first_json).unwrap();
        let other_roundtrip: ScriptBytecodeInfo = serde_json_crate::from_str(&other_json).unwrap();
        assert_ne!(first_roundtrip.operations, other_roundtrip.operations);
    }
}

#[test]
fn omitted_operation_capture_is_distinct_from_an_explicit_empty_stream() {
    let mut summary = code(&[]);
    summary.operations = None;
    let json = serde_json_crate::to_value(&summary).unwrap();
    assert!(json.get("operations").is_none());
    let restored: ScriptBytecodeInfo = serde_json_crate::from_value(json).unwrap();
    assert!(restored.operations.is_none());
    summary.operations = Some(Vec::new());
    assert_eq!(
        serde_json_crate::to_value(&summary).unwrap()["operations"],
        json!([])
    );
}
