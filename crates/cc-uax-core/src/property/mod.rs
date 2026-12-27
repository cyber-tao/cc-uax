mod native;
mod native_structs;
mod tag;
mod text;
mod value;

use crate::diagnostic::{Diagnostic, DiagnosticCode};
use crate::model::OpaqueByteRange;
use crate::name::NameMap;
use crate::pin::PinSerCtx;
use crate::reader::Reader;
use crate::structured_value::{Map, Value, json};
use crate::version::SerializationPolicy;
use anyhow::{Result, bail};
use std::borrow::Cow;

pub use tag::TypeName;
pub(crate) use text::parse_text;
pub(crate) use value::{parse_soft_object, read_soft_object_path};

pub(crate) const PREVIEW_MAX: usize = 64;

// The "overridable serialization" bit, shared by EClassSerializationControlExtension
// (object control byte) and EPropertyTagExtension (per-tag extension flags).
pub(crate) const OVERRIDABLE_SERIALIZATION_BIT: u8 = 0x02;

pub struct ParseCtx<'a> {
    pub names: &'a NameMap,
    pub resolve_object: &'a dyn Fn(i32) -> Value,
    pub pins: PinSerCtx,
    pub soft_object_paths: &'a [Value],
    /// The header declared a soft-object-path list that could not be read.
    ///
    /// Distinct from an empty `soft_object_paths`: a package without a list
    /// serializes soft references inline, while one with an unreadable list still
    /// serializes them as an int32 index that cannot be resolved. Without this the
    /// two are indistinguishable and every soft reference is misread as a path.
    pub soft_object_paths_unavailable: bool,
    pub serialization: SerializationPolicy,
    pub file_version_ue4: i32,
    pub file_version_ue5: i32,
    /// Diagnostics raised while decoding a *nested* tagged block — a struct
    /// value, an `FInstancedStruct` payload, a Niagara type definition — that the
    /// value decoders cannot return alongside their `Value`. The enclosing tag
    /// loop drains this after each property and re-roots the paths under that
    /// property, so a failure three levels down still reaches the report and its
    /// status instead of being embedded in a value nobody counts.
    pub nested_diagnostics: std::cell::RefCell<Vec<Diagnostic>>,
    /// How many nested tagged blocks enclose the block being read, so
    /// [`parse_nested_report`] can stop a payload that nests without end.
    pub nesting_depth: std::cell::Cell<u32>,
}

/// Deepest chain of nested tagged blocks decoded. Each level costs stack, and a
/// crafted package can nest structs as deep as its payload is long, so the walk
/// must stop before the stack does. The outermost block counts as one level.
/// Real assets stay far below it: across six real projects the deepest of 1,146
/// sampled assets nests 7 blocks. The same bound as `TypeName`.
pub(crate) const MAX_NESTED_BLOCK_DEPTH: u32 = 64;

/// The type whose tagged block the tag loop is reading. A legacy set/map tag
/// names no element struct; the declaring type is where that name can still
/// come from.
#[derive(Clone, Copy)]
pub enum BlockOwner<'o> {
    /// Nothing is known about the declaring type (native payload internals, tests).
    Unknown,
    /// A struct's own block, under the struct name its tag carried (empty when
    /// the struct itself came out of a legacy container unnamed).
    Struct(&'o str),
    /// An export's block: its class, and that class's reflected declarations
    /// when the class is a `UStruct` export of this package.
    Class {
        name: &'o str,
        reflected: Option<&'o dyn ContainerDeclarations>,
    },
}

/// Key/element and value types a declaration supplies for one legacy container
/// property (a struct slot is a `StructProperty` carrying its short struct name).
pub struct ContainerTypes {
    pub key: Option<TypeName>,
    pub value: Option<TypeName>,
}

/// A source of reflected declarations (implemented by the decode module over
/// the package's own `ChildProperties`); the property module must not depend on
/// `script`.
pub trait ContainerDeclarations {
    /// `None` when this source knows nothing about `property` or declares it as
    /// something other than the container kind the tag carries.
    fn container_types(&self, property: &str, container: &str) -> Option<ContainerTypes>;
}

#[derive(Debug, Clone)]
pub struct PropertyEntry {
    pub name: String,
    pub type_str: String,
    pub array_index: i32,
    pub value: Value,
    pub guid: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PropertyParse {
    pub entries: Vec<PropertyEntry>,
    pub diagnostics: Vec<Diagnostic>,
    pub status: PropertyParseStatus,
    /// Highest offset the tag loop consumed as evidence, or `None` when nothing
    /// was consumed. A failed parse leaves this at the last completed property
    /// so the caller never counts a leftover cursor as decoded bytes.
    pub decoded_end: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PropertyParseStatus {
    #[default]
    Complete,
    Empty,
    /// The window did not open with a readable property tag and the class is not
    /// known to skip `UObject::Serialize`, so the bytes cannot be attributed.
    NonTaggedPayload,
    FailedAfterEntries,
    /// The export never wrote a tagged-property block: either UE recorded a zero
    /// script-serialization range for it (`FileVersionUE5` ≥ 1010), or the class
    /// is one whose `Serialize` is known not to call `Super::Serialize`. The
    /// whole payload is the class's own serializer data, which is expected and
    /// not a tagged-property gap.
    NativeOnly,
}

impl PropertyParseStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            PropertyParseStatus::Complete => "complete",
            PropertyParseStatus::Empty => "empty",
            PropertyParseStatus::NonTaggedPayload => "non_tagged_payload",
            PropertyParseStatus::FailedAfterEntries => "failed_after_entries",
            PropertyParseStatus::NativeOnly => "native_only",
        }
    }

    pub(crate) fn is_output_relevant(self) -> bool {
        matches!(
            self,
            PropertyParseStatus::NonTaggedPayload | PropertyParseStatus::FailedAfterEntries
        )
    }
}

/// The path segment of one property: its name, with `[index]` appended for an
/// element of a static array beyond the first, which shares its name with its
/// siblings and would otherwise share their diagnostics and opaque-region paths.
pub(crate) fn property_path_segment(name: &str, array_index: i32) -> Cow<'_, str> {
    if array_index == 0 {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(format!("{name}[{array_index}]"))
    }
}

/// Renders `props` as the `properties` array of a decoded struct, moving each
/// entry's strings and value instead of copying them.
pub fn entries_to_values(props: Vec<PropertyEntry>) -> Value {
    let arr: Vec<Value> = props
        .into_iter()
        .map(|e| {
            let mut o = Map::with_capacity(5);
            o.insert("name", Value::String(e.name));
            o.insert("type", Value::String(e.type_str));
            if e.array_index != 0 {
                o.insert("array_index", json!(e.array_index));
            }
            o.insert("value", e.value);
            if let Some(g) = e.guid {
                o.insert("guid", Value::String(g));
            }
            Value::Object(o)
        })
        .collect();
    Value::Array(arr)
}

#[cfg(test)]
pub(crate) fn parse_object_properties(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
) -> Vec<PropertyEntry> {
    parse_object_properties_report(r, ctx, end_limit, "/properties", BlockOwner::Unknown).entries
}

pub fn parse_object_properties_report(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    path: &str,
    owner: BlockOwner<'_>,
) -> PropertyParse {
    // A UClass tagged-property block opens with a serialization-control byte
    // (EClassSerializationControlExtension, uint8). When OverridableSerialization-
    // Information (0x02) is set, an EOverriddenPropertyOperation byte (uint8) follows.
    let mut control_diagnostics = Vec::new();
    if ctx.file_version_ue5
        >= crate::version::ue5::PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION
    {
        let control = match r.read_u8_within(end_limit, "object property control") {
            Ok(c) => c,
            Err(err) => {
                return PropertyParse {
                    entries: Vec::new(),
                    diagnostics: vec![
                        Diagnostic::warning(
                            DiagnosticCode::PropertyControlByteReadFailed,
                            path,
                            format!("failed to read object property control byte: {err:#}"),
                        )
                        .with_offset(r.pos()),
                    ],
                    status: PropertyParseStatus::FailedAfterEntries,
                    decoded_end: None,
                };
            }
        };
        if control & OVERRIDABLE_SERIALIZATION_BIT != 0 {
            if let Err(err) = r.read_u8_within(end_limit, "overridden property operation") {
                return PropertyParse {
                    entries: Vec::new(),
                    diagnostics: vec![
                        Diagnostic::warning(
                            DiagnosticCode::PropertyOverrideByteReadFailed,
                            path,
                            format!("failed to read overridden property operation byte: {err:#}"),
                        )
                        .with_offset(r.pos()),
                    ],
                    status: PropertyParseStatus::FailedAfterEntries,
                    decoded_end: None,
                };
            }
            // Overridable serialization rewrites array/map layout into Removed/
            // Modified/Shadowed/Added sub-arrays, which this decoder does not
            // support. Declare it instead of silently decoding the wrong layout.
            control_diagnostics.push(
                Diagnostic::warning(
                    DiagnosticCode::OverridableSerializationUnsupported,
                    path,
                    "export uses overridable serialization; container layout is not decoded and tagged-property values may be unreliable",
                )
                .with_offset(r.pos()),
            );
        }
    }
    // The object-level loop is the root: nested blocks report through
    // `ParseCtx::nested_diagnostics`, which this loop drains per property, so its
    // own diagnostics are returned directly rather than pushed there.
    let mut parsed = tag::parse_properties_report(r, ctx, end_limit, path, owner);
    // The control byte was read before anything proved a tagged block exists. When
    // the first tag turns out not to be one, that byte was payload of a class that
    // never called UObject::Serialize, and reporting overridable serialization
    // from it would be a diagnostic about bytes that were never a control byte.
    if !control_diagnostics.is_empty() && parsed.status != PropertyParseStatus::NonTaggedPayload {
        control_diagnostics.append(&mut parsed.diagnostics);
        parsed.diagnostics = control_diagnostics;
    }
    parsed
}

/// Entries only, for tests that assert decoded values and check the cursor
/// themselves.
///
/// Deliberately test-only: dropping [`PropertyParse::status`] is what let a
/// nested struct report a malformed payload as a successfully decoded empty
/// struct, so no production path may take this shortcut.
#[cfg(test)]
pub(crate) fn parse_properties(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
) -> Vec<PropertyEntry> {
    parse_properties_report(r, ctx, end_limit, "/properties").entries
}

/// Decodes a tagged-property block nested inside a value (a struct payload, an
/// instanced struct, a Niagara type definition). The diagnostics are returned
/// *and* handed to the enclosing loop through [`ParseCtx::nested_diagnostics`]:
/// callers may embed the status in their value, but the report-level accounting
/// happens through the sink, never through the embedded copy.
///
/// The declaring type is unknown here, so this is for native-payload internals;
/// a struct value goes through [`parse_struct_properties_report`].
pub fn parse_properties_report(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    path: &str,
) -> PropertyParse {
    parse_nested_report(r, ctx, end_limit, path, BlockOwner::Unknown)
}

/// [`parse_properties_report`] for the tagged block of the struct named
/// `struct_name`, so a legacy set/map property declared on that struct can have
/// its element structs named.
pub fn parse_struct_properties_report(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    path: &str,
    struct_name: &str,
) -> PropertyParse {
    parse_nested_report(r, ctx, end_limit, path, BlockOwner::Struct(struct_name))
}

pub(crate) fn parse_reflected_struct_properties_report(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    path: &str,
    struct_name: &str,
    declarations: &dyn ContainerDeclarations,
) -> PropertyParse {
    parse_nested_report(
        r,
        ctx,
        end_limit,
        path,
        BlockOwner::Class {
            name: struct_name,
            reflected: Some(declarations),
        },
    )
}

fn parse_nested_report(
    r: &mut Reader,
    ctx: &ParseCtx,
    end_limit: u64,
    path: &str,
    owner: BlockOwner<'_>,
) -> PropertyParse {
    let depth = ctx.nesting_depth.get();
    let parsed = if depth >= MAX_NESTED_BLOCK_DEPTH {
        let diagnostic = Diagnostic::warning(
            DiagnosticCode::PropertyNestingLimitExceeded,
            path,
            format!(
                "tagged blocks nest deeper than {MAX_NESTED_BLOCK_DEPTH} levels; the payload is retained opaque"
            ),
        )
        .with_offset(r.pos());
        PropertyParse {
            entries: vec![],
            diagnostics: vec![diagnostic],
            status: PropertyParseStatus::FailedAfterEntries,
            decoded_end: None,
        }
    } else {
        ctx.nesting_depth.set(depth + 1);
        let parsed = tag::parse_properties_report(r, ctx, end_limit, path, owner);
        ctx.nesting_depth.set(depth);
        parsed
    };
    if !parsed.diagnostics.is_empty() {
        ctx.nested_diagnostics
            .borrow_mut()
            .extend(parsed.diagnostics.iter().cloned());
    }
    parsed
}

pub(crate) fn validate_count(
    count: i32,
    remaining: u64,
    min_bytes_per_item: u64,
    label: &str,
) -> Result<()> {
    crate::reader::validate_dynamic_count(count, remaining, min_bytes_per_item, label)
}

pub(crate) fn ensure_within_value(r: &Reader, value_end: u64, label: &str) -> Result<()> {
    if r.pos() > value_end {
        bail!("{label} overran declared value window");
    }
    Ok(())
}

/// Keep only the bounded preview, advancing over the entire validated range.
fn opaque_byte_range(r: &mut Reader, start: u64, end: u64) -> Result<OpaqueByteRange> {
    let size = end
        .checked_sub(start)
        .ok_or_else(|| anyhow::anyhow!("reversed opaque range"))?;
    r.seek(start)?;
    r.ensure_within(r.limit(), size, "opaque value")?;
    let preview = r.read_bytes(size.min(PREVIEW_MAX as u64) as usize)?;
    r.seek(end)?;
    Ok(OpaqueByteRange {
        start,
        end,
        size,
        preview: to_hex(&preview),
    })
}

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}
