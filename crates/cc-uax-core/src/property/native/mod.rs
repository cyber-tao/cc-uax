mod anim;
mod chaos;
mod gameplay;
mod graph;
mod material;
mod math;
mod mesh_cloth;
mod niagara;
mod pcg;
mod scalar;
mod sequencer;
mod slate;
mod state_tree;

use crate::property::{ParseCtx, PropertyParseStatus};
use crate::reader::Reader;
use crate::structured_value::Value;
use anyhow::{Result, bail};

/// Where a struct sits relative to the tag that declared it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StructScope {
    /// The window is exactly the property's declared size.
    Property,
    /// A container or optional element has no separate outer window.
    Element,
}

/// Rejects a tagged-property block that did not parse cleanly.
///
/// The tag loop seeks to the window end on every failure path, so the cursor
/// alone cannot tell a clean decode from a malformed one — only the status can.
/// Any decoder that keeps a tagged block's entries must consult it, or an opaque
/// payload is reported as a successfully decoded (usually empty) struct.
///
/// Use this when serialized data follows the tagged block inside the same window;
/// use [`ensure_complete_tagged_payload`] when the block is the whole payload.
pub(crate) fn ensure_tagged_payload_parsed(status: &PropertyParseStatus, name: &str) -> Result<()> {
    if matches!(
        status,
        PropertyParseStatus::NonTaggedPayload | PropertyParseStatus::FailedAfterEntries
    ) {
        bail!("{name} tagged payload is malformed ({})", status.as_str());
    }
    Ok(())
}

/// Rejects a native struct whose payload is really tagged properties unless those
/// properties parsed cleanly and consumed the declared value window exactly.
///
/// A native decoder must consume exactly its payload; accepting a short or
/// malformed tagged block here would let the surrounding property loop resume at
/// the wrong offset.
pub(crate) fn ensure_complete_tagged_payload(
    r: &Reader,
    value_end: u64,
    status: &PropertyParseStatus,
    name: &str,
) -> Result<()> {
    ensure_tagged_payload_parsed(status, name)?;
    if r.pos() != value_end {
        bail!(
            "{name} tagged payload ended at byte {}, expected {value_end}",
            r.pos()
        );
    }
    Ok(())
}

/// Every struct name a native dispatcher arm in this module tree handles, sorted.
///
/// A decoder may decline a name for some versions on purpose (`FontData` below
/// `AddedFontFaceAssets`, `PCGPoint`, the material inputs, ...) because UE writes
/// the struct tagged there. That is not a missing decoder, and only this list, not
/// `parse_native_struct` returning `Ok(None)`, can tell the two apart; a test keeps
/// it consistent with the dispatchers and with the generated inventory.
const DECODED_NATIVE_STRUCTS: &[&str] = &[
    "AnimationAttributeIdentifier",
    "AttributeCurve",
    "Box",
    "Box2D",
    "Box2f",
    "Box3d",
    "Box3f",
    "CacheEventTrack",
    "ClothLODDataCommon",
    "ClothTetherData",
    "Color",
    "ColorMaterialInput",
    "DateTime",
    "DeprecateSlateVector2D",
    "EdGraphPinType",
    "ExpressionInput",
    "FontCharacter",
    "FontData",
    "FrameNumber",
    "GameplayEffectVersion",
    "GameplayTagContainer",
    "GroomDataflowSettings",
    "Guid",
    "InstancedPropertyBag",
    "InstancedStruct",
    "InstancedStructContainer",
    "Int32Point",
    "Int32Rect",
    "Int32Vector",
    "Int32Vector2",
    "Int32Vector4",
    "Int64Point",
    "Int64Rect",
    "Int64Vector",
    "Int64Vector2",
    "Int64Vector4",
    "IntPoint",
    "IntRect",
    "IntVector",
    "IntVector2",
    "IntVector4",
    "LinearColor",
    "MaterialAttributesInput",
    "MaterialOverrideNanite",
    "Matrix",
    "Matrix44d",
    "Matrix44f",
    "MovieSceneDoubleChannel",
    "MovieSceneFloatChannel",
    "MovieSceneFrameRange",
    "NavAgentSelector",
    "NiagaraDataChannelVariable",
    "NiagaraDataInterfaceGPUParamInfo",
    "NiagaraTypeDefinition",
    "NiagaraVariable",
    "NiagaraVariableBase",
    "NiagaraVariableWithOffset",
    "OrientedBox",
    "PCGDataPtrWrapper",
    "PCGPoint",
    "PCGPointArray",
    "PackedNormal",
    "PackedRGB10A2N",
    "PackedRGBA16N",
    "PerPlatformBool",
    "PerPlatformFloat",
    "PerPlatformFrameRate",
    "PerPlatformInt",
    "PerQualityLevelFloat",
    "PerQualityLevelInt",
    "Plane",
    "Plane4d",
    "Plane4f",
    "Quat",
    "Quat4d",
    "Quat4f",
    "RawAnimSequenceTrack",
    "Ray",
    "Ray3d",
    "Ray3f",
    "RichCurveKey",
    "RigVMPropertyBag",
    "Rotator",
    "Rotator3d",
    "Rotator3f",
    "ScalarMaterialInput",
    "ShadingModelMaterialInput",
    "SkeletalMeshSamplingLODBuiltData",
    "SmartName",
    "Sphere",
    "Sphere3d",
    "Sphere3f",
    "Spline",
    "StateTreeInstanceData",
    "StateTreeInstanceStorage",
    "StrataMaterialInput",
    "SubstrateMaterialInput",
    "Timespan",
    "Transform3d",
    "Transform3f",
    "TwoVectors",
    "Uint32Point",
    "Uint32Rect",
    "Uint32Vector",
    "Uint32Vector2",
    "Uint32Vector4",
    "Uint64Point",
    "Uint64Rect",
    "Uint64Vector",
    "Uint64Vector2",
    "Uint64Vector4",
    "UintRect",
    "UintVector4",
    "UniversalObjectLocatorFragment",
    "Vector",
    "Vector2D",
    "Vector2MaterialInput",
    "Vector2f",
    "Vector3d",
    "Vector3f",
    "Vector4",
    "Vector4d",
    "Vector4f",
    "VectorMaterialInput",
];

/// Whether some dispatcher decodes `name` natively under some version.
pub(crate) fn has_native_decoder(name: &str) -> bool {
    DECODED_NATIVE_STRUCTS.binary_search(&name).is_ok()
}

pub(super) fn parse_native_struct(
    r: &mut Reader,
    name: &str,
    ctx: &ParseCtx,
    value_end: u64,
    scope: StructScope,
) -> Result<Option<Value>> {
    if let Some(v) = anim::parse_anim_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    if let Some(v) = math::parse_math_struct(r, name, ctx)? {
        return Ok(Some(v));
    }
    if let Some(v) = scalar::parse_scalar_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    if let Some(v) = material::parse_material_input_struct(r, name, ctx)? {
        return Ok(Some(v));
    }
    if let Some(v) = material::parse_material_override_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    if let Some(v) = slate::parse_slate_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    if let Some(v) = sequencer::parse_sequencer_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    if let Some(v) = graph::parse_graph_pin_struct(r, name, ctx)? {
        return Ok(Some(v));
    }
    if let Some(v) = gameplay::parse_gameplay_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    if let Some(v) = state_tree::parse_state_tree_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    if let Some(v) = mesh_cloth::parse_mesh_cloth_struct(r, name, ctx, value_end, scope)? {
        return Ok(Some(v));
    }
    if let Some(v) = pcg::parse_pcg_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    if let Some(v) = chaos::parse_chaos_struct(r, name, ctx, value_end)? {
        return Ok(Some(v));
    }
    niagara::parse_niagara_struct(r, name, ctx, value_end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::name::NameMap;
    use crate::pin::PinSerCtx;
    use crate::property::native_structs::NATIVE_SERIALIZER_STRUCTS;
    use crate::structured_value::Value;
    use crate::version::{
        FAnimPhysObjectVersion, FCoreObjectVersion, FEditorObjectVersion,
        FFortniteMainBranchObjectVersion, FFortniteReleaseBranchCustomObjectVersion,
        FFrameworkObjectVersion, FInstancedStructCustomVersion, FNiagaraCustomVersion,
        FPropertyBagCustomVersion, FReleaseObjectVersion, FSequencerObjectVersion,
        FStateTreeInstanceStorageCustomVersion, FUE5ReleaseStreamObjectVersion,
        SerializationPolicy, ue4, ue5,
    };
    use std::collections::BTreeSet;

    fn latest_policy() -> SerializationPolicy {
        SerializationPolicy {
            saving_engine: *crate::version::RELEASES.last().unwrap(),
            niagara_version: FNiagaraCustomVersion::LatestVersion,
            fortnite_main_version: FFortniteMainBranchObjectVersion::LatestVersion,
            instanced_struct_version: FInstancedStructCustomVersion::LatestVersion,
            state_tree_instance_storage_version:
                FStateTreeInstanceStorageCustomVersion::LatestVersion,
            fortnite_release_version: FFortniteReleaseBranchCustomObjectVersion::LatestVersion,
            property_bag_version: FPropertyBagCustomVersion::LatestVersion,
            ue5_release_stream_version: FUE5ReleaseStreamObjectVersion::LatestVersion,
            editor_version: FEditorObjectVersion::LatestVersion,
            release_object_version: FReleaseObjectVersion::LatestVersion,
            sequencer_version: FSequencerObjectVersion::LatestVersion,
            anim_phys_version: FAnimPhysObjectVersion::LatestVersion,
            core_object_version: FCoreObjectVersion::LatestVersion,
            framework_object_version: FFrameworkObjectVersion::LatestVersion,
        }
    }

    /// (file_version_ue4, file_version_ue5, policy) of the three probe contexts:
    /// a UE4-format package, a 5.0 package and the newest package with every custom
    /// version at its latest value. All custom versions are missing (-1) in the
    /// first two.
    fn probes() -> [(i32, i32, SerializationPolicy); 3] {
        [
            (
                ue4::VER_UE4_AUTOMATIC_VERSION,
                0,
                SerializationPolicy::default(),
            ),
            (
                ue4::VER_UE4_AUTOMATIC_VERSION,
                ue5::LARGE_WORLD_COORDINATES,
                SerializationPolicy::default(),
            ),
            (
                ue4::VER_UE4_AUTOMATIC_VERSION,
                ue5::AUTOMATIC_VERSION,
                latest_policy(),
            ),
        ]
    }

    /// Whether some probe context gets a decoder to claim `name` (anything but
    /// `Ok(None)`, including a decode error on the empty payload).
    fn claimed_by_a_probe(name: &str) -> bool {
        let names = NameMap {
            names: vec!["None".to_string()],
        };
        probes()
            .into_iter()
            .any(|(file_version_ue4, file_version_ue5, serialization)| {
                let ctx = ParseCtx {
                    names: &names,
                    resolve_object: &|_idx: i32| Value::Null,
                    pins: PinSerCtx::default(),
                    soft_object_paths: &[],
                    soft_object_paths_unavailable: false,
                    serialization,
                    file_version_ue4,
                    file_version_ue5,
                    nested_diagnostics: Default::default(),
                    nesting_depth: Default::default(),
                };
                let mut reader = Reader::new(&[]);
                !matches!(
                    parse_native_struct(&mut reader, name, &ctx, 0, StructScope::Property),
                    Ok(None)
                )
            })
    }

    /// Every identifier-shaped string literal in the dispatcher sources: a
    /// superset of the names their `match` arms handle.
    fn source_literals() -> BTreeSet<String> {
        let sources = [
            include_str!("anim.rs"),
            include_str!("chaos.rs"),
            include_str!("gameplay.rs"),
            include_str!("graph.rs"),
            include_str!("material.rs"),
            include_str!("math.rs"),
            include_str!("mesh_cloth.rs"),
            include_str!("niagara.rs"),
            include_str!("pcg.rs"),
            include_str!("scalar.rs"),
            include_str!("sequencer.rs"),
            include_str!("slate.rs"),
            include_str!("state_tree.rs"),
        ];
        let mut literals = BTreeSet::new();
        for source in sources {
            for (index, piece) in source.split('"').enumerate() {
                let is_literal = index % 2 == 1;
                if is_literal
                    && piece.starts_with(|c: char| c.is_ascii_uppercase())
                    && piece.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    literals.insert(piece.to_string());
                }
            }
        }
        literals
    }

    #[test]
    fn decoded_list_is_sorted_and_unique() {
        assert!(
            DECODED_NATIVE_STRUCTS
                .windows(2)
                .all(|pair| pair[0] < pair[1])
        );
    }

    #[test]
    fn every_listed_decoder_claims_its_name_under_some_version() {
        for name in DECODED_NATIVE_STRUCTS {
            assert!(
                claimed_by_a_probe(name),
                "{name} is listed as decoded but no probe context reaches a decoder for it"
            );
        }
    }

    #[test]
    fn every_name_a_dispatcher_claims_is_listed() {
        for name in source_literals() {
            if claimed_by_a_probe(&name) {
                assert!(
                    has_native_decoder(&name),
                    "{name} is claimed by a dispatcher but missing from DECODED_NATIVE_STRUCTS"
                );
            }
        }
    }

    #[test]
    fn inventory_names_without_a_decoder_are_declined_everywhere() {
        for name in NATIVE_SERIALIZER_STRUCTS {
            if !has_native_decoder(name) {
                assert!(
                    !claimed_by_a_probe(name),
                    "{name} is claimed by a dispatcher but missing from DECODED_NATIVE_STRUCTS"
                );
            }
        }
    }
}
