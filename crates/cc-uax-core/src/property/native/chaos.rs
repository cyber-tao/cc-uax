use super::ensure_tagged_payload_parsed;
use crate::property::{
    ParseCtx, PropertyEntry, ensure_within_value, entries_to_values,
    parse_struct_properties_report, validate_count,
};
use crate::reader::{RAW_NAME_BYTES, Reader};
use crate::structured_value::{Value, json};
use anyhow::{Result, bail};

// ChaosCaching structs whose `Serialize` follows the tagged block with data.
pub(super) fn parse_chaos_struct(
    r: &mut Reader,
    name: &str,
    ctx: &ParseCtx,
    value_end: u64,
) -> Result<Option<Value>> {
    match name {
        "CacheEventTrack" => parse_cache_event_track(r, ctx, value_end).map(Some),
        _ => Ok(None),
    }
}

/// Event struct a track with no `Struct` falls back to
/// (`FCacheEventTrack::LoadEventsFromArchive`).
const FALLBACK_EVENT_STRUCT: &str = "CacheEventBase";

/// `FCacheEventTrack::Serialize` (CacheEvents.cpp; identical in UE4.26-5.8):
/// `SerializeTaggedProperties` of the track, then one `Struct->SerializeItem` per
/// `TimeStamps` element. The event structs have no native serializer, so each
/// event is a tagged block of its own.
fn parse_cache_event_track(r: &mut Reader, ctx: &ParseCtx, value_end: u64) -> Result<Value> {
    let track = parse_struct_properties_report(r, ctx, value_end, "/properties", "CacheEventTrack");
    ensure_tagged_payload_parsed(&track.status, "CacheEventTrack")?;
    let event_count = match property(&track.entries, "TimeStamps") {
        None => 0,
        Some(Value::Array(items)) => items.len(),
        Some(_) => bail!("CacheEventTrack TimeStamps is not a decoded array"),
    };
    let event_struct = match property(&track.entries, "Struct") {
        None => FALLBACK_EVENT_STRUCT.to_owned(),
        Some(value) if value.is_null() => FALLBACK_EVENT_STRUCT.to_owned(),
        Some(value) => value
            .get("ref")
            .and_then(Value::as_str)
            .and_then(|path| path.rsplit(['.', '/']).next())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| anyhow::anyhow!("CacheEventTrack Struct is not an object reference"))?
            .to_owned(),
    };
    // An empty tagged block is the `None` terminator alone.
    validate_count(
        i32::try_from(event_count)?,
        value_end.saturating_sub(r.pos()),
        RAW_NAME_BYTES,
        "CacheEventTrack events",
    )?;
    let mut events = Vec::with_capacity(event_count);
    for _ in 0..event_count {
        let event = parse_struct_properties_report(r, ctx, value_end, "/properties", &event_struct);
        ensure_tagged_payload_parsed(&event.status, &event_struct)?;
        ensure_within_value(r, value_end, "CacheEventTrack event")?;
        events.push(json!({
            "@struct": event_struct.as_str(),
            "properties": entries_to_values(event.entries),
        }));
    }
    Ok(json!({
        "@struct": "CacheEventTrack",
        "properties": entries_to_values(track.entries),
        "events": events,
    }))
}

fn property<'a>(entries: &'a [PropertyEntry], name: &str) -> Option<&'a Value> {
    entries
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| &entry.value)
}
