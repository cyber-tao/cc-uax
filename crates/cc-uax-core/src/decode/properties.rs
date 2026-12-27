use super::DecodedExport;
use super::member::distill_member;
use super::window::{ExportSerialWindow, preview_range};
use crate::diagnostic::{Diagnostic, DiagnosticCode};
use crate::model::{OpaqueByteRange, OpaqueReason, OpaqueValue};
use crate::package::read_metadata_values;
use crate::property::{
    BlockOwner, ParseCtx, PropertyParse, PropertyParseStatus, parse_object_properties_report,
};
use crate::reader::{Reader, validate_dynamic_count};
use crate::structured_value::{Value, json};
use crate::version::FEditorObjectVersion;

#[allow(clippy::too_many_arguments)]
pub(super) fn decode_properties_for_export(
    reader: &mut Reader,
    ctx: &ParseCtx,
    window: ExportSerialWindow,
    export_path: &str,
    class_full: &str,
    owner: BlockOwner<'_>,
    capture_properties: bool,
    diagnostics: &mut Vec<Diagnostic>,
    export: &mut DecodedExport,
) {
    let start = window.property_start;
    let end = window.property_end;
    if end < start || reader.seek(start).is_err() {
        return;
    }

    let prop_path = format!("{export_path}/properties");
    let parsed = reader.with_limit(end, |reader| {
        parse_object_properties_report(reader, ctx, end, &prop_path, owner)
    });
    let PropertyParse {
        entries,
        diagnostics: prop_diags,
        mut status,
        decoded_end,
    } = parsed;
    diagnostics.extend(prop_diags);
    // A closed export block needs a real None terminator. On older packages
    // without a script range the serializer may append data immediately after it.
    if matches!(
        status,
        PropertyParseStatus::Complete | PropertyParseStatus::Empty
    ) {
        if decoded_end.is_none() || (window.has_declared_property_range && decoded_end != Some(end))
        {
            let (offset, message) = match decoded_end {
                Some(actual) => (
                    actual,
                    format!(
                        "property list terminator ends at {actual}, before the declared end {end}"
                    ),
                ),
                None => (
                    end,
                    "property list ended without a None terminator".to_owned(),
                ),
            };
            diagnostics.push(
                Diagnostic::warning(
                    DiagnosticCode::PropertyTagTerminatorMissing,
                    &prop_path,
                    message,
                )
                .with_offset(offset),
            );
            status = PropertyParseStatus::FailedAfterEntries;
        } else {
            export.property_block_closed = true;
        }
    }
    export.property_status = Some(status);
    // A non-tagged payload is the one incomplete outcome the tag loop reaches
    // without saying anything: it decodes nothing and leaves the whole window
    // opaque, yet it still counts against tagged-property coverage. Without this
    // the report can be `partial` with an empty `diagnostics` array, which tells a
    // consumer nothing about which export is missing or why.
    if status == PropertyParseStatus::NonTaggedPayload {
        diagnostics.push(
            Diagnostic::warning(
                DiagnosticCode::ExportPayloadNotTagged,
                &prop_path,
                format!(
                    "export payload does not start with a tagged property block; the declared range [{start}, {end}) is retained as opaque evidence"
                ),
            )
            .with_offset(start)
            .with_context(json!({
                "class": class_full,
                "declared_property_range": window.has_declared_property_range,
                "range_start": start,
                "range_end": end,
            })),
        );
    }

    if let Some(member) = distill_member(&entries) {
        export.member = Some(member);
    }
    // The tag loop reports the last offset it consumed as evidence. A non-tagged
    // payload decodes nothing, and a failed parse stops at its last completed
    // property, so neither can claim bytes it did not decode; whatever is left
    // over becomes classified opaque tail instead.
    let block_end = if matches!(status, PropertyParseStatus::NonTaggedPayload) {
        start
    } else {
        decoded_end.unwrap_or(start).clamp(start, end)
    };
    // The tag loop's own stopping point is what later decides whether the block
    // closed; decoders that follow it extend the decoded range, not this mark.
    export.property_block_end = Some(block_end);
    export.claim_span(start, block_end);
    if capture_properties {
        export.properties = Some(entries);
        // Known post-property serializers continue from where the tag loop
        // stopped, so anything they consume extends the decoded range.
        if export.property_block_closed
            && reader.seek(block_end).is_ok()
            && consume_known_post_property_data(
                reader,
                ctx,
                window,
                class_full,
                export,
                diagnostics,
            )
        {
            // These serializers run after UObject::Serialize, so they may extend
            // past the declared property range but never past the export.
            export.claim_span(block_end, reader.pos().clamp(block_end, window.serial_end));
        }
    }
}

/// Runs the serializers that follow an export's tagged properties. Returns
/// whether the reader's position is now decoded evidence; a failed decode leaves
/// the cursor where it was so the region stays classified opaque rather than
/// being counted as consumed.
fn consume_known_post_property_data(
    reader: &mut Reader,
    ctx: &ParseCtx,
    window: ExportSerialWindow,
    class_full: &str,
    export: &mut DecodedExport,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    // The maps follow `UObject::Serialize`, i.e. they sit *after* the declared
    // property range on packages that declare one (1010–1013): bounding this by
    // `property_end` made the decoder unreachable on exactly those packages and
    // filed every Blueprint's tooltips and categories as class payload.
    if class_full != "/Script/CoreUObject.MetaData" || reader.pos() >= window.serial_end {
        return false;
    }
    let metadata_start = reader.pos();
    match parse_package_metadata_tail(reader, ctx, window.serial_end) {
        Ok(metadata) => {
            export.metadata = Some(metadata);
            true
        }
        Err(err) => {
            let message = format!("failed to parse PackageMetaData payload: {err:#}");
            diagnostics.push(
                Diagnostic::warning(
                    DiagnosticCode::MetadataUndecoded,
                    format!("{}/metadata", export.identity.path()),
                    &message,
                )
                .with_offset(metadata_start),
            );
            let payload = preview_range(reader, metadata_start, window.serial_end);
            export.metadata = Some(Value::opaque(OpaqueValue {
                reason: OpaqueReason::MetadataUndecoded,
                message,
                type_name: Some("PackageMetaData".to_owned()),
                byte_range: OpaqueByteRange {
                    start: payload.start,
                    end: payload.end,
                    size: payload.size,
                    preview: payload.preview,
                },
            }));
            let _ = reader.seek(metadata_start);
            false
        }
    }
}

fn parse_package_metadata_tail(
    reader: &mut Reader,
    ctx: &ParseCtx,
    end: u64,
) -> anyhow::Result<Value> {
    // UDEPRECATED_MetaData::Serialize runs `Super::Serialize` first,
    // so the maps do not start at the property terminator: UObject::Serialize
    // appends PossiblySerializeObjectGuid after the tagged properties (Obj.cpp),
    // and only then does UMetaData write
    //   ObjectMetaDataMap: TMap<FWeakObjectPtr, TMap<FName, FString>>
    //   RootMetaDataMap:   TMap<FName, FString>
    // A serialized FWeakObjectPtr is `Ar << UObject*`, i.e. an FPackageIndex (i32)
    // in a linker-saved package — not a soft object path.
    skip_object_guid_field(reader, end)?;

    let object_count = reader.read_i32_within(end, "object metadata count")?;
    const MIN_OBJECT_ENTRY_BYTES: u64 = 4 + 4; // FPackageIndex + inner map count
    validate_dynamic_count(
        object_count,
        end.saturating_sub(reader.pos()),
        MIN_OBJECT_ENTRY_BYTES,
        "object metadata",
    )?;

    let mut object_metadata = Vec::with_capacity(object_count as usize);
    for _ in 0..object_count {
        let object = (ctx.resolve_object)(reader.read_i32_within(end, "metadata object")?);
        let count = reader.read_i32_within(end, "metadata value count")?;
        let values = read_metadata_values(reader, ctx.names, end, count)?;
        object_metadata.push(json!({ "object": object, "values": values }));
    }

    // The root map exists only from FEditorObjectVersion::RootMetaDataSupport on;
    // a package without that custom version writes nothing here.
    let root_count =
        if ctx.serialization.editor_version >= FEditorObjectVersion::RootMetaDataSupport {
            reader.read_i32_within(end, "root metadata count")?
        } else {
            0
        };
    let root_metadata = read_metadata_values(reader, ctx.names, end, root_count)?;

    Ok(json!({
        "object_metadata": object_metadata,
        "root_metadata": root_metadata,
    }))
}

/// Consumes `UObject::Serialize`'s trailing `PossiblySerializeObjectGuid` so the
/// metadata maps that follow are read from the right offset. Unlike the export
/// tail walk this cannot guess: a malformed field means the whole metadata
/// payload is opaque.
fn skip_object_guid_field(reader: &mut Reader, end: u64) -> anyhow::Result<()> {
    super::read_object_guid_field(reader, end).map(|_| ())
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use crate::name::NameMap;
    use crate::pin::PinSerCtx;
    use crate::version::{SerializationPolicy, ue4, ue5};

    fn push_i32(v: &mut Vec<u8>, x: i32) {
        v.extend_from_slice(&x.to_le_bytes());
    }

    fn push_name(v: &mut Vec<u8>, index: i32) {
        push_i32(v, index);
        push_i32(v, 0);
    }

    fn push_fstring(v: &mut Vec<u8>, s: &str) {
        push_i32(v, (s.len() + 1) as i32);
        v.extend_from_slice(s.as_bytes());
        v.push(0);
    }

    fn metadata_ctx<'a>(names: &'a NameMap, editor_version: i32) -> ParseCtx<'a> {
        ParseCtx {
            names,
            resolve_object: &|index: i32| json!({ "index": index }),
            pins: PinSerCtx::default(),
            soft_object_paths: &[],
            soft_object_paths_unavailable: false,
            serialization: SerializationPolicy {
                editor_version,
                ..SerializationPolicy::default()
            },
            file_version_ue4: ue4::VER_UE4_AUTOMATIC_VERSION,
            file_version_ue5: ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
            nested_diagnostics: Default::default(),
            nesting_depth: Default::default(),
        }
    }

    // UDEPRECATED_MetaData::Serialize runs Super::Serialize first, so the maps
    // start after UObject's PossiblySerializeObjectGuid, not at the property
    // terminator. The regressions this guards: skipping that presence flag,
    // reading the root count up front, and reading the object key as a soft
    // object path — each of which misaligns the stream.
    #[test]
    fn package_metadata_reads_object_guid_then_object_map_then_root_map() {
        let names = NameMap {
            names: vec![
                "BlueprintType".to_string(),
                "PackageLocalizationNamespace".to_string(),
            ],
        };
        let mut data = Vec::new();
        push_i32(&mut data, 0); // PossiblySerializeObjectGuid: not present
        push_i32(&mut data, 1); // object_count
        push_i32(&mut data, 2); // FWeakObjectPtr key = FPackageIndex(2)
        push_i32(&mut data, 1); // value map count
        push_name(&mut data, 0); // FName "BlueprintType"
        push_fstring(&mut data, "true");
        push_i32(&mut data, 1); // root_count, after the object map
        push_name(&mut data, 1); // FName "PackageLocalizationNamespace"
        push_fstring(&mut data, "NS");

        let ctx = metadata_ctx(&names, FEditorObjectVersion::RootMetaDataSupport);
        let mut reader = Reader::new(&data);
        let value = parse_package_metadata_tail(&mut reader, &ctx, data.len() as u64).unwrap();

        let objects = value["object_metadata"].as_array().unwrap();
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0]["object"]["index"].as_i64(), Some(2));
        assert_eq!(objects[0]["values"]["BlueprintType"].as_str(), Some("true"));
        assert_eq!(
            value["root_metadata"]["PackageLocalizationNamespace"].as_str(),
            Some("NS")
        );
        // The full window is consumed with no misalignment.
        assert_eq!(reader.pos(), data.len() as u64);
    }

    // A present object GUID adds 16 bytes between the properties and the maps.
    #[test]
    fn package_metadata_consumes_a_present_object_guid() {
        let names = NameMap {
            names: vec!["ToolTip".to_string()],
        };
        let mut data = Vec::new();
        push_i32(&mut data, 1); // PossiblySerializeObjectGuid: present
        for _ in 0..4 {
            push_i32(&mut data, 0x1234_5678);
        }
        push_i32(&mut data, 1); // object_count
        push_i32(&mut data, -3); // FWeakObjectPtr key = import index
        push_i32(&mut data, 1); // value map count
        push_name(&mut data, 0);
        push_fstring(&mut data, "hint");

        let ctx = metadata_ctx(&names, -1);
        let mut reader = Reader::new(&data);
        let value = parse_package_metadata_tail(&mut reader, &ctx, data.len() as u64).unwrap();

        let objects = value["object_metadata"].as_array().unwrap();
        assert_eq!(objects[0]["object"]["index"].as_i64(), Some(-3));
        assert_eq!(objects[0]["values"]["ToolTip"].as_str(), Some("hint"));
        assert_eq!(reader.pos(), data.len() as u64);
    }

    // Below FEditorObjectVersion::RootMetaDataSupport there is no root map, so
    // reading one would consume bytes belonging to the next serializer.
    #[test]
    fn package_metadata_skips_the_root_map_before_its_custom_version() {
        let names = NameMap {
            names: vec!["ToolTip".to_string()],
        };
        let mut data = Vec::new();
        push_i32(&mut data, 0); // no object guid
        push_i32(&mut data, 0); // object_count
        let consumed = data.len() as u64;
        push_i32(&mut data, 0xDEAD); // belongs to a later serializer

        let ctx = metadata_ctx(&names, FEditorObjectVersion::RootMetaDataSupport - 1);
        let mut reader = Reader::new(&data);
        let value = parse_package_metadata_tail(&mut reader, &ctx, data.len() as u64).unwrap();

        assert!(value["object_metadata"].as_array().unwrap().is_empty());
        assert!(value["root_metadata"].as_object().unwrap().is_empty());
        assert_eq!(reader.pos(), consumed);
    }

    // An FString whose payload runs past the window must fail rather than read
    // into the following export's bytes.
    #[test]
    fn metadata_maps_require_a_name_and_length_before_reading_any_entry() {
        let names = NameMap {
            names: vec!["ToolTip".to_string()],
        };
        let ctx = metadata_ctx(&names, FEditorObjectVersion::RootMetaDataSupport);
        for root in [false, true] {
            let mut bytes = Vec::new();
            push_i32(&mut bytes, 0); // no object GUID
            push_i32(&mut bytes, i32::from(!root));
            if !root {
                push_i32(&mut bytes, 1); // object index
            }
            push_i32(&mut bytes, 1); // root or object metadata entry count
            let entry_start = bytes.len() as u64;
            push_name(&mut bytes, 0);
            push_i32(&mut bytes, 0); // empty FString
            let end = bytes.len() as u64;
            let mut reader = Reader::new(&bytes);
            let err = parse_package_metadata_tail(&mut reader, &ctx, end - 1).unwrap_err();
            assert_eq!(reader.pos(), entry_start, "{err:#}");
            assert!(err.to_string().contains("count out of range"));
            if !root {
                push_i32(&mut bytes, 0); // empty root map
            }
            let parsed =
                parse_package_metadata_tail(&mut Reader::new(&bytes), &ctx, bytes.len() as u64)
                    .unwrap();
            let values = if root {
                &parsed["root_metadata"]
            } else {
                &parsed["object_metadata"][0]["values"]
            };
            assert_eq!(values["ToolTip"].as_str(), Some(""));
        }
    }

    #[test]
    fn package_metadata_value_cannot_read_past_the_window() {
        let names = NameMap {
            names: vec!["ToolTip".to_string()],
        };
        let mut data = Vec::new();
        push_i32(&mut data, 0); // no object guid
        push_i32(&mut data, 1); // object_count
        push_i32(&mut data, 1); // object key
        push_i32(&mut data, 1); // value map count
        push_name(&mut data, 0);
        push_i32(&mut data, 64); // FString length beyond the window
        data.extend_from_slice(b"short");

        let ctx = metadata_ctx(&names, -1);
        let mut reader = Reader::new(&data);
        let err = parse_package_metadata_tail(&mut reader, &ctx, data.len() as u64).unwrap_err();
        assert!(format!("{err:#}").contains("metadata value"), "{err:#}");
    }
}
