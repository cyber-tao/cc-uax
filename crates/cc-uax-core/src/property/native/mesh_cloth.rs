use super::gameplay::opaque_range;
use super::{ensure_complete_tagged_payload, ensure_tagged_payload_parsed};
use crate::model::OpaqueReason;
use crate::property::{
    ParseCtx, ensure_within_value, entries_to_values, parse_properties_report, validate_count,
};
use crate::reader::{RAW_NAME_BYTES, Reader};
use crate::structured_value::{Map, Value, json};
use crate::version::FPropertyBagCustomVersion;
use anyhow::{Result, bail};

// Mesh / cloth / property-bag structs (sampled or hex-tailed payloads).
pub(super) fn parse_mesh_cloth_struct(
    r: &mut Reader,
    name: &str,
    ctx: &ParseCtx,
    value_end: u64,
) -> Result<Option<Value>> {
    let v = match name {
        "SkeletalMeshSamplingLODBuiltData" => {
            parse_skeletal_mesh_sampling_lod_built_data(r, value_end)?
        }
        "ClothLODDataCommon" => parse_cloth_lod_data_common(r, ctx, value_end)?,
        "ClothTetherData" => parse_cloth_tether_data(r, ctx, value_end)?,
        "GroomDataflowSettings" => parse_groom_dataflow_settings(r, ctx, value_end)?,
        "InstancedPropertyBag" | "RigVMPropertyBag" => {
            parse_instanced_property_bag(r, ctx, value_end)?
        }
        _ => return Ok(None),
    };
    Ok(Some(v))
}

/// `FGroomDataflowSettings::Serialize` (GroomAssetDataflow.cpp; identical in
/// UE5.6-5.8): the tagged block, then, when the struct holds a rest collection,
/// `FManagedArrayCollection::Serialize`. A struct without one ends with the block.
fn parse_groom_dataflow_settings(r: &mut Reader, ctx: &ParseCtx, value_end: u64) -> Result<Value> {
    let nested = parse_properties_report(r, ctx, value_end, "/properties");
    ensure_tagged_payload_parsed(&nested.status, "GroomDataflowSettings")?;
    let mut o = Map::new();
    o.insert("@struct".into(), json!("GroomDataflowSettings"));
    o.insert("properties".into(), entries_to_values(&nested.entries));
    if r.pos() < value_end {
        o.insert(
            "rest_collection".into(),
            parse_managed_array_collection(r, ctx, value_end)?,
        );
    }
    Ok(Value::Object(o))
}

/// `FManagedArrayCollection::Serialize(Chaos::FChaosArchive&)`
/// (ManagedArrayCollection.cpp; identical in UE5.6-5.8): `int32 Version`, the
/// `TMap<FName, FGroupInfo>` group table, then the attribute map. A group is its
/// name, an `int32` constant 4 the loader ignores (`operator<<(FGroupInfo)`) and
/// its `int32 Size`. The typed arrays of a non-empty attribute map are not
/// decoded, so they stay an opaque tail.
fn parse_managed_array_collection(r: &mut Reader, ctx: &ParseCtx, value_end: u64) -> Result<Value> {
    // FName + the ignored constant + Size.
    const GROUP_ENTRY_BYTES: u64 = RAW_NAME_BYTES + 4 + 4;
    let version = r.read_i32_within(value_end, "ManagedArrayCollection Version")?;
    let group_count = r.read_i32_within(value_end, "ManagedArrayCollection group count")?;
    validate_count(
        group_count,
        value_end.saturating_sub(r.pos()),
        GROUP_ENTRY_BYTES,
        "ManagedArrayCollection groups",
    )?;
    let mut groups = Vec::with_capacity(group_count as usize);
    for _ in 0..group_count {
        let name = ctx
            .names
            .resolve_raw(r.read_raw_name_within(value_end, "ManagedArrayCollection group name")?);
        r.read_i32_within(value_end, "ManagedArrayCollection group info version")?;
        let size = r.read_i32_within(value_end, "ManagedArrayCollection group size")?;
        groups.push(json!({ "name": name, "size": size }));
    }
    let attribute_count = r.read_i32_within(value_end, "ManagedArrayCollection attribute count")?;
    let mut o = Map::new();
    o.insert("version".into(), json!(version));
    o.insert("groups".into(), Value::Array(groups));
    o.insert("attribute_count".into(), json!(attribute_count));
    if attribute_count < 0 {
        bail!("ManagedArrayCollection attribute count {attribute_count} is negative");
    }
    if attribute_count == 0 {
        if r.pos() != value_end {
            bail!(
                "ManagedArrayCollection ended at byte {}, expected {value_end}",
                r.pos()
            );
        }
    } else {
        let start = r.pos();
        o.insert(
            "attributes".into(),
            opaque_range(
                r,
                start,
                value_end,
                OpaqueReason::PayloadTail,
                "ManagedArrayCollection",
                "ManagedArrayCollection attribute arrays are not decoded".to_owned(),
            )?,
        );
    }
    Ok(Value::Object(o))
}

fn parse_skeletal_mesh_sampling_lod_built_data(r: &mut Reader, value_end: u64) -> Result<Value> {
    Ok(json!({
        "area_weighted_triangle_sampler": parse_weighted_random_sampler(r, value_end)?
    }))
}

fn parse_weighted_random_sampler(r: &mut Reader, value_end: u64) -> Result<Value> {
    let prob = read_f32_array(r, value_end, "WeightedRandomSampler prob")?;
    let alias = read_i32_array(r, value_end, "WeightedRandomSampler alias")?;
    let total_weight = r.read_f32()? as f64;
    Ok(json!({
        "prob": prob,
        "alias": alias,
        "total_weight": total_weight
    }))
}

fn read_f32_array(r: &mut Reader, value_end: u64, label: &str) -> Result<Value> {
    let count = r.read_i32()?;
    let remaining = value_end.saturating_sub(r.pos());
    validate_count(count, remaining, 4, label)?;
    let mut values = Vec::with_capacity(count as usize);
    for _ in 0..count {
        values.push(json!(r.read_f32()? as f64));
    }
    Ok(Value::Array(values))
}

fn read_i32_array(r: &mut Reader, value_end: u64, label: &str) -> Result<Value> {
    let count = r.read_i32()?;
    let remaining = value_end.saturating_sub(r.pos());
    validate_count(count, remaining, 4, label)?;
    let mut values = Vec::with_capacity(count as usize);
    for _ in 0..count {
        values.push(json!(r.read_i32()?));
    }
    Ok(Value::Array(values))
}

fn parse_cloth_lod_data_common(r: &mut Reader, ctx: &ParseCtx, value_end: u64) -> Result<Value> {
    let nested = parse_properties_report(r, ctx, value_end, "/properties");
    ensure_tagged_payload_parsed(&nested.status, "ClothLODDataCommon")?;
    let mut o = Map::new();
    o.insert("@struct".into(), json!("ClothLODDataCommon"));
    o.insert("properties".into(), entries_to_values(&nested.entries));
    o.insert(
        "transition_up_skin_data".into(),
        parse_mesh_to_mesh_vert_data_array(r, value_end, "TransitionUpSkinData")?,
    );
    o.insert(
        "transition_down_skin_data".into(),
        parse_mesh_to_mesh_vert_data_array(r, value_end, "TransitionDownSkinData")?,
    );
    Ok(Value::Object(o))
}

fn parse_cloth_tether_data(r: &mut Reader, ctx: &ParseCtx, value_end: u64) -> Result<Value> {
    const TETHER_TUPLE_SIZE: u64 = 12;
    const BATCH_SAMPLE_LIMIT: usize = 4;
    const TETHER_SAMPLE_LIMIT: usize = 4;

    let nested = parse_properties_report(r, ctx, value_end, "/properties");
    ensure_tagged_payload_parsed(&nested.status, "ClothTetherData")?;
    let batch_count = r.read_i32()?;
    let remaining = value_end.saturating_sub(r.pos());
    validate_count(batch_count, remaining, 4, "ClothTetherData batch")?;
    let mut batch_sample = Vec::new();
    let mut tether_total = 0i64;
    for _ in 0..batch_count {
        let tether_count = r.read_i32()?;
        let remaining = value_end.saturating_sub(r.pos());
        validate_count(
            tether_count,
            remaining,
            TETHER_TUPLE_SIZE,
            "ClothTetherData tether",
        )?;
        tether_total += i64::from(tether_count);
        if batch_sample.len() < BATCH_SAMPLE_LIMIT {
            let mut tether_sample = Vec::new();
            for _ in 0..tether_count {
                if tether_sample.len() < TETHER_SAMPLE_LIMIT {
                    tether_sample.push(parse_cloth_tether_tuple(r)?);
                } else {
                    r.skip(TETHER_TUPLE_SIZE)?;
                }
                ensure_within_value(r, value_end, "ClothTetherData tether")?;
            }
            batch_sample.push(json!({
                "count": tether_count,
                "sample": tether_sample,
                "sample_truncated": (tether_count as usize) > tether_sample.len()
            }));
        } else {
            r.skip((tether_count as u64).saturating_mul(TETHER_TUPLE_SIZE))?;
            ensure_within_value(r, value_end, "ClothTetherData batch")?;
        }
    }
    Ok(json!({
        "@struct": "ClothTetherData",
        "properties": entries_to_values(&nested.entries),
        "batch_count": batch_count,
        "tether_count": tether_total,
        "batch_sample": batch_sample,
        "batch_sample_truncated": (batch_count as usize) > batch_sample.len()
    }))
}

fn parse_cloth_tether_tuple(r: &mut Reader) -> Result<Value> {
    Ok(json!({
        "start": r.read_i32()?,
        "end": r.read_i32()?,
        "length": r.read_f32()? as f64
    }))
}

fn parse_instanced_property_bag(r: &mut Reader, ctx: &ParseCtx, value_end: u64) -> Result<Value> {
    let version = ctx.serialization.property_bag_version;
    let mut o = Map::new();

    // FInstancedPropertyBag::Serialize: custom version < ContainerTypes prefixes
    // an obsolete uint8 EVersion before bHasData. Missing GUID is -1, so it takes
    // that path. Structured desc decode starts at ContainerTypes (v1).
    if version < FPropertyBagCustomVersion::ContainerTypes {
        let _inline_version = r.read_u8()?;
    }
    let has_data = r.read_bool32()?;
    o.insert("has_data".into(), json!(has_data));
    if !has_data {
        return Ok(Value::Object(o));
    }

    // The body ends with an int32 SerialSize followed by exactly that many bytes
    // of tagged-property data, so the desc parse is self-checking: if the window
    // left after SerialSize does not equal it, the parse drifted and we fall back
    // to the historical opaque preview instead of misreporting bytes.
    let body_start = r.pos();
    // `LatestVersion` is the highest layout verified against UE source (5.8); a
    // higher version must fall back to opaque rather than guess the layout.
    if version <= FPropertyBagCustomVersion::LatestVersion
        && let Some((descs, properties)) = decode_property_bag_body(r, ctx, value_end, version)
    {
        o.insert("property_descs".into(), descs);
        o.insert("properties".into(), properties);
        return Ok(Value::Object(o));
    }

    let message = if version > FPropertyBagCustomVersion::LatestVersion {
        format!(
            "property bag custom version {version} exceeds the highest verified layout {}",
            FPropertyBagCustomVersion::LatestVersion
        )
    } else {
        "property bag descriptors did not validate against the declared serial size".to_owned()
    };
    let serialized = opaque_range(
        r,
        body_start,
        value_end,
        OpaqueReason::RegistryDependentPayload,
        "InstancedPropertyBag",
        message,
    )?;
    o.insert("serialized_data".into(), serialized);
    Ok(Value::Object(o))
}

/// Decode the structured (>= ContainerTypes) property-bag body: property descs,
/// the serial size, and the tagged-property data. Returns `None` when the layout
/// does not validate so the caller can fall back to an opaque preview.
fn decode_property_bag_body(
    r: &mut Reader,
    ctx: &ParseCtx,
    value_end: u64,
    version: i32,
) -> Option<(Value, Value)> {
    if version < FPropertyBagCustomVersion::ContainerTypes {
        return None;
    }
    let descs = read_property_bag_descs(r, ctx, value_end, version).ok()?;
    let serial_size = r.read_i32().ok()?;
    if serial_size < 0 {
        return None;
    }
    // Self-check: the remaining window must be exactly the declared serial size.
    if value_end.saturating_sub(r.pos()) != serial_size as u64 {
        return None;
    }
    // The declared serial size is the rest of the window, so a clean parse must
    // also land exactly on it; anything else means the desc walk drifted and the
    // caller falls back to the opaque preview.
    let parsed = parse_properties_report(r, ctx, value_end, "/property_bag");
    ensure_complete_tagged_payload(r, value_end, &parsed.status, "InstancedPropertyBag").ok()?;
    Some((Value::Array(descs), entries_to_values(&parsed.entries)))
}

fn read_property_bag_descs(
    r: &mut Reader,
    ctx: &ParseCtx,
    value_end: u64,
    version: i32,
) -> Result<Vec<Value>> {
    let count = r.read_i32()?;
    // Each desc is at least object(4) + guid(16) + name(8) + type(1) + hasMeta(4),
    // plus one container-type byte from ContainerTypes on; UE5.8 adds PropertyFlags(8)
    // and KeyType(1) + KeyTypeObject(4).
    let min_desc_bytes: u64 =
        33 + if version >= FPropertyBagCustomVersion::ContainerTypes {
            1
        } else {
            0
        } + if version >= FPropertyBagCustomVersion::PropertyFlags {
            8
        } else {
            0
        } + if version >= FPropertyBagCustomVersion::KeyTypes {
            5
        } else {
            0
        };
    validate_count(
        count,
        value_end.saturating_sub(r.pos()),
        min_desc_bytes,
        "property bag descs",
    )?;
    let mut descs = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let value_type_object = r.read_i32()?;
        let id = r.read_guid()?;
        let name = ctx.names.resolve_raw(r.read_raw_name()?);
        let value_type = r.read_u8()?;

        let mut container_types = Vec::new();
        if version >= FPropertyBagCustomVersion::NestedContainerTypes {
            // NestedContainerTypes stores a counted array of container-type bytes.
            let num_containers = r.read_u8()?;
            for _ in 0..num_containers {
                container_types.push(json!(r.read_u8()?));
            }
        } else if version >= FPropertyBagCustomVersion::ContainerTypes {
            // ContainerTypes (v1) stores a single EPropertyBagContainerType byte; the UE
            // load path adds it to the set only when it is not None (0).
            let container_type = r.read_u8()?;
            if container_type != 0 {
                container_types.push(json!(container_type));
            }
        }

        let has_meta_data = r.read_bool32()?;
        if has_meta_data {
            let meta_count = r.read_i32()?;
            validate_count(
                meta_count,
                value_end.saturating_sub(r.pos()),
                8,
                "property bag meta",
            )?;
            for _ in 0..meta_count {
                let _key = r.read_raw_name()?;
                let _value = r.read_fstring()?;
            }
            // From `MetaClass` on, the per-desc metadata gains a trailing MetaClass
            // object reference.
            if version >= FPropertyBagCustomVersion::MetaClass {
                let _meta_class = r.read_i32()?;
            }
        }

        // UE5.8 appends PropertyFlags, and for map properties the key type, after
        // the metadata block (FPropertyBagCustomVersion PropertyFlags/KeyTypes).
        if version >= FPropertyBagCustomVersion::PropertyFlags {
            let _property_flags = r.read_u64()?;
        }
        let key_type = if version >= FPropertyBagCustomVersion::KeyTypes {
            let key_type = r.read_u8()?;
            let key_type_object = (ctx.resolve_object)(r.read_i32()?);
            Some((key_type, key_type_object))
        } else {
            None
        };

        let mut desc = Map::new();
        desc.insert("name".into(), json!(name));
        desc.insert("id".into(), json!(id.to_hex()));
        desc.insert("value_type".into(), json!(value_type));
        desc.insert(
            "value_type_object".into(),
            (ctx.resolve_object)(value_type_object),
        );
        desc.insert("container_types".into(), Value::Array(container_types));
        if let Some((key_type, key_type_object)) = key_type {
            desc.insert("key_type".into(), json!(key_type));
            desc.insert("key_type_object".into(), key_type_object);
        }
        descs.push(Value::Object(desc));
    }
    Ok(descs)
}

fn parse_mesh_to_mesh_vert_data_array(
    r: &mut Reader,
    value_end: u64,
    label: &str,
) -> Result<Value> {
    const MESH_TO_MESH_VERT_DATA_SIZE: u64 = 64;
    const SAMPLE_LIMIT: usize = 4;

    let count = r.read_i32()?;
    let remaining = value_end.saturating_sub(r.pos());
    validate_count(count, remaining, MESH_TO_MESH_VERT_DATA_SIZE, label)?;
    let mut sample = Vec::new();
    for _ in 0..count {
        if sample.len() < SAMPLE_LIMIT {
            sample.push(parse_mesh_to_mesh_vert_data(r)?);
        } else {
            r.skip(MESH_TO_MESH_VERT_DATA_SIZE)?;
        }
        ensure_within_value(r, value_end, label)?;
    }
    Ok(json!({
        "count": count,
        "sample": sample,
        "sample_truncated": (count as usize) > sample.len()
    }))
}

fn parse_mesh_to_mesh_vert_data(r: &mut Reader) -> Result<Value> {
    let position_bary_coords_and_dist = read_vector4f(r)?;
    let normal_bary_coords_and_dist = read_vector4f(r)?;
    let tangent_bary_coords_and_dist = read_vector4f(r)?;
    let source_mesh_vert_indices =
        json!([r.read_u16()?, r.read_u16()?, r.read_u16()?, r.read_u16()?]);
    Ok(json!({
        "position_bary_coords_and_dist": position_bary_coords_and_dist,
        "normal_bary_coords_and_dist": normal_bary_coords_and_dist,
        "tangent_bary_coords_and_dist": tangent_bary_coords_and_dist,
        "source_mesh_vert_indices": source_mesh_vert_indices,
        "weight": r.read_f32()? as f64,
        "padding": r.read_u32()?
    }))
}

fn read_vector4f(r: &mut Reader) -> Result<Value> {
    Ok(json!({
        "x": r.read_f32()? as f64,
        "y": r.read_f32()? as f64,
        "z": r.read_f32()? as f64,
        "w": r.read_f32()? as f64
    }))
}
