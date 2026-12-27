use super::opaque::collect_opaque_value;
use crate::model::{
    AssetExport, AssetProperty, DecodedValue, KnownOpaque, KnownOpaqueKind, ValueMap,
};
use crate::property::property_path_segment;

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
    saved_object_index(value).filter(|value| *value > 0)
}

/// Preserve import indices for evidence without allowing them to resolve
/// against this package's export table. Zero is the null FPackageIndex.
pub(super) fn saved_object_index(value: &DecodedValue) -> Option<i32> {
    object(value)
        .and_then(|value| value.get("index"))
        .and_then(integer)
        .and_then(|value| i32::try_from(value).ok())
        .filter(|value| *value != 0)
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
    // Reuse the full-view walk so array indices and intermediate struct fields
    // identify the same payload in both views.
    let mut opaque = Vec::new();
    for export in exports {
        for property in &export.properties {
            let path = format!(
                "/exports/{}/properties/{}",
                export.index,
                property_path_segment(&property.name, property.array_index)
            );
            collect_opaque_value(
                &property.value,
                &path,
                Some(&property.type_name),
                KnownOpaqueKind::PropertyValue,
                &mut opaque,
            );
        }
    }
    opaque.retain(|region| {
        region.type_name.as_deref() == Some(PROPERTY_BAG_TYPE)
            && region.path.ends_with("/serialized_data")
            && region
                .byte_range
                .as_ref()
                .is_some_and(|range| range.size > 0)
    });
    opaque
}
