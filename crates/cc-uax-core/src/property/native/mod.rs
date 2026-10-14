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

pub(crate) fn parse_native_struct(
    r: &mut Reader,
    name: &str,
    ctx: &ParseCtx,
    value_end: u64,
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
    if let Some(v) = mesh_cloth::parse_mesh_cloth_struct(r, name, ctx, value_end)? {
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
