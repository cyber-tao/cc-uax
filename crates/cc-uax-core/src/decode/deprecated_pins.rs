//! Pins stored as objects, in packages saved before
//! `FBlueprintsObjectVersion::EdGraphPinOptimized` (UE4.0–4.12).
//!
//! Such a node writes no pin stream. Its pins are `UEdGraphPin` objects (renamed
//! `UEdGraphPin_Deprecated` in 4.13) whose outer is the node, listed in order by
//! the node's tagged `Pins` property (`DeprecatedPins` later). Each pin object is an
//! ordinary tagged export; this pass turns those exports into [`Pin`]s once
//! every export has been decoded, because a pin export may follow its node.

use super::DecodedExport;
use super::pins::is_graph_node_class;
use crate::diagnostic::{Diagnostic, DiagnosticCode};
use crate::package::Package;
use crate::pin::{
    CONTAINER_TYPE_ARRAY, CONTAINER_TYPE_MAP, CONTAINER_TYPE_NONE, CONTAINER_TYPE_SET, Pin,
    PinEditorFlags, PinId, PinRef, PinTerminalType, PinType,
};
use crate::property::{PropertyEntry, PropertyParseStatus};
use crate::reader::Guid;
use crate::structured_value::{Value, json};
use std::collections::HashMap;

/// `UEdGraphPin` before 4.13, `UEdGraphPin_Deprecated` from it on.
pub(crate) fn is_deprecated_pin_class(class_full: &str) -> bool {
    matches!(
        class_full.rsplit(['.', '/']).next(),
        Some("EdGraphPin" | "EdGraphPin_Deprecated")
    )
}

/// Pin objects a node's `Pins`/`DeprecatedPins` property can list.
const PIN_LIST_PROPERTIES: [&str; 2] = ["Pins", "DeprecatedPins"];

pub(super) fn assemble_deprecated_pins(
    package: &Package,
    exports: &mut [DecodedExport],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut pin_objects: HashMap<i32, Result<Pin, String>> = HashMap::new();
    for export in exports.iter() {
        if !is_deprecated_pin_class(&export.identity.class) {
            continue;
        }
        let built = match (&export.properties, export.property_status) {
            (
                Some(properties),
                Some(PropertyParseStatus::Complete | PropertyParseStatus::Empty),
            ) => Ok(pin_from_properties(
                package,
                export.identity.index,
                properties,
            )),
            (_, status) => Err(format!(
                "the pin object's properties did not decode ({})",
                status.map_or("not decoded", PropertyParseStatus::as_str)
            )),
        };
        pin_objects.insert(export.identity.index, built);
    }

    for export in exports.iter_mut() {
        if !is_graph_node_class(&export.identity.class) || export.pins.is_none() {
            continue;
        }
        let path = format!("{}/pins", export.identity.path());
        let node_index = export.identity.index;
        let list = export.properties.as_ref().and_then(|properties| {
            properties
                .iter()
                .find(|entry| PIN_LIST_PROPERTIES.contains(&entry.name.as_str()))
        });
        let mut pins = Vec::new();
        let mut incomplete = !matches!(
            export.property_status,
            Some(PropertyParseStatus::Complete | PropertyParseStatus::Empty)
        );
        if let Some(Value::Array(items)) = list.map(|entry| &entry.value) {
            for (position, item) in items.iter().enumerate() {
                if item.is_null() {
                    continue;
                }
                let target = object_index(item).filter(|&index| index > 0);
                let failure = match target.map(|index| (index, pin_objects.get(&index))) {
                    Some((_, Some(Ok(pin)))) => {
                        pins.push(pin.clone());
                        continue;
                    }
                    Some((_, Some(Err(reason)))) => reason.clone(),
                    Some((_, None)) => "the export is not a pin object".to_string(),
                    None => "the entry does not reference an export of this package".to_string(),
                };
                incomplete = true;
                diagnostics.push(
                    Diagnostic::warning(
                        DiagnosticCode::DeprecatedPinUnresolved,
                        &path,
                        failure.clone(),
                    )
                    .with_context(json!({
                        "node": node_index,
                        "pin_index": position,
                        "pin_export": target,
                        "reason": failure,
                    })),
                );
            }
        }
        export.pins = Some(pins);
        export.pins_incomplete = incomplete;
    }
}

fn object_index(value: &Value) -> Option<i32> {
    i32::try_from(value.get("index")?.as_i64()?).ok()
}

fn find<'a>(properties: &'a [PropertyEntry], name: &str) -> Option<&'a Value> {
    properties
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| &entry.value)
}

fn string_of(properties: &[PropertyEntry], name: &str) -> String {
    find(properties, name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn flag(properties: &[PropertyEntry], name: &str) -> bool {
    find(properties, name)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn object_of(properties: &[PropertyEntry], name: &str) -> i32 {
    find(properties, name).and_then(object_index).unwrap_or(0)
}

/// `EEdGraphPinDirection` as the byte it stores (`EGPD_Input` = 0, `EGPD_Output` = 1).
fn direction_of(properties: &[PropertyEntry]) -> u8 {
    match find(properties, "Direction") {
        Some(value) => match value.as_str() {
            Some(name) if name.ends_with("EGPD_Output") => 1,
            Some(name) if name.ends_with("EGPD_Input") => 0,
            _ => value
                .as_u64()
                .and_then(|byte| u8::try_from(byte).ok())
                .unwrap_or(0),
        },
        None => 0,
    }
}

fn guid_from_hex(value: &str) -> Option<Guid> {
    if value.len() != 32 {
        return None;
    }
    let word = |index: usize| u32::from_str_radix(value.get(index * 8..index * 8 + 8)?, 16).ok();
    Some(Guid([word(0)?, word(1)?, word(2)?, word(3)?]))
}

/// A `UEdGraphPin*` entry as a reference to another pin object. A null entry, or
/// one that is not an export of this package, is dropped as UE drops it.
fn pin_ref(package: &Package, value: &Value) -> Option<PinRef> {
    let index = object_index(value).filter(|&index| index > 0)?;
    let outer = package
        .exports
        .get(usize::try_from(index - 1).ok()?)?
        .outer_index
        .0;
    Some(PinRef {
        node_index: outer,
        pin_id: PinId::Export(index),
    })
}

fn pin_refs(package: &Package, properties: &[PropertyEntry], name: &str) -> Vec<PinRef> {
    find(properties, name)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| pin_ref(package, item))
                .collect()
        })
        .unwrap_or_default()
}

fn pin_from_properties(package: &Package, export_index: i32, properties: &[PropertyEntry]) -> Pin {
    let pin_type = find(properties, "PinType")
        .map(pin_type_from_value)
        .unwrap_or_else(empty_pin_type);
    let friendly_name = find(properties, "PinFriendlyName").map(|value| match value.as_str() {
        Some(text) => json!({ "text": text }),
        None => value.clone(),
    });
    let persistent_guid = find(properties, "PersistentGuid")
        .and_then(Value::as_str)
        .and_then(guid_from_hex);
    Pin {
        pin_id: PinId::Export(export_index),
        name: string_of(properties, "PinName"),
        friendly_name,
        source_index: None,
        tooltip: string_of(properties, "PinToolTip"),
        direction: direction_of(properties),
        category: pin_type.category,
        sub_category: pin_type.sub_category,
        sub_category_object: pin_type.sub_category_object,
        default_value: string_of(properties, "DefaultValue"),
        autogenerated_default_value: string_of(properties, "AutogeneratedDefaultValue"),
        default_object: object_of(properties, "DefaultObject"),
        default_text: find(properties, "DefaultTextValue")
            .cloned()
            .unwrap_or(Value::Null),
        linked_to: pin_refs(package, properties, "LinkedTo"),
        sub_pins: pin_refs(package, properties, "SubPins"),
        parent_pin: find(properties, "ParentPin").and_then(|value| pin_ref(package, value)),
        reference_pass_through: find(properties, "ReferencePassThroughConnection")
            .and_then(|value| pin_ref(package, value)),
        container_type: pin_type.container_type,
        value_type: pin_type.value_type,
        is_reference: pin_type.is_reference,
        is_weak_pointer: pin_type.is_weak_pointer,
        member_parent: pin_type.member_parent,
        member_name: pin_type.member_name,
        member_guid: pin_type.member_guid,
        is_const: pin_type.is_const,
        is_uobject_wrapper: pin_type.is_uobject_wrapper,
        serialize_as_single_precision_float: pin_type.serialize_as_single_precision_float,
        persistent_guid,
        editor_flags: Some(PinEditorFlags {
            hidden: flag(properties, "bHidden"),
            not_connectable: flag(properties, "bNotConnectable"),
            default_value_read_only: flag(properties, "bDefaultValueIsReadOnly"),
            default_value_ignored: flag(properties, "bDefaultValueIsIgnored"),
            advanced_view: flag(properties, "bAdvancedView"),
            orphaned_pin: false,
        }),
    }
}

fn empty_pin_type() -> PinType {
    PinType {
        category: String::new(),
        sub_category: String::new(),
        sub_category_object: 0,
        container_type: CONTAINER_TYPE_NONE,
        value_type: None,
        is_reference: false,
        is_weak_pointer: false,
        member_parent: 0,
        member_name: String::new(),
        member_guid: Guid([0; 4]),
        is_const: false,
        is_uobject_wrapper: false,
        serialize_as_single_precision_float: false,
    }
}

fn container_of(label: &str) -> u8 {
    match label {
        "array" => CONTAINER_TYPE_ARRAY,
        "set" => CONTAINER_TYPE_SET,
        "map" => CONTAINER_TYPE_MAP,
        _ => CONTAINER_TYPE_NONE,
    }
}

fn terminal_from_value(value: &Value) -> PinTerminalType {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let boolean = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    PinTerminalType {
        category: text("category"),
        sub_category: text("sub_category"),
        sub_category_object: value
            .get("sub_category_object")
            .and_then(object_index)
            .unwrap_or(0),
        is_const: boolean("is_const"),
        is_weak_pointer: boolean("is_weak_pointer"),
        is_uobject_wrapper: boolean("is_uobject_wrapper"),
    }
}

/// A `PinType` property: the native decoder's object (from
/// `VER_UE4_EDGRAPHPINTYPE_SERIALIZATION`), or the tagged block of the older
/// struct.
fn pin_type_from_value(value: &Value) -> PinType {
    let mut pin_type = empty_pin_type();
    if value.get("category").is_some() {
        pin_type.category = value
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        pin_type.sub_category = value
            .get("sub_category")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        pin_type.sub_category_object = value
            .get("sub_category_object")
            .and_then(object_index)
            .unwrap_or(0);
        pin_type.container_type = container_of(
            value
                .get("container_type")
                .and_then(Value::as_str)
                .unwrap_or("none"),
        );
        pin_type.value_type = value.get("value_type").map(terminal_from_value);
        pin_type.is_reference = value
            .get("is_reference")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        pin_type.is_weak_pointer = value
            .get("is_weak_pointer")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(member) = value.get("member_reference") {
            pin_type.member_parent = member.get("parent").and_then(object_index).unwrap_or(0);
            pin_type.member_name = member
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            pin_type.member_guid = member
                .get("guid")
                .and_then(Value::as_str)
                .and_then(guid_from_hex)
                .unwrap_or(Guid([0; 4]));
        }
        pin_type.is_const = value
            .get("is_const")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        pin_type.is_uobject_wrapper = value
            .get("is_uobject_wrapper")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        return pin_type;
    }
    // Tagged `FEdGraphPinType`: each entry is `{ name, value }`; an omitted
    // property holds its default.
    let Some(entries) = value.get("properties").and_then(Value::as_array) else {
        return pin_type;
    };
    let entry = |name: &str| {
        entries
            .iter()
            .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|entry| entry.get("value"))
    };
    let text = |name: &str| {
        entry(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    pin_type.category = text("PinCategory");
    pin_type.sub_category = text("PinSubCategory");
    pin_type.sub_category_object = entry("PinSubCategoryObject")
        .and_then(object_index)
        .unwrap_or(0);
    pin_type.container_type = if entry("bIsArray").and_then(Value::as_bool) == Some(true) {
        CONTAINER_TYPE_ARRAY
    } else {
        CONTAINER_TYPE_NONE
    };
    pin_type.is_reference = entry("bIsReference").and_then(Value::as_bool) == Some(true);
    pin_type.is_weak_pointer = entry("bIsWeakPointer").and_then(Value::as_bool) == Some(true);
    pin_type
}
