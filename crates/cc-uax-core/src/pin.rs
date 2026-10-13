use crate::diagnostic::Diagnostic;
use crate::property::{
    BlockOwner, ParseCtx, PropertyParseStatus, parse_object_properties_report, parse_text,
};
use crate::reader::{Guid, Reader};
use crate::structured_value::{Value, json};
use crate::summary::PackageFileSummary;
use crate::version::{
    FBlueprintsObjectVersion, FFrameworkObjectVersion, FReleaseObjectVersion,
    FUE5MainStreamObjectVersion, FUE5ReleaseStreamObjectVersion, ue4, ue5,
};
use anyhow::{Result, bail};

const MAX_PIN_COUNT: i32 = 4096;
/// A serialized nullable PinRef always starts with a bool32. Null entries end
/// there; non-null entries append a PackageIndex and Guid (20 more bytes).
const PIN_REF_MIN_SIZE: u64 = 4;
pub(crate) const CONTAINER_TYPE_NONE: u8 = 0;
pub(crate) const CONTAINER_TYPE_ARRAY: u8 = 1;
pub(crate) const CONTAINER_TYPE_SET: u8 = 2;
pub(crate) const CONTAINER_TYPE_MAP: u8 = 3;
#[cfg(test)]
pub(crate) const PIN_DIRECTION_INPUT: u8 = 0;

#[derive(Clone, Copy)]
pub struct PinSerCtx {
    pub filter_editor_only: bool,
    /// From `FUE5MainStreamObjectVersion::EdGraphPinSourceIndex` on an
    /// `FEdGraphPin` writes its `SourceIndex`.
    pub has_source_index: bool,
    /// From `FReleaseObjectVersion::PinTypeIncludesUObjectWrapperFlag` on an
    /// `FEdGraphPinType` carries its `bIsUObjectWrapper` flag.
    pub has_uobject_wrapper: bool,
    /// From `FUE5ReleaseStreamObjectVersion::SerializeFloatPinDefaultValuesAsSinglePrecision`
    /// on float pin default values are single precision.
    pub has_single_precision_float: bool,
    /// `FileVersionUE5`; a UE5-format package always writes inline pins.
    pub file_version_ue5: i32,
    /// `FileVersionUE4` and the two custom versions that choose the
    /// `FEdGraphPinType` / `FEdGraphTerminalType` layout (`-1` when the package
    /// lacks the custom version). `Default` is the newest layout.
    pub file_version_ue4: i32,
    pub framework_version: i32,
    pub blueprints_version: i32,
}

impl Default for PinSerCtx {
    fn default() -> Self {
        Self {
            filter_editor_only: false,
            has_source_index: false,
            has_uobject_wrapper: false,
            has_single_precision_float: false,
            file_version_ue5: ue5::AUTOMATIC_VERSION,
            file_version_ue4: ue4::VER_UE4_AUTOMATIC_VERSION,
            framework_version: FFrameworkObjectVersion::LatestVersion,
            blueprints_version: FBlueprintsObjectVersion::LatestVersion,
        }
    }
}

impl PinSerCtx {
    /// Whether nodes of this package write their pins inline
    /// (`UEdGraphPin::SerializeAsOwningNode`, `UEdGraphNode::Serialize`): from
    /// `FBlueprintsObjectVersion::EdGraphPinOptimized` on, and always in a
    /// UE5-format package. Before it a node writes no pin stream and its pins are
    /// separate `UEdGraphPin_Deprecated` objects.
    pub fn inline_pins(&self) -> bool {
        self.file_version_ue5 > 0
            || self.blueprints_version >= FBlueprintsObjectVersion::EdGraphPinOptimized
    }

    pub fn from_summary(s: &PackageFileSummary) -> Self {
        let main = s
            .custom_version(FUE5MainStreamObjectVersion::GUID)
            .unwrap_or(-1);
        let release = s.custom_version(FReleaseObjectVersion::GUID).unwrap_or(-1);
        let ue5_release = s
            .custom_version(FUE5ReleaseStreamObjectVersion::GUID)
            .unwrap_or(-1);
        PinSerCtx {
            filter_editor_only: s.filter_editor_only(),
            has_source_index: main >= FUE5MainStreamObjectVersion::EdGraphPinSourceIndex,
            has_uobject_wrapper: release
                >= FReleaseObjectVersion::PinTypeIncludesUObjectWrapperFlag,
            has_single_precision_float: ue5_release
                >= FUE5ReleaseStreamObjectVersion::SerializeFloatPinDefaultValuesAsSinglePrecision,
            file_version_ue5: s.file_version_ue5,
            file_version_ue4: s.file_version_ue4,
            framework_version: s
                .custom_version(FFrameworkObjectVersion::GUID)
                .unwrap_or(-1),
            blueprints_version: s
                .custom_version(FBlueprintsObjectVersion::GUID)
                .unwrap_or(-1),
        }
    }
}

/// How a pin is identified: by the GUID a serialized pin carries, or, for a pin
/// stored as a `UEdGraphPin_Deprecated` object (before
/// `FBlueprintsObjectVersion::EdGraphPinOptimized`), by that object's package index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PinId {
    Guid([u32; 4]),
    Export(i32),
}

impl PinId {
    pub fn guid(guid: Guid) -> Self {
        PinId::Guid(guid.0)
    }

    /// The rendered identifier: GUID hex, or `export:<N>`.
    pub fn render(self) -> String {
        match self {
            PinId::Guid(words) => Guid(words).to_hex(),
            PinId::Export(index) => format!("export:{index}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PinRef {
    pub node_index: i32,
    pub pin_id: PinId,
}

#[derive(Debug, Clone)]
pub struct PinTerminalType {
    pub category: String,
    pub sub_category: String,
    pub sub_category_object: i32,
    pub is_const: bool,
    pub is_weak_pointer: bool,
    pub is_uobject_wrapper: bool,
}

#[derive(Debug, Clone)]
pub struct PinType {
    pub category: String,
    pub sub_category: String,
    pub sub_category_object: i32,
    pub container_type: u8,
    pub value_type: Option<PinTerminalType>,
    pub is_reference: bool,
    pub is_weak_pointer: bool,
    pub member_parent: i32,
    pub member_name: String,
    pub member_guid: Guid,
    pub is_const: bool,
    pub is_uobject_wrapper: bool,
    pub serialize_as_single_precision_float: bool,
}

#[derive(Debug, Clone)]
pub struct PinEditorFlags {
    pub hidden: bool,
    pub not_connectable: bool,
    pub default_value_read_only: bool,
    pub default_value_ignored: bool,
    pub advanced_view: bool,
    pub orphaned_pin: bool,
}

#[derive(Debug, Clone)]
pub struct Pin {
    pub pin_id: PinId,
    pub name: String,
    pub friendly_name: Option<Value>,
    pub source_index: Option<i32>,
    pub tooltip: String,
    pub direction: u8,
    pub category: String,
    pub sub_category: String,
    pub sub_category_object: i32,
    pub default_value: String,
    pub autogenerated_default_value: String,
    pub default_object: i32,
    pub default_text: Value,
    pub linked_to: Vec<PinRef>,
    pub sub_pins: Vec<PinRef>,
    pub parent_pin: Option<PinRef>,
    pub container_type: u8,
    pub value_type: Option<PinTerminalType>,
    pub is_reference: bool,
    pub is_weak_pointer: bool,
    pub member_parent: i32,
    pub member_name: String,
    pub member_guid: Guid,
    pub is_const: bool,
    pub is_uobject_wrapper: bool,
    pub serialize_as_single_precision_float: bool,
    pub persistent_guid: Option<Guid>,
    pub editor_flags: Option<PinEditorFlags>,
    pub reference_pass_through: Option<PinRef>,
}

#[derive(Debug, Clone)]
pub struct UserDefinedPin {
    pub name: String,
    pub pin_type: PinType,
    pub direction: u8,
    pub default_value: String,
}

#[derive(Debug, Clone)]
pub struct PinParse {
    pub object_guid: Option<String>,
    pub pins: Vec<Pin>,
}

pub(crate) fn framework_pin_version(summary: &PackageFileSummary) -> Option<i32> {
    summary.custom_version(FFrameworkObjectVersion::GUID)
}

/// A package claiming more than `FFrameworkObjectVersion::LatestVersion` uses a
/// pin layout this parser has not verified.
pub(crate) fn is_supported_framework_pin_version(version: i32) -> bool {
    version <= FFrameworkObjectVersion::LatestVersion
}

/// Locate the UObject tail that follows a legacy tagged-property stream.
///
/// Packages before `VER_UE5_SCRIPT_SERIALIZATION_OFFSET` do not carry an
/// explicit property end in their export table.  The only sound boundary is
/// the position immediately after the serialized `None` property tag.  A
/// failed/non-tagged property parse must not be treated as a candidate pin
/// offset because doing so can turn arbitrary payload bytes into a plausible
/// pin count.
pub(crate) fn locate_legacy_pin_start(
    r: &mut Reader,
    end: u64,
    ctx: &ParseCtx,
    path: &str,
) -> std::result::Result<u64, Diagnostic> {
    let start = r.pos();
    let parsed = parse_object_properties_report(r, ctx, end, path, BlockOwner::Unknown);
    let property_end = r.pos();
    if matches!(
        parsed.status,
        PropertyParseStatus::Complete | PropertyParseStatus::Empty
    ) && property_end < end
    {
        return Ok(property_end);
    }

    let _ = r.seek(start);
    let diagnostic_codes: Vec<&str> = parsed
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    Err(Diagnostic::warning(
        "legacy_pin_property_boundary_unavailable",
        path,
        "legacy graph-node properties did not end in a usable None terminator; pin offset was not guessed",
    )
    .with_offset(property_end)
    .with_context(json!({
        "property_status": parsed.status.as_str(),
        "property_diagnostics": diagnostic_codes,
        "serial_end": end,
    })))
}

#[cfg(test)]
pub fn direction_label(direction: u8) -> &'static str {
    if direction == PIN_DIRECTION_INPUT {
        "input"
    } else {
        "output"
    }
}

pub fn container_type_label(container_type: u8) -> &'static str {
    match container_type {
        CONTAINER_TYPE_NONE => "none",
        CONTAINER_TYPE_ARRAY => "array",
        CONTAINER_TYPE_SET => "set",
        CONTAINER_TYPE_MAP => "map",
        _ => "unknown",
    }
}

#[cfg(test)]
pub(crate) fn parse_node_pins(
    r: &mut Reader,
    end: u64,
    ctx: &ParseCtx,
    vc: &PinSerCtx,
) -> Option<Vec<Pin>> {
    parse_node_pins_report(r, end, ctx, vc, "/pins")
        .ok()
        .map(|parsed| parsed.pins)
}

pub fn parse_node_pins_report(
    r: &mut Reader,
    end: u64,
    ctx: &ParseCtx,
    vc: &PinSerCtx,
    path: &str,
) -> std::result::Result<PinParse, Diagnostic> {
    let start = r.pos();
    match parse_pins_inner(r, end, ctx, vc) {
        Ok((object_guid, pins)) if r.pos() <= end => Ok(PinParse { object_guid, pins }),
        Ok(_) => {
            let _ = r.seek(start);
            Err(
                Diagnostic::warning("pin_region_overrun", path, "pin parser overran pin region")
                    .with_offset(start),
            )
        }
        Err(err) => {
            let failed_at = r.pos();
            let _ = r.seek(start);
            Err(Diagnostic::warning(
                "pin_parse_failed",
                path,
                format!("pin parser failed: {err:#}"),
            )
            .with_offset(failed_at))
        }
    }
}

/// What a node writes after its tagged block in a package whose pins are separate
/// objects (`PinSerCtx::inline_pins` is false): only `UObject`'s object-GUID
/// field, no pin stream.
pub(crate) fn parse_object_guid_report(
    r: &mut Reader,
    path: &str,
) -> std::result::Result<PinParse, Diagnostic> {
    let start = r.pos();
    let guid = (|| -> Result<Option<String>> {
        if r.read_bool32()? {
            let guid = r.read_guid()?;
            return Ok((!guid.is_zero()).then(|| guid.to_hex()));
        }
        Ok(None)
    })();
    match guid {
        Ok(object_guid) => Ok(PinParse {
            object_guid,
            pins: Vec::new(),
        }),
        Err(err) => {
            let failed_at = r.pos();
            let _ = r.seek(start);
            Err(Diagnostic::warning(
                "pin_parse_failed",
                path,
                format!("object GUID field failed: {err:#}"),
            )
            .with_offset(failed_at))
        }
    }
}

pub(crate) fn parse_user_defined_pins_report(
    r: &mut Reader,
    end: u64,
    ctx: &ParseCtx,
    vc: &PinSerCtx,
    framework_version: i32,
    path: &str,
) -> std::result::Result<Vec<UserDefinedPin>, Diagnostic> {
    let start = r.pos();
    let parsed = (|| -> Result<Vec<UserDefinedPin>> {
        let count = r.read_i32()?;
        if !(0..=MAX_PIN_COUNT).contains(&count) {
            bail!("user-defined pin count out of range: {count}");
        }
        let mut pins = Vec::with_capacity(count as usize);
        for _ in 0..count {
            // From `FFrameworkObjectVersion::PinsStoreFName` on, pin names serialize
            // as FName rather than FString.
            let name = if framework_version >= FFrameworkObjectVersion::PinsStoreFName {
                ctx.names.resolve_raw(r.read_raw_name()?)
            } else {
                r.read_fstring()?
            };
            let (pin_type, direction) =
                if vc.file_version_ue4 >= ue4::VER_UE4_SERIALIZE_PINTYPE_CONST {
                    let pin_type = parse_pin_type(r, ctx, vc)?;
                    (pin_type, r.read_u8()?)
                } else {
                    (parse_legacy_user_pin_type(r)?, USER_PIN_DEFAULT_DIRECTION)
                };
            let default_value = r.read_fstring()?;
            if r.pos() > end {
                bail!("user-defined pin region overrun");
            }
            pins.push(UserDefinedPin {
                name,
                pin_type,
                direction,
                default_value,
            });
        }
        Ok(pins)
    })();

    match parsed {
        Ok(pins) if r.pos() <= end => Ok(pins),
        Ok(_) => {
            let _ = r.seek(start);
            Err(Diagnostic::warning(
                "user_defined_pins_region_overrun",
                path,
                "FUserPinInfo array overran the export serial region",
            )
            .with_offset(start))
        }
        Err(error) => {
            let failed_at = r.pos();
            let _ = r.seek(start);
            Err(Diagnostic::warning(
                "user_defined_pins_parse_failed",
                path,
                format!("failed to parse FUserPinInfo array: {error:#}"),
            )
            .with_offset(failed_at))
        }
    }
}

/// `EGPD_MAX`, the direction `FUserPinInfo`'s constructor leaves when the archive
/// predates `VER_UE4_SERIALIZE_PINTYPE_CONST` and writes none.
const USER_PIN_DEFAULT_DIRECTION: u8 = 2;

/// The `FUserPinInfo` pin type below `VER_UE4_SERIALIZE_PINTYPE_CONST`
/// (`operator<<(FArchive&, FUserPinInfo&)`): `bIsArray`, `bIsReference`, the
/// category and sub-category as FStrings, then the sub-category object.
fn parse_legacy_user_pin_type(r: &mut Reader) -> Result<PinType> {
    let is_array = r.read_bool32()?;
    let is_reference = r.read_bool32()?;
    let category = r.read_fstring()?;
    let sub_category = r.read_fstring()?;
    let sub_category_object = r.read_i32()?;
    Ok(PinType {
        category,
        sub_category,
        sub_category_object,
        container_type: if is_array {
            CONTAINER_TYPE_ARRAY
        } else {
            CONTAINER_TYPE_NONE
        },
        value_type: None,
        is_reference,
        is_weak_pointer: false,
        member_parent: 0,
        member_name: String::new(),
        member_guid: Guid([0; 4]),
        is_const: false,
        is_uobject_wrapper: false,
        serialize_as_single_precision_float: false,
    })
}

fn parse_pins_inner(
    r: &mut Reader,
    end: u64,
    ctx: &ParseCtx,
    vc: &PinSerCtx,
) -> Result<(Option<String>, Vec<Pin>)> {
    let has_object_guid = r.read_bool32()?;
    let object_guid = if has_object_guid {
        let guid = r.read_guid()?;
        (!guid.is_zero()).then(|| guid.to_hex())
    } else {
        None
    };
    let count = r.read_i32()?;
    if !(0..=MAX_PIN_COUNT).contains(&count) {
        bail!("pin count out of range: {count}");
    }
    let mut pins = Vec::with_capacity(count as usize);
    for _ in 0..count {
        if r.read_bool32()? {
            bail!("owning pin entry is null");
        }
        let _wrapper_node = r.read_i32()?;
        let _wrapper_guid = r.read_guid()?;
        let pin = parse_pin(r, end, ctx, vc)?;
        pins.push(pin);
        if r.pos() > end {
            bail!("pin region overrun");
        }
    }
    Ok((object_guid, pins))
}

fn parse_pin(r: &mut Reader, end: u64, ctx: &ParseCtx, vc: &PinSerCtx) -> Result<Pin> {
    let _owning_node = r.read_i32()?;
    let pin_id = PinId::guid(r.read_guid()?);
    // `UEdGraphPin::Serialize`: PinName is an FName from
    // `FFrameworkObjectVersion::PinsStoreFName`, an FString before it.
    let name = if vc.framework_version >= FFrameworkObjectVersion::PinsStoreFName {
        ctx.names.resolve_raw(r.read_raw_name()?)
    } else {
        r.read_fstring()?
    };
    let friendly_name = if !vc.filter_editor_only {
        Some(parse_text(r, ctx, end, 0)?)
    } else {
        None
    };
    let source_index = if vc.has_source_index {
        Some(r.read_i32()?)
    } else {
        None
    };
    let tooltip = r.read_fstring()?;
    let direction = r.read_u8()?;
    let pin_type = parse_pin_type(r, ctx, vc)?;
    let default_value = r.read_fstring()?;
    let autogenerated_default_value = r.read_fstring()?;
    let default_object = r.read_i32()?;
    let default_text = parse_text(r, ctx, end, 0)?;
    let linked_to = parse_pin_ref_array(r)?;
    let sub_pins = parse_pin_ref_array(r)?;
    let parent_pin = parse_pin_ref(r)?;
    let reference_pass_through = parse_pin_ref(r)?;
    let (persistent_guid, editor_flags) = if !vc.filter_editor_only {
        let guid = r.read_guid()?;
        let bitfield = r.read_u32()?;
        (
            Some(guid),
            Some(PinEditorFlags {
                hidden: bitfield & (1 << 0) != 0,
                not_connectable: bitfield & (1 << 1) != 0,
                default_value_read_only: bitfield & (1 << 2) != 0,
                default_value_ignored: bitfield & (1 << 3) != 0,
                advanced_view: bitfield & (1 << 4) != 0,
                orphaned_pin: bitfield & (1 << 5) != 0,
            }),
        )
    } else {
        (None, None)
    };
    Ok(Pin {
        pin_id,
        name,
        friendly_name,
        source_index,
        tooltip,
        direction,
        category: pin_type.category,
        sub_category: pin_type.sub_category,
        sub_category_object: pin_type.sub_category_object,
        default_value,
        autogenerated_default_value,
        default_object,
        default_text,
        linked_to,
        sub_pins,
        parent_pin,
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
        editor_flags,
        reference_pass_through,
    })
}

/// `FEdGraphPinType::Serialize` (EdGraphPin.cpp). Below
/// `VER_UE4_EDGRAPHPINTYPE_SERIALIZATION` the struct is tagged, not this layout;
/// callers that decode a struct property check that before calling.
pub(crate) fn parse_pin_type(r: &mut Reader, ctx: &ParseCtx, vc: &PinSerCtx) -> Result<PinType> {
    let (mut category, sub_category) = read_pin_category_pair(r, ctx, vc)?;
    if vc.file_version_ue4 < ue4::VER_UE4_ADDED_SOFT_OBJECT_PATH {
        rename_asset_category(&mut category);
    }
    let sub_category_object = r.read_i32()?;
    let (container_type, value_type) =
        if vc.framework_version >= FFrameworkObjectVersion::EdGraphPinContainerType {
            let container_type = r.read_u8()?;
            let value_type = if container_type == CONTAINER_TYPE_MAP {
                Some(parse_terminal_type(r, ctx, vc)?)
            } else {
                None
            };
            (container_type, value_type)
        } else {
            let mut is_map = false;
            let mut is_set = false;
            let mut value_type = None;
            if vc.blueprints_version >= FBlueprintsObjectVersion::AdvancedContainerSupport {
                is_map = r.read_bool32()?;
                if is_map {
                    value_type = Some(parse_terminal_type(r, ctx, vc)?);
                }
                is_set = r.read_bool32()?;
            }
            let is_array = r.read_bool32()?;
            // ToPinContainerType(bIsArray, bIsSet, bIsMap)
            let container_type = if is_array {
                CONTAINER_TYPE_ARRAY
            } else if is_set {
                CONTAINER_TYPE_SET
            } else if is_map {
                CONTAINER_TYPE_MAP
            } else {
                CONTAINER_TYPE_NONE
            };
            (container_type, value_type)
        };
    let is_reference = r.read_bool32()?;
    let is_weak_pointer = r.read_bool32()?;
    let (member_parent, member_name, member_guid) =
        if vc.file_version_ue4 >= ue4::VER_UE4_MEMBERREFERENCE_IN_PINTYPE {
            (
                r.read_i32()?,
                ctx.names.resolve_raw(r.read_raw_name()?),
                r.read_guid()?,
            )
        } else {
            (0, String::new(), Guid([0; 4]))
        };
    let is_const = if vc.file_version_ue4 >= ue4::VER_UE4_SERIALIZE_PINTYPE_CONST {
        r.read_bool32()?
    } else {
        false
    };
    let is_uobject_wrapper = if vc.has_uobject_wrapper {
        r.read_bool32()?
    } else {
        false
    };
    let serialize_as_single_precision_float = if vc.has_single_precision_float {
        r.read_bool32()?
    } else {
        false
    };
    Ok(PinType {
        category,
        sub_category,
        sub_category_object,
        container_type,
        value_type,
        is_reference,
        is_weak_pointer,
        member_parent,
        member_name,
        member_guid,
        is_const,
        is_uobject_wrapper,
        serialize_as_single_precision_float,
    })
}

/// Category and sub-category: FNames from `FFrameworkObjectVersion::PinsStoreFName`,
/// FStrings before it.
fn read_pin_category_pair(
    r: &mut Reader,
    ctx: &ParseCtx,
    vc: &PinSerCtx,
) -> Result<(String, String)> {
    if vc.framework_version >= FFrameworkObjectVersion::PinsStoreFName {
        let category = ctx.names.resolve_raw(r.read_raw_name()?);
        let sub_category = ctx.names.resolve_raw(r.read_raw_name()?);
        Ok((category, sub_category))
    } else {
        let category = r.read_fstring()?;
        let sub_category = r.read_fstring()?;
        Ok((category, sub_category))
    }
}

/// The `asset`/`assetclass` to `softobject`/`softclass` rename UE applies on load
/// below `VER_UE4_ADDED_SOFT_OBJECT_PATH`.
fn rename_asset_category(category: &mut String) {
    match category.as_str() {
        "asset" => *category = "softobject".to_string(),
        "assetclass" => *category = "softclass".to_string(),
        _ => {}
    }
}

/// `operator<<(FArchive&, FEdGraphTerminalType&)` (EdGraphNode.cpp). The category
/// rename lives in its FString branch only, as in UE.
fn parse_terminal_type(r: &mut Reader, ctx: &ParseCtx, vc: &PinSerCtx) -> Result<PinTerminalType> {
    let (mut category, sub_category) = read_pin_category_pair(r, ctx, vc)?;
    if vc.framework_version < FFrameworkObjectVersion::PinsStoreFName
        && vc.file_version_ue4 < ue4::VER_UE4_ADDED_SOFT_OBJECT_PATH
    {
        rename_asset_category(&mut category);
    }
    let sub_category_object = r.read_i32()?;
    let is_const = r.read_bool32()?;
    let is_weak_pointer = r.read_bool32()?;
    let is_uobject_wrapper = if vc.has_uobject_wrapper {
        r.read_bool32()?
    } else {
        false
    };
    Ok(PinTerminalType {
        category,
        sub_category,
        sub_category_object,
        is_const,
        is_weak_pointer,
        is_uobject_wrapper,
    })
}

pub(crate) fn parse_pin_ref_array(r: &mut Reader) -> Result<Vec<PinRef>> {
    let count = r.read_i32()?;
    if count < 0 || (count as u64).saturating_mul(PIN_REF_MIN_SIZE) > r.remaining() {
        bail!("pin reference count out of range: {count}");
    }
    let mut refs = Vec::new();
    for _ in 0..count {
        if let Some(pin_ref) = parse_pin_ref(r)? {
            refs.push(pin_ref);
        }
    }
    Ok(refs)
}

fn parse_pin_ref(r: &mut Reader) -> Result<Option<PinRef>> {
    if r.read_bool32()? {
        return Ok(None);
    }
    let node_index = r.read_i32()?;
    let pin_id = PinId::guid(r.read_guid()?);
    Ok(Some(PinRef { node_index, pin_id }))
}
