use super::value::{MapLayout, NativeStructUndecoded, parse_property_value};
use super::{
    BlockOwner, OVERRIDABLE_SERIALIZATION_BIT, PREVIEW_MAX, ParseCtx, PropertyEntry, PropertyParse,
    PropertyParseStatus, property_path_segment, to_hex,
};
use crate::diagnostic::{Diagnostic, DiagnosticCode};
use crate::model::{OpaqueByteRange, OpaqueReason, OpaqueValue};
use crate::name::NameMap;
use crate::reader::{RAW_NAME_BYTES, Reader};
use crate::structured_value::{Value, json};
use crate::version::{ue4, ue5};
use anyhow::{Result, bail};

const MAX_TYPE_NAME_DEPTH: usize = 64;
// FPropertyTag flag bits (EPropertyTagFlags).
const TAG_FLAG_HAS_ARRAY_INDEX: u8 = 0x01;
const TAG_FLAG_HAS_PROPERTY_GUID: u8 = 0x02;
const TAG_FLAG_HAS_PROPERTY_EXTENSIONS: u8 = 0x04;
const TAG_FLAG_HAS_BINARY_OR_NATIVE_SERIALIZE: u8 = 0x08;
const TAG_FLAG_BOOL_TRUE: u8 = 0x10;
const TAG_FLAG_SKIPPED_SERIALIZE: u8 = 0x20;

#[derive(Debug, Clone)]
pub struct TypeName {
    pub name: String,
    pub params: Vec<TypeName>,
}

/// True when a container element inside `ty` is typed only as `StructProperty`,
/// with no `UScriptStruct` name, *and* the payload carries no inner tag to
/// recover it from.
///
/// The legacy `FPropertyTag` layout (below
/// [`ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME`]) records only a container element's
/// *property* type. `FArrayProperty::SerializeItem` compensates by writing a full
/// inner `FPropertyTag` into the payload, so array elements stay decodable — see
/// [`read_inner_array_struct_name`]. `FSetProperty::SerializeItem` and
/// `FMapProperty::SerializeItem` write no such tag, so a set element or map
/// key/value struct is recoverable only from the declaring type: the package's own
/// generated class, or the source-verified [`LEGACY_CONTAINER_TYPES`].
fn has_unnamed_inner_struct(ty: &TypeName, file_version_ue4: i32) -> bool {
    let element_struct_name_is_in_payload = ty.name == "OptionalProperty"
        || (ty.name == "ArrayProperty" && file_version_ue4 >= ue4::VER_UE4_INNER_ARRAY_TAG_INFO);
    ty.params.iter().any(|param| {
        (!element_struct_name_is_in_payload
            && param.name == "StructProperty"
            && param.params.is_empty())
            || has_unnamed_inner_struct(param, file_version_ue4)
    })
}

/// Read the inner `FPropertyTag` that `FArrayProperty::SerializeItem` writes
/// between a struct array's element count and its elements, and return the
/// element's `UScriptStruct` name.
///
/// UE writes this tag whenever the archive predates
/// [`ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME`], is at least
/// [`ue4::VER_UE4_INNER_ARRAY_TAG_INFO`], and the inner property is a struct
/// (PropertyArray.cpp). It is written unconditionally, before the zero-element
/// early-out, and it carries the struct name the container's own tag never
/// records.
pub(super) fn read_inner_array_struct_name(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
) -> Result<String> {
    let name = ctx
        .names
        .read_checked(r, end_limit, "inner array tag name")?;
    if name == "None" || name.is_empty() {
        bail!("inner array property tag is a None terminator");
    }
    let tag = read_legacy_property_tag(r, ctx, end_limit, name, BlockOwner::Unknown)?;
    if tag.type_name.name != "StructProperty" {
        bail!(
            "inner array property tag declares {} rather than StructProperty",
            tag.type_name.name
        );
    }
    match tag.type_name.param(0) {
        Some(param) if !param.name.is_empty() && param.name != "None" => Ok(param.name.clone()),
        _ => bail!("inner array property tag carries no struct name"),
    }
}

/// The `FProperty` class names a tag's type may carry (`FPropertyTag::Type`,
/// UE5.0–5.8): the `IMPLEMENT_FIELD` registrations of the property classes in
/// CoreUObject (`Class.cpp`, `UnrealType.cpp` and the property headers). The
/// `V*`/`Verse*` classes exist in 5.5–5.8 and `LargeWorldCoordinatesRealProperty`
/// from 5.0; no release declares `FVerseFunctionProperty`. Kept in one hand-written
/// list so the tag loop can tell a real tag from bytes that merely resolved to a
/// name.
const PROPERTY_TYPE_NAMES: &[&str] = &[
    "BoolProperty",
    "Int8Property",
    "Int16Property",
    "IntProperty",
    "Int64Property",
    "ByteProperty",
    "UInt16Property",
    "UInt32Property",
    "UInt64Property",
    "FloatProperty",
    "DoubleProperty",
    "EnumProperty",
    "NameProperty",
    "StrProperty",
    "Utf8StrProperty",
    "AnsiStrProperty",
    "TextProperty",
    "ObjectProperty",
    "ClassProperty",
    "WeakObjectProperty",
    "ObjectPtrProperty",
    "ClassPtrProperty",
    "InterfaceProperty",
    "LazyObjectProperty",
    "SoftObjectProperty",
    "SoftClassProperty",
    "AssetObjectProperty",
    "AssetClassProperty",
    "DelegateProperty",
    "MulticastDelegateProperty",
    "MulticastInlineDelegateProperty",
    "MulticastSparseDelegateProperty",
    "FieldPathProperty",
    "OptionalProperty",
    "StructProperty",
    "ArrayProperty",
    "SetProperty",
    "MapProperty",
    "VerseValueProperty",
    "VerseStringProperty",
    "VerseDynamicProperty",
    "VValueProperty",
    "VRestValueProperty",
    "VCellProperty",
    "VerseClassProperty",
    "LargeWorldCoordinatesRealProperty",
];

pub(crate) fn is_property_type_name(name: &str) -> bool {
    PROPERTY_TYPE_NAMES.contains(&name)
}

/// Whether every element of this container has the same on-disk width, so a
/// decode that stops short of the declared window proves the element layout was
/// misread. Soft references, strings, text, structs, delegates and field paths
/// are variable-width and stay out.
fn is_fixed_width_container(ty: &TypeName) -> bool {
    const FIXED_WIDTH_ELEMENTS: &[&str] = &[
        "BoolProperty",
        "Int8Property",
        "Int16Property",
        "IntProperty",
        "Int64Property",
        "ByteProperty",
        "UInt16Property",
        "UInt32Property",
        "UInt64Property",
        "FloatProperty",
        "DoubleProperty",
        "EnumProperty",
        "NameProperty",
        "ObjectProperty",
        "ClassProperty",
        "WeakObjectProperty",
        "ObjectPtrProperty",
        "ClassPtrProperty",
        "InterfaceProperty",
        "LazyObjectProperty",
    ];
    matches!(
        ty.name.as_str(),
        "ArrayProperty" | "SetProperty" | "MapProperty"
    ) && ty
        .params
        .iter()
        .all(|param| FIXED_WIDTH_ELEMENTS.contains(&param.name.as_str()))
}

fn fallback_code(unnamed_inner_struct: bool) -> DiagnosticCode {
    if unnamed_inner_struct {
        DiagnosticCode::PropertyTagMissingInnerStructName
    } else {
        DiagnosticCode::PropertyValueFallback
    }
}

/// The value kept for a property whose payload could not be decoded: an opaque
/// range over the whole value window, attributed to the legacy tag's missing
/// inner struct name when that is the cause.
fn fallback_value(
    unnamed_inner_struct: bool,
    tag: &PropertyTag,
    message: String,
    value_start: u64,
    value_end: u64,
    preview: &[u8],
) -> Value {
    Value::opaque(OpaqueValue {
        reason: if unnamed_inner_struct {
            OpaqueReason::MissingInnerStructName
        } else {
            OpaqueReason::UndecodedValue
        },
        message,
        type_name: Some(tag.type_name.display()),
        byte_range: OpaqueByteRange {
            start: value_start,
            end: value_end,
            size: tag.size.max(0) as u64,
            preview: to_hex(preview),
        },
    })
}

impl TypeName {
    pub(crate) fn leaf(name: String) -> Self {
        TypeName {
            name,
            params: Vec::new(),
        }
    }

    pub(crate) fn with_params(name: String, params: Vec<TypeName>) -> Self {
        TypeName { name, params }
    }

    /// A `StructProperty` carrying a resolved `UScriptStruct` name, shaped the same
    /// way a complete type name would carry it.
    pub(crate) fn struct_of(struct_name: String) -> Self {
        Self::with_params("StructProperty".to_string(), vec![Self::leaf(struct_name)])
    }

    /// A `ByteProperty` known to hold enum names, shaped the way a complete type
    /// name carries the enum: the only fact the value decoder needs is that a
    /// parameter is present.
    pub(crate) fn byte_enum_of(enum_name: String) -> Self {
        Self::with_params("ByteProperty".to_string(), vec![Self::leaf(enum_name)])
    }

    pub fn parse(r: &mut Reader, names: &NameMap, end_limit: u64) -> Result<Self> {
        let mut flat: Vec<(String, i32)> = Vec::new();
        let mut remaining: i64 = 1;
        let mut guard = 0usize;
        while remaining > 0 {
            let name = names.read_checked(r, end_limit, "type name node")?;
            let inner = r.read_i32_within(end_limit, "type name parameter count")?;
            if !(0..=4096).contains(&inner) {
                bail!("type name inner parameter count out of range: {inner}");
            }
            flat.push((name, inner));
            remaining += inner as i64 - 1;
            guard += 1;
            if guard > 8192 {
                bail!("too many type name nodes, data may be corrupt");
            }
        }
        let mut pos = 0usize;
        let ty = Self::build(&flat, &mut pos, 0)?;
        if pos != flat.len() {
            bail!("type name tree did not consume all nodes");
        }
        Ok(ty)
    }

    fn build(flat: &[(String, i32)], pos: &mut usize, depth: usize) -> Result<TypeName> {
        if depth > MAX_TYPE_NAME_DEPTH {
            bail!("type name nesting exceeds {MAX_TYPE_NAME_DEPTH}");
        }
        if *pos >= flat.len() {
            bail!("type name tree is incomplete");
        }
        let (name, inner) = flat[*pos].clone();
        *pos += 1;
        let mut params = Vec::new();
        for _ in 0..inner {
            params.push(Self::build(flat, pos, depth + 1)?);
        }
        Ok(TypeName { name, params })
    }

    pub fn display(&self) -> String {
        if self.params.is_empty() {
            self.name.clone()
        } else {
            let inner: Vec<String> = self.params.iter().map(TypeName::display).collect();
            format!("{}({})", self.name, inner.join(","))
        }
    }

    pub(crate) fn param(&self, i: usize) -> Option<&TypeName> {
        self.params.get(i)
    }
}

struct PropertyTag {
    name: String,
    type_name: TypeName,
    size: i32,
    array_index: i32,
    guid: Option<String>,
    is_binary_native: bool,
    bool_val: bool,
    is_skipped: bool,
    map_layout: MapLayout,
}

impl PropertyTag {
    fn decode_payload(&self, r: &mut Reader, ctx: &ParseCtx, end: u64) -> Result<Value> {
        // Binary bools store their value in the tag. A skipped property
        // writes no value at all (FPropertyTag::SerializeTaggedProperty).
        if (self.is_skipped || self.type_name.name == "BoolProperty") && self.size != 0 {
            bail!(
                "tag-only property declares {} payload bytes, expected zero",
                self.size
            );
        }
        if self.is_skipped {
            return Ok(json!({ "@skipped": true }));
        }
        if self.type_name.name == "BoolProperty" {
            return Ok(json!(self.bool_val));
        }
        parse_property_value(
            r,
            &self.type_name,
            ctx,
            self.is_binary_native,
            self.map_layout,
            end,
        )
    }
}

/// Before complete type names, FOptionalProperty::SerializeItem writes a single
/// FPropertyTag, including its own size and BoolVal, without a None terminator.
pub(super) fn read_legacy_optional_value(
    r: &mut Reader,
    ctx: &ParseCtx,
    expected: Option<&TypeName>,
    limit: u64,
) -> Result<Value> {
    let depth = ctx.nesting_depth.get();
    if depth >= super::MAX_NESTED_BLOCK_DEPTH {
        bail!("optional value exceeds the tagged nesting limit");
    }
    let tag = read_property_tag(r, ctx, limit, BlockOwner::Unknown)?
        .ok_or_else(|| anyhow::anyhow!("missing optional value tag"))?;
    if let Some(expected) = expected
        && tag.type_name.name != expected.name
    {
        bail!(
            "optional value tag declares {} instead of {}",
            tag.type_name.name,
            expected.name
        );
    }
    let size = u64::try_from(tag.size)?;
    r.ensure_within(limit, size, "optional value")?;
    let end = r.pos() + size;
    ctx.nesting_depth.set(depth + 1);
    let result = r.with_limit(end, |r| tag.decode_payload(r, ctx, end));
    ctx.nesting_depth.set(depth);
    let value = result?;
    if r.pos() != end {
        bail!("optional value did not fill its declared {size}-byte window");
    }
    Ok(value)
}

pub(crate) fn parse_properties_report(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    path: &str,
    owner: BlockOwner<'_>,
) -> PropertyParse {
    let mut entries = Vec::new();
    let mut diagnostics = Vec::new();
    let mut status = PropertyParseStatus::Complete;
    // Highest offset this loop actually consumed as evidence. It only advances
    // past a completed tag/value pair or the `None` terminator, so a failed parse
    // never donates its leftover cursor to the export's decoded byte total.
    let mut decoded_end = None;
    let mut guard = 0usize;
    loop {
        guard += 1;
        if guard > 1_000_000 {
            status = PropertyParseStatus::FailedAfterEntries;
            diagnostics.push(
                Diagnostic::warning(
                    DiagnosticCode::PropertyGuardLimitReached,
                    path,
                    "stopped after 1000000 properties; data may be corrupt",
                )
                .with_offset(r.pos()),
            );
            break;
        }
        if r.pos().saturating_add(RAW_NAME_BYTES) > end_limit {
            status = if entries.is_empty() {
                if r.pos() >= end_limit {
                    PropertyParseStatus::Empty
                } else {
                    PropertyParseStatus::NonTaggedPayload
                }
            } else {
                diagnostics.push(
                    Diagnostic::warning(
                        DiagnosticCode::PropertyTagTerminatorMissing,
                        path,
                        "property list ended before a complete None tag could be read",
                    )
                    .with_offset(r.pos()),
                );
                PropertyParseStatus::FailedAfterEntries
            };
            let _ = r.seek(end_limit);
            break;
        }
        let tag_start = r.pos();
        let prop_index_path = format!("{path}/{}", entries.len());
        let tag = match read_property_tag(r, ctx, end_limit, owner) {
            Ok(Some(tag)) => tag,
            Ok(None) => {
                if entries.is_empty() {
                    status = PropertyParseStatus::Empty;
                }
                // The terminator is consumed evidence: the block closed here.
                decoded_end = Some(r.pos());
                break;
            }
            Err(err) => {
                if entries.is_empty() {
                    status = PropertyParseStatus::NonTaggedPayload;
                    let _ = r.seek(end_limit);
                    break;
                }
                status = PropertyParseStatus::FailedAfterEntries;
                diagnostics.push(
                    Diagnostic::warning(
                        DiagnosticCode::PropertyTagParseFailed,
                        prop_index_path,
                        format!("failed to parse property tag: {err:#}"),
                    )
                    .with_offset(tag_start),
                );
                break;
            }
        };
        // A payload that never was a tagged block can still yield a "tag" when its
        // first bytes happen to be a valid name index: on real Control Rig assets
        // the fabricated tag was named after a gizmo library path. A tag whose type
        // is not a property class is not a tag, and while nothing has decoded yet
        // that is the whole window's verdict rather than one bad entry.
        if entries.is_empty() && !is_property_type_name(&tag.type_name.name) {
            status = PropertyParseStatus::NonTaggedPayload;
            let _ = r.seek(end_limit);
            break;
        }
        let prop_path = format!(
            "{path}/{}",
            property_path_segment(&tag.name, tag.array_index)
        );

        if tag.size < 0 {
            status = PropertyParseStatus::FailedAfterEntries;
            diagnostics.push(
                Diagnostic::warning(
                    DiagnosticCode::PropertyNegativeSize,
                    prop_path,
                    format!("property '{}' has negative size {}", tag.name, tag.size),
                )
                .with_offset(tag_start),
            );
            break;
        }
        let value_start = r.pos();
        let aligned = value_start.saturating_add(tag.size as u64);
        if aligned > end_limit {
            if entries.is_empty() {
                status = PropertyParseStatus::NonTaggedPayload;
                let _ = r.seek(end_limit);
                break;
            }
            status = PropertyParseStatus::FailedAfterEntries;
            diagnostics.push(
                Diagnostic::warning(
                    DiagnosticCode::PropertyValueOverrunsWindow,
                    prop_path,
                    format!(
                        "property '{}' value range [{value_start}, {aligned}) exceeds end {end_limit}",
                        tag.name
                    ),
                )
                .with_offset(value_start),
            );
            break;
        }

        // Only what this property's own decoders push is drained below: an earlier
        // sibling element's entries belong to the enclosing property.
        let nested_mark = ctx.nested_diagnostics.borrow().len();
        let value = {
            let decoded = r.with_limit(aligned, |r| tag.decode_payload(r, ctx, aligned));
            match decoded {
                Ok(v) if r.pos() == aligned => v,
                Ok(_)
                    if r.pos() < aligned
                        && (is_fixed_width_container(&tag.type_name)
                            || tag.type_name.name == "OptionalProperty") =>
                {
                    // Fixed widths and the optional's presence/tag fully describe
                    // the layout. A gap invalidates the decoded value.
                    ctx.nested_diagnostics.borrow_mut().truncate(nested_mark);
                    let consumed_to = r.pos();
                    let gap = aligned - consumed_to;
                    let _ = r.seek(value_start);
                    let n = (tag.size as usize).min(PREVIEW_MAX);
                    let preview = r.read_bytes(n).unwrap_or_default();
                    let message = format!(
                        "decoded property '{}' as {} left {gap} undecoded byte(s): read to {consumed_to}, declared end {aligned}; the value must fill its window to be trustworthy",
                        tag.name,
                        tag.type_name.display()
                    );
                    diagnostics.push(
                        Diagnostic::warning(
                            DiagnosticCode::PropertyValueFallback,
                            prop_path.clone(),
                            message.clone(),
                        )
                        .with_offset(consumed_to)
                        .with_context(json!({
                            "property": tag.name.clone(),
                            "type": tag.type_name.display(),
                            "size": tag.size,
                            "declared_end": aligned,
                            "consumed_to": consumed_to,
                            "unconsumed_bytes": gap,
                            "preview": to_hex(&preview),
                        })),
                    );
                    Value::opaque(OpaqueValue {
                        reason: OpaqueReason::ValueUnderconsumed,
                        message,
                        type_name: Some(tag.type_name.display()),
                        byte_range: OpaqueByteRange {
                            start: value_start,
                            end: aligned,
                            size: tag.size.max(0) as u64,
                            preview: to_hex(&preview),
                        },
                    })
                }
                Ok(v) if r.pos() < aligned => {
                    // Decoder stopped before the declared window end; retain the gap as evidence.
                    let consumed_to = r.pos();
                    let gap = aligned - consumed_to;
                    let preview_len = (gap as usize).min(PREVIEW_MAX);
                    let preview = r.read_bytes(preview_len).unwrap_or_default();
                    diagnostics.push(
                        Diagnostic::warning(
                            DiagnosticCode::PropertyValueIncomplete,
                            prop_path.clone(),
                            format!(
                                "decoded property '{}' as {} left {gap} undecoded byte(s): read to {consumed_to}, declared end {aligned}",
                                tag.name,
                                tag.type_name.display()
                            ),
                        )
                        .with_offset(consumed_to)
                        .with_context(json!({
                            "property": tag.name.clone(),
                            "type": tag.type_name.display(),
                            "size": tag.size,
                            "declared_end": aligned,
                            "consumed_to": consumed_to,
                            "unconsumed_bytes": gap,
                            "preview": to_hex(&preview),
                        })),
                    );
                    v
                }
                Ok(_) => {
                    let consumed_to = r.pos();
                    let _ = r.seek(value_start);
                    let n = (tag.size as usize).min(PREVIEW_MAX);
                    let preview = r.read_bytes(n).unwrap_or_default();
                    let unnamed_struct =
                        has_unnamed_inner_struct(&tag.type_name, ctx.file_version_ue4);
                    let message = format!(
                        "decoded property '{}' as {} past its declared value window: read to {consumed_to}, expected end {aligned}",
                        tag.name,
                        tag.type_name.display()
                    );
                    diagnostics.push(
                        Diagnostic::warning(
                            fallback_code(unnamed_struct),
                            prop_path.clone(),
                            message.clone(),
                        )
                        .with_offset(value_start)
                        .with_context(json!({
                            "property": tag.name.clone(),
                            "type": tag.type_name.display(),
                            "size": tag.size,
                            "preview": to_hex(&preview),
                            "declared_end": aligned,
                            "consumed_to": consumed_to,
                        })),
                    );
                    fallback_value(
                        unnamed_struct,
                        &tag,
                        message,
                        value_start,
                        aligned,
                        &preview,
                    )
                }
                Err(err) => {
                    let _ = r.seek(value_start);
                    let n = (tag.size as usize).min(PREVIEW_MAX);
                    let preview = r.read_bytes(n).unwrap_or_default();
                    let unnamed_struct =
                        has_unnamed_inner_struct(&tag.type_name, ctx.file_version_ue4);
                    let native_undecoded = err
                        .downcast_ref::<NativeStructUndecoded>()
                        .map(|undecoded| undecoded.struct_name.clone());
                    let message = format!(
                        "failed to decode property '{}' as {}: {err:#}",
                        tag.name,
                        tag.type_name.display()
                    );
                    diagnostics.push(
                        Diagnostic::warning(
                            if native_undecoded.is_some() {
                                DiagnosticCode::NativeStructUndecoded
                            } else {
                                fallback_code(unnamed_struct)
                            },
                            prop_path.clone(),
                            message.clone(),
                        )
                        .with_offset(value_start)
                        .with_context(json!({
                            "property": tag.name.clone(),
                            "type": tag.type_name.display(),
                            "size": tag.size,
                            "preview": to_hex(&preview),
                        })),
                    );
                    match native_undecoded {
                        Some(struct_name) => Value::opaque(OpaqueValue {
                            reason: OpaqueReason::NativeSerializerUndecoded,
                            message,
                            type_name: Some(struct_name),
                            byte_range: OpaqueByteRange {
                                start: value_start,
                                end: aligned,
                                size: tag.size.max(0) as u64,
                                preview: to_hex(&preview),
                            },
                        }),
                        None => fallback_value(
                            unnamed_struct,
                            &tag,
                            message,
                            value_start,
                            aligned,
                            &preview,
                        ),
                    }
                }
            }
        };

        // Whatever the value decoders raised inside nested blocks belongs to this
        // property: re-root it here so the report can attribute it, and so it
        // counts toward status like any other warning.
        let nested: Vec<Diagnostic> = ctx
            .nested_diagnostics
            .borrow_mut()
            .drain(nested_mark..)
            .collect();
        for mut nested_diagnostic in nested {
            nested_diagnostic.path = format!("{prop_path}{}", nested_diagnostic.path);
            diagnostics.push(nested_diagnostic);
        }

        let resynced = r.seek(aligned).is_ok();
        entries.push(PropertyEntry {
            name: tag.name,
            type_str: tag.type_name.display(),
            array_index: tag.array_index,
            value,
            guid: tag.guid,
        });
        if !resynced {
            break;
        }
        decoded_end = Some(aligned);
    }
    PropertyParse {
        entries,
        diagnostics,
        status,
        decoded_end,
    }
}

fn read_property_tag(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    owner: BlockOwner<'_>,
) -> Result<Option<PropertyTag>> {
    let name = ctx.names.read_checked(r, end_limit, "tag name")?;
    if name == "None" || name.is_empty() {
        return Ok(None);
    }
    if ctx.file_version_ue5 >= ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME {
        read_complete_property_tag(r, ctx, end_limit, name).map(Some)
    } else {
        read_legacy_property_tag(r, ctx, end_limit, name, owner).map(Some)
    }
}

fn read_complete_property_tag(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    name: String,
) -> Result<PropertyTag> {
    let type_name = TypeName::parse(r, ctx.names, end_limit)?;
    let size = r.read_i32_within(end_limit, "tag size")?;
    let flags = r.read_u8_within(end_limit, "tag flags")?;
    let array_index = if flags & TAG_FLAG_HAS_ARRAY_INDEX != 0 {
        r.read_i32_within(end_limit, "tag array index")?
    } else {
        0
    };
    let guid = if flags & TAG_FLAG_HAS_PROPERTY_GUID != 0 {
        Some(r.read_guid_within(end_limit, "tag property guid")?.to_hex())
    } else {
        None
    };
    let map_layout = if flags & TAG_FLAG_HAS_PROPERTY_EXTENSIONS != 0 {
        parse_extensions(r, end_limit)?
    } else {
        MapLayout::Standard
    };
    Ok(PropertyTag {
        name,
        type_name,
        size,
        array_index,
        guid,
        is_binary_native: flags & TAG_FLAG_HAS_BINARY_OR_NATIVE_SERIALIZE != 0,
        bool_val: flags & TAG_FLAG_BOOL_TRUE != 0,
        is_skipped: flags & TAG_FLAG_SKIPPED_SERIALIZE != 0,
        map_layout,
    })
}

fn read_legacy_property_tag(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    name: String,
    owner: BlockOwner<'_>,
) -> Result<PropertyTag> {
    let property_type = ctx.names.read_checked(r, end_limit, "tag type")?;
    let size = r.read_i32_within(end_limit, "tag size")?;
    let array_index = r.read_i32_within(end_limit, "tag array index")?;
    let (mut type_name, bool_val) = read_legacy_type_name(r, ctx, end_limit, &property_type)?;
    resolve_legacy_container_types(owner, &name, &mut type_name, ctx.file_version_ue4);
    // FPropertyTag stores HasPropertyGuid as uint8 (PropertyTag.h), not a
    // 4-byte FArchive::SerializeBool. Reading it as bool32 desyncs every
    // following tag on UE5.0–5.4 packages (FileVersionUE5 < 1012).
    let guid = if ctx.file_version_ue4 >= ue4::VER_UE4_PROPERTY_GUID_IN_PROPERTY_TAG {
        if r.read_u8_within(end_limit, "tag has property guid")? != 0 {
            Some(r.read_guid_within(end_limit, "tag property guid")?.to_hex())
        } else {
            None
        }
    } else {
        None
    };
    let map_layout =
        if ctx.file_version_ue5 >= ue5::PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION {
            parse_extensions(r, end_limit)?
        } else {
            MapLayout::Standard
        };
    Ok(PropertyTag {
        name,
        type_name,
        size,
        array_index,
        guid,
        is_binary_native: false,
        bool_val,
        is_skipped: false,
        map_layout,
    })
}

/// The declared property type of one element, key or value slot.
#[derive(Clone, Copy)]
enum Slot {
    /// A `StructProperty` of the named `UScriptStruct` (short name).
    Struct(&'static str),
    /// Any other property type, by its `FProperty` class name.
    Prop(&'static str),
}

impl Slot {
    fn type_name(self) -> TypeName {
        match self {
            Slot::Struct(name) => TypeName::struct_of(name.to_string()),
            Slot::Prop(name) => TypeName::leaf(name.to_string()),
        }
    }
}

/// A `TSet`/`TMap`/`TArray` property whose legacy tag cannot name its element
/// types, and the types its declaration gives them.
struct LegacyContainerDeclaration {
    /// Declaring struct or class short names. Empty when the property is declared
    /// on a type whose subclasses appear as the export class (UBlueprintGeneratedClass,
    /// UNiagaraNodeFunctionCall, UMaterialInstance) or on several structs
    /// (FNiagaraParameterStore and its redirection subclass), where only the name
    /// can match; the exact-fit check on the value window remains the guard for those.
    owners: &'static [&'static str],
    property: &'static str,
    /// The element type of a set or array, or the key type of a map.
    key: Option<Slot>,
    value: Option<Slot>,
}

const fn declaration(
    owners: &'static [&'static str],
    property: &'static str,
    key: Option<Slot>,
    value: Option<Slot>,
) -> LegacyContainerDeclaration {
    LegacyContainerDeclaration {
        owners,
        property,
        key,
        value,
    }
}

const fn st(name: &'static str) -> Option<Slot> {
    Some(Slot::Struct(name))
}

const fn pr(name: &'static str) -> Option<Slot> {
    Some(Slot::Prop(name))
}

/// Element struct types of the `TSet`/`TMap` properties whose legacy tag cannot
/// name them, keyed by declaring type and property name.
///
/// Below `PROPERTY_TAG_COMPLETE_TYPE_NAME` a container tag records only the
/// element's *property* type and, unlike `TArray`, sets and maps write no inner
/// tag, so the `UScriptStruct` is otherwise known only to UE's reflection
/// registry. A Blueprint's own variables are named by its generated class
/// (see [`BlockOwner::Class`]); these are the engine declarations, each verified
/// against the UE headers named below. The first group made every UE5.0–5.3
/// Blueprint and Niagara asset `partial` on the reference corpus (UE 5.3 headers):
/// - `UBlueprintGeneratedClass::PropertyGuids` — `TMap<FName, FGuid>`
///   (BlueprintGeneratedClass.h)
/// - `UNiagaraNodeFunctionCall::BoundPinNames` — `TMap<FGuid, FName>`
/// - `UNiagaraNodeParameterMapGet::PinOutputToPinDefaultPersistentId` —
///   `TMap<FGuid, FGuid>`
/// - `FNiagaraParameterStore::ParameterGuidMapping` — `TMap<FNiagaraVariable, FGuid>`
/// - `UNiagaraGraph::VariableToScriptVariable` —
///   `TMap<FNiagaraVariable, TObjectPtr<UNiagaraScriptVariable>>`
/// - `FNiagaraScriptDataInterfaceInfo`’s `InputDescriptions`/`OutputDescriptions`
///   (NiagaraCommon.h) — `TMap<FNiagaraVariableBase, FText>`
/// - `FNiagaraUserRedirectionParameterStore::UserParameterRedirects` —
///   `TMap<FNiagaraVariable, FNiagaraVariable>`
/// - `FNiagaraMessageStore::MessageKeyToMessageMap` — `TMap<FGuid, TObjectPtr<…>>`
/// - `UNiagaraComponent::TemplateParameterOverrides`/`InstanceParameterOverrides` —
///   `TMap<FNiagaraVariableBase, FNiagaraVariant>`
/// - `UAnimSequence::AttributeCurves` —
///   `TMap<FAnimationAttributeIdentifier, FAttributeCurve>`
///
/// The scoped group is declared on a single type, so it matches only under that
/// owner (`FGuid`, `FQuat` and `FLinearColor` are `USTRUCT(immutable)` in
/// NoExportTypes.h, so the keys and values named here are native structs):
/// - `Engine/Source/Runtime/LevelSequence/Public/LevelSequenceBindingReference.h`
///   (5.0–5.3; 5.4 deprecates it): `FLevelSequenceBindingReferences` declares
///   `TMap<FGuid, FLevelSequenceBindingReferenceArray> BindingIdToReferences`,
///   `TSet<FGuid> AnimSequenceInstances` and, from 5.3, `TSet<FGuid>
///   PostProcessInstances`. `FLevelSequenceBindingReferenceArray` is a plain
///   tagged `USTRUCT()`.
/// - `Engine/Plugins/Enterprise/DatasmithContent/Source/DatasmithContent/Public/ObjectTemplates/DatasmithMaterialInstanceTemplate.h`
///   (5.0): `UDatasmithMaterialInstanceTemplate::VectorParameterValues` is
///   `TMap<FName, FLinearColor>`.
/// - `Engine/Plugins/Animation/IKRig/Source/IKRig/Public/Retargeter/IKRetargeter.h`
///   (5.0–5.3): `UIKRetargeter::RetargetPoses` (5.0) and `SourceRetargetPoses` /
///   `TargetRetargetPoses` (5.1 on) are `TMap<FName, FIKRetargetPose>`, and the
///   tagged struct `FIKRetargetPose` declares `TMap<FName, FQuat>
///   BoneRotationOffsets`.
/// - `Engine/Plugins/Experimental/ChaosCaching/Source/ChaosCaching/Public/Chaos/ChaosCache.h`
///   (4.26–5.8): `UChaosCache::EventTracks` is `TMap<FName, FCacheEventTrack>`.
///
/// The last group names the element type of struct arrays below
/// `VER_UE4_INNER_ARRAY_TAG_INFO`, whose payload carries no inner tag:
/// - `UMaterial::ReferencedTextureGuids` and `UMaterialInstance::ReferencedTextureGuids`
///   (Material.h, MaterialInstance.h, 4.0 on; gone by 5.8): `TArray<FGuid>`.
/// - `FKConvexElem::VertexData` (BodySetup.h in 4.0-4.13, ConvexElem.h from 4.14):
///   `TArray<FVector>`.
/// - `UBlueprint::LastEditedDocuments` (Blueprint.h, 4.0 on): `TArray<FEditedDocumentInfo>`;
///   the export class is any Blueprint subclass, so the entry lists no owner.
/// - `UStaticMesh::SourceModels`, `UMaterial::MaterialFunctionInfos` (4.0-4.14),
///   `UMaterialExpressionMaterialFunctionCall::FunctionInputs`/`FunctionOutputs` and
///   `FKAggregateGeom::SphereElems`/`BoxElems`/`SphylElems`/`ConvexElems`
///   (StaticMesh.h, Material.h, MaterialExpressionMaterialFunctionCall.h and
///   BodySetup.h from 4.0, AggregateGeom.h from 4.14): `TArray` of the same-named
///   `FStaticMeshSourceModel`, `FMaterialFunctionInfo`, `FFunctionExpressionInput`,
///   `FFunctionExpressionOutput`, `FKSphereElem`, `FKBoxElem`, `FKSphylElem` and
///   `FKConvexElem`.
///
/// Below `VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT` a set or map tag carries no inner
/// types at all, so every entry also supplies the key and value property types.
///
/// A wrong entry cannot misalign the stream: the value window is still bounded by
/// the tag's `Size`, so a type that does not fit fails into the usual fallback.
const LEGACY_CONTAINER_TYPES: &[LegacyContainerDeclaration] = &[
    declaration(&[], "PropertyGuids", pr("NameProperty"), st("Guid")),
    declaration(&[], "BoundPinNames", st("Guid"), pr("NameProperty")),
    declaration(
        &[],
        "PinOutputToPinDefaultPersistentId",
        st("Guid"),
        st("Guid"),
    ),
    declaration(
        &[],
        "ParameterGuidMapping",
        st("NiagaraVariable"),
        st("Guid"),
    ),
    declaration(
        &[],
        "VariableToScriptVariable",
        st("NiagaraVariable"),
        pr("ObjectProperty"),
    ),
    declaration(
        &[],
        "InputDescriptions",
        st("NiagaraVariableBase"),
        pr("TextProperty"),
    ),
    declaration(
        &[],
        "OutputDescriptions",
        st("NiagaraVariableBase"),
        pr("TextProperty"),
    ),
    declaration(
        &[],
        "UserParameterRedirects",
        st("NiagaraVariable"),
        st("NiagaraVariable"),
    ),
    declaration(
        &[],
        "MessageKeyToMessageMap",
        st("Guid"),
        pr("ObjectProperty"),
    ),
    declaration(
        &[],
        "TemplateParameterOverrides",
        st("NiagaraVariableBase"),
        st("NiagaraVariant"),
    ),
    declaration(
        &[],
        "InstanceParameterOverrides",
        st("NiagaraVariableBase"),
        st("NiagaraVariant"),
    ),
    declaration(
        &[],
        "AttributeCurves",
        st("AnimationAttributeIdentifier"),
        st("AttributeCurve"),
    ),
    declaration(
        &["LevelSequenceBindingReferences"],
        "BindingIdToReferences",
        st("Guid"),
        st("LevelSequenceBindingReferenceArray"),
    ),
    declaration(
        &["LevelSequenceBindingReferences"],
        "AnimSequenceInstances",
        st("Guid"),
        None,
    ),
    declaration(
        &["LevelSequenceBindingReferences"],
        "PostProcessInstances",
        st("Guid"),
        None,
    ),
    declaration(
        &["DatasmithMaterialInstanceTemplate"],
        "VectorParameterValues",
        pr("NameProperty"),
        st("LinearColor"),
    ),
    declaration(
        &["IKRetargeter"],
        "RetargetPoses",
        pr("NameProperty"),
        st("IKRetargetPose"),
    ),
    declaration(
        &["IKRetargeter"],
        "SourceRetargetPoses",
        pr("NameProperty"),
        st("IKRetargetPose"),
    ),
    declaration(
        &["IKRetargeter"],
        "TargetRetargetPoses",
        pr("NameProperty"),
        st("IKRetargetPose"),
    ),
    declaration(
        &["IKRetargetPose"],
        "BoneRotationOffsets",
        pr("NameProperty"),
        st("Quat"),
    ),
    declaration(
        &["ChaosCache"],
        "EventTracks",
        pr("NameProperty"),
        st("CacheEventTrack"),
    ),
    declaration(&[], "ReferencedTextureGuids", st("Guid"), None),
    declaration(&["KConvexElem"], "VertexData", st("Vector"), None),
    declaration(&[], "LastEditedDocuments", st("EditedDocumentInfo"), None),
    declaration(
        &["StaticMesh"],
        "SourceModels",
        st("StaticMeshSourceModel"),
        None,
    ),
    declaration(
        &["Material"],
        "MaterialFunctionInfos",
        st("MaterialFunctionInfo"),
        None,
    ),
    declaration(
        &["MaterialExpressionMaterialFunctionCall"],
        "FunctionInputs",
        st("FunctionExpressionInput"),
        None,
    ),
    declaration(
        &["MaterialExpressionMaterialFunctionCall"],
        "FunctionOutputs",
        st("FunctionExpressionOutput"),
        None,
    ),
    declaration(&["KAggregateGeom"], "SphereElems", st("KSphereElem"), None),
    declaration(&["KAggregateGeom"], "BoxElems", st("KBoxElem"), None),
    declaration(&["KAggregateGeom"], "SphylElems", st("KSphylElem"), None),
    declaration(&["KAggregateGeom"], "ConvexElems", st("KConvexElem"), None),
];

/// The short name of the type `owner` reads the block of, when it has one: a
/// struct name as its tag carried it, or the last segment of a class path.
fn owner_short_name<'o>(owner: BlockOwner<'o>) -> Option<&'o str> {
    let name = match owner {
        BlockOwner::Unknown => return None,
        BlockOwner::Struct(name) => name,
        BlockOwner::Class { name, .. } => name.rsplit(['.', '/']).next().unwrap_or(name),
    };
    (!name.is_empty()).then_some(name)
}

/// Fills in the types a legacy container tag omitted. The declaring type comes
/// first: a generated class of this package names the key and value type of every
/// Blueprint variable (see [`BlockOwner::Class`]), and that beats a table keyed by
/// property name. Otherwise the property must be one whose declaration is known
/// (see [`LEGACY_CONTAINER_TYPES`]) and whose owners, when the entry lists any,
/// include the type being read.
///
/// Three layouts leave something to fill. Below
/// `VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT` a set or map tag carries no inner types
/// (UE takes them from the property, `FMapProperty::SerializeItem`), so they are
/// supplied whole, but only when the declaration names every slot. From it on, a
/// set or map slot that is a bare `StructProperty` gets its struct name. Below
/// `VER_UE4_INNER_ARRAY_TAG_INFO` an array payload carries no inner tag, so a bare
/// `StructProperty` element gets its struct name the same way.
fn resolve_legacy_container_types(
    owner: BlockOwner<'_>,
    property_name: &str,
    type_name: &mut TypeName,
    file_version_ue4: i32,
) {
    let is_bare_struct =
        |param: &TypeName| param.name == "StructProperty" && param.params.is_empty();
    let is_array = type_name.name == "ArrayProperty";
    match type_name.name.as_str() {
        "ArrayProperty" => {
            if file_version_ue4 >= ue4::VER_UE4_INNER_ARRAY_TAG_INFO
                || !type_name.params.first().is_some_and(is_bare_struct)
            {
                return;
            }
        }
        "SetProperty" | "MapProperty" => {
            if !type_name.params.is_empty() && !type_name.params.iter().any(is_bare_struct) {
                return;
            }
        }
        _ => return,
    }
    let reflected_types = match owner {
        BlockOwner::Class {
            reflected: Some(reflected),
            ..
        } => reflected.container_types(property_name, &type_name.name),
        _ => None,
    };
    let (key, value) = if let Some(types) = reflected_types {
        (types.key, types.value)
    } else {
        let owner_name = owner_short_name(owner);
        let Some(declaration) = LEGACY_CONTAINER_TYPES.iter().find(|declaration| {
            declaration.property == property_name
                && (declaration.owners.is_empty()
                    || owner_name.is_some_and(|name| declaration.owners.contains(&name)))
        }) else {
            return;
        };
        (
            declaration.key.map(Slot::type_name),
            declaration.value.map(Slot::type_name),
        )
    };
    if type_name.params.is_empty() {
        match (type_name.name.as_str(), key, value) {
            ("SetProperty", Some(key), _) => type_name.params = vec![key],
            ("MapProperty", Some(key), Some(value)) => type_name.params = vec![key, value],
            _ => {}
        }
        return;
    }
    let fill = |param: Option<&mut TypeName>, declared: Option<TypeName>| {
        if let (Some(param), Some(declared)) = (param, declared)
            && is_bare_struct(param)
            && declared.name == "StructProperty"
            && !declared.params.is_empty()
        {
            *param = declared;
        }
    };
    let mut params = type_name.params.iter_mut();
    fill(params.next(), key);
    if !is_array {
        fill(params.next(), value);
    }
}
fn read_legacy_type_name(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    property_type: &str,
) -> Result<(TypeName, bool)> {
    let name = |r: &mut Reader, field: &str| ctx.names.read_checked(r, end_limit, field);
    let ty = match property_type {
        "StructProperty" => {
            let struct_name = name(r, "tag struct name")?;
            if ctx.file_version_ue4 >= ue4::VER_UE4_STRUCT_GUID_IN_PROPERTY_TAG {
                let _struct_guid = r.read_guid_within(end_limit, "tag struct guid")?;
            }
            TypeName::with_params(property_type.to_string(), vec![TypeName::leaf(struct_name)])
        }
        "BoolProperty" => {
            // FPropertyTag::BoolVal is uint8 on disk (PropertyTag.h, UE5.0–5.8).
            let bool_val = r.read_u8_within(end_limit, "tag bool value")? != 0;
            return Ok((TypeName::leaf(property_type.to_string()), bool_val));
        }
        "ByteProperty" => {
            let enum_name = name(r, "tag enum name")?;
            let params = if enum_name.is_empty() || enum_name == "None" {
                Vec::new()
            } else {
                vec![TypeName::leaf(enum_name)]
            };
            TypeName::with_params(property_type.to_string(), params)
        }
        "EnumProperty" => {
            let enum_name = name(r, "tag enum name")?;
            TypeName::with_params(
                property_type.to_string(),
                vec![
                    TypeName::leaf(enum_name),
                    TypeName::leaf("ByteProperty".into()),
                ],
            )
        }
        "ArrayProperty" => {
            // From `VAR_UE4_ARRAY_PROPERTY_INNER_TAGS` (sic) a legacy `ArrayProperty`
            // tag records its element's property type (PropertyTag.cpp). That is
            // gated separately from the inner tag written into the payload
            // (PropertyArray.cpp).
            let inner = if ctx.file_version_ue4 >= ue4::VAR_UE4_ARRAY_PROPERTY_INNER_TAGS {
                name(r, "tag array inner type")?
            } else {
                "None".to_string()
            };
            TypeName::with_params(property_type.to_string(), vec![TypeName::leaf(inner)])
        }
        "OptionalProperty" => {
            let inner = name(r, "tag optional inner type")?;
            TypeName::with_params(property_type.to_string(), vec![TypeName::leaf(inner)])
        }
        "SetProperty" if ctx.file_version_ue4 >= ue4::VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT => {
            let inner = name(r, "tag set element type")?;
            TypeName::with_params(property_type.to_string(), vec![TypeName::leaf(inner)])
        }
        "MapProperty" if ctx.file_version_ue4 >= ue4::VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT => {
            let key = name(r, "tag map key type")?;
            let value = name(r, "tag map value type")?;
            TypeName::with_params(
                property_type.to_string(),
                vec![TypeName::leaf(key), TypeName::leaf(value)],
            )
        }
        _ => TypeName::leaf(property_type.to_string()),
    };
    Ok((ty, false))
}

fn parse_extensions(r: &mut Reader, end_limit: u64) -> Result<MapLayout> {
    // FPropertyTag::SerializePropertyExtensions in a binary archive writes the uint8
    // extension flags directly (SA_ATTRIBUTE has no presence prefix; the 4-byte
    // presence bool exists only for text archives via SA_OPTIONAL_ATTRIBUTE). If
    // OverridableInformation (0x02) is set, an EOverriddenPropertyOperation byte
    // (uint8) and a 4-byte bExperimentalOverridableLogic bool follow — UE serializes
    // `bool` as a 4-byte int32, hence read_bool32 rather than a single byte.
    // If HasExternalsObjects (0x04) is set (UE5.8+, CPF_ExperimentalExternalObjects),
    // a trailing bExperimentalExternalObjects bool32 follows.
    const HAS_EXTERNAL_OBJECTS_BIT: u8 = 0x04;
    let ext = r.read_u8_within(end_limit, "tag extension flags")?;
    let mut layout = MapLayout::Standard;
    if ext & OVERRIDABLE_SERIALIZATION_BIT != 0 {
        let _override_operation = r.read_u8_within(end_limit, "tag override operation")?;
        if r.read_bool32_within(end_limit, "tag overridable logic flag")? {
            layout = MapLayout::Overridable;
        }
    }
    if ext & HAS_EXTERNAL_OBJECTS_BIT != 0 {
        let _external_objects = r.read_bool32_within(end_limit, "tag external objects flag")?;
    }
    Ok(layout)
}
