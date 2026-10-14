use crate::model::{
    AssetExport, AssetProperty, DecodedValue, KnownOpaque, KnownOpaqueKind, OpaqueValue, ValueMap,
};
use crate::property::property_path_segment;
use std::collections::BTreeSet;

const PROPERTY_BAG_TYPE: &str = "InstancedPropertyBag";

pub(super) fn property<'a>(export: &'a AssetExport, name: &str) -> Option<&'a DecodedValue> {
    export
        .properties
        .iter()
        .find(|property| property.name == name)
        .map(|property| &property.value)
}

pub(super) fn object(value: &DecodedValue) -> Option<&ValueMap> {
    value.as_object()
}

pub(super) fn array(value: &DecodedValue) -> Option<&[DecodedValue]> {
    value.as_array()
}

pub(super) fn string(value: &DecodedValue) -> Option<&str> {
    value.as_str()
}

pub(super) fn boolean(value: &DecodedValue) -> Option<bool> {
    value.as_bool()
}

pub(super) fn integer(value: &DecodedValue) -> Option<i64> {
    value.as_i64()
}

pub(super) fn float(value: &DecodedValue) -> Option<f64> {
    value.as_f64()
}

pub(super) fn object_ref_index(value: &DecodedValue) -> Option<i32> {
    object(value)
        .and_then(|value| value.get("index"))
        .and_then(integer)
        .and_then(|value| i32::try_from(value).ok())
        .filter(|value| *value > 0)
}

pub(super) fn object_ref_path(value: &DecodedValue) -> Option<&str> {
    object(value)
        .and_then(|value| value.get("ref"))
        .and_then(string)
}

pub(super) fn object_ref_indices(value: &DecodedValue) -> Vec<i32> {
    resolved_object_refs(value).0
}

/// Export indices from an array of object references, plus how many entries did
/// not yield one.
///
/// The count matters: a truncated or null-bearing reference array otherwise looks
/// identical to a short one, so an adapter that only takes the resolved indices
/// reports zero unresolved references for evidence it actually lost.
pub(super) fn resolved_object_refs(value: &DecodedValue) -> (Vec<i32>, usize) {
    let entries = array(value).unwrap_or_default();
    let resolved: Vec<i32> = entries.iter().filter_map(object_ref_index).collect();
    let dropped = entries.len().saturating_sub(resolved.len());
    (resolved, dropped)
}

pub(super) fn nested_property<'a>(value: &'a DecodedValue, name: &str) -> Option<&'a DecodedValue> {
    nested_property_entry(value, name).and_then(|entry| entry.get("value"))
}

pub(super) fn nested_property_entry<'a>(
    value: &'a DecodedValue,
    name: &str,
) -> Option<&'a ValueMap> {
    object(value)
        .and_then(|value| value.get("properties"))
        .and_then(array)
        .into_iter()
        .flatten()
        .filter_map(object)
        .find(|entry| entry.get("name").and_then(string) == Some(name))
}

pub(super) fn nested_properties(value: &DecodedValue) -> Vec<AssetProperty> {
    object(value)
        .and_then(|value| value.get("properties"))
        .and_then(array)
        .into_iter()
        .flatten()
        .filter_map(asset_property_from_entry)
        .collect()
}

fn asset_property_from_entry(value: &DecodedValue) -> Option<AssetProperty> {
    let entry = object(value)?;
    Some(AssetProperty {
        name: entry.get("name").and_then(string)?.to_owned(),
        type_name: entry
            .get("type")
            .and_then(string)
            .unwrap_or_default()
            .to_owned(),
        array_index: entry
            .get("array_index")
            .and_then(integer)
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or_default(),
        value: entry.get("value").cloned().unwrap_or(DecodedValue::Null),
        guid: entry.get("guid").and_then(string).map(str::to_owned),
    })
}

pub(super) fn text(value: &DecodedValue) -> Option<String> {
    string(value).map(str::to_owned).or_else(|| {
        object(value)
            .and_then(|value| value.get("text"))
            .and_then(string)
            .map(str::to_owned)
    })
}

/// Every `FInstancedPropertyBag` in `exports` whose payload stayed opaque.
///
/// A bag falls back to a raw `serialized_data` blob when its property descriptors
/// depend on a reflection registry. Any adapter whose semantics are carried in
/// bags has that much less evidence, so the gap has to block its capability
/// rather than sit in the report unremarked.
pub(super) fn collect_property_bag_gaps(exports: &[AssetExport]) -> Vec<KnownOpaque> {
    let mut opaque = Vec::new();
    let mut seen_paths = BTreeSet::new();
    for export in exports {
        for property in &export.properties {
            // Same shape as every other property path in the report (diagnostics,
            // `known_opaque` from the value walk): raw names, no pointer escaping,
            // so the same gap dedupes against the same region.
            let path = format!(
                "/exports/{}/properties/{}",
                export.index,
                property_path_segment(&property.name, property.array_index)
            );
            if property.type_name.contains(PROPERTY_BAG_TYPE)
                && has_serialized_payload(&property.value)
            {
                push_property_bag_gap(&path, &property.value, &mut seen_paths, &mut opaque);
            }
            collect_nested_property_bags(&property.value, &path, &mut seen_paths, &mut opaque);
        }
    }
    opaque
}

fn collect_nested_property_bags(
    value: &DecodedValue,
    parent_path: &str,
    seen_paths: &mut BTreeSet<String>,
    opaque: &mut Vec<KnownOpaque>,
) {
    match value {
        DecodedValue::Array(values) => {
            for value in values {
                collect_nested_property_bags(value, parent_path, seen_paths, opaque);
            }
        }
        DecodedValue::Object(values) => {
            let nested_name = values.get("name").and_then(string);
            let nested_type = values.get("type").and_then(string);
            let nested_value = values.get("value");
            let array_index = values
                .get("array_index")
                .and_then(DecodedValue::as_i64)
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(0);
            if let (Some(name), Some(type_name), Some(value)) =
                (nested_name, nested_type, nested_value)
                && type_name.contains(PROPERTY_BAG_TYPE)
                && has_serialized_payload(value)
            {
                let path = format!("{parent_path}/{}", property_path_segment(name, array_index));
                push_property_bag_gap(&path, value, seen_paths, opaque);
                return;
            }
            for value in values.values() {
                collect_nested_property_bags(value, parent_path, seen_paths, opaque);
            }
        }
        _ => {}
    }
}

fn serialized_payload(value: &DecodedValue) -> Option<&OpaqueValue> {
    object(value)
        .and_then(|value| value.get("serialized_data"))
        .and_then(DecodedValue::as_opaque)
}

fn has_serialized_payload(value: &DecodedValue) -> bool {
    serialized_payload(value).is_some_and(|payload| payload.byte_range.size > 0)
}

/// `path` is the bag's own path; the gap is filed at the `serialized_data` node
/// under it, the same path the generic value walk gives that opaque value, so
/// the two copies collapse when known_opaque is deduplicated.
fn push_property_bag_gap(
    path: &str,
    value: &DecodedValue,
    seen_paths: &mut BTreeSet<String>,
    opaque: &mut Vec<KnownOpaque>,
) {
    let Some(payload) = serialized_payload(value) else {
        return;
    };
    let path = format!("{path}/serialized_data");
    if !seen_paths.insert(path.clone()) {
        return;
    }
    opaque.push(KnownOpaque {
        path,
        kind: KnownOpaqueKind::PropertyValue,
        type_name: payload
            .type_name
            .clone()
            .or_else(|| Some(PROPERTY_BAG_TYPE.to_owned())),
        reason: payload.reason.description().to_owned(),
        byte_range: Some(payload.byte_range.clone()),
    });
}
