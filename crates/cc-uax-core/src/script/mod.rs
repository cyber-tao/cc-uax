//! `UStruct`, `UFunction` and `UClass` serializer decoding.
//!
//! These classes write their own data after the tagged-property block, which is
//! why a compiled Blueprint always left an export tail behind. The order is fixed
//! by the `Super::Serialize` chain in `Class.cpp`: `UObject` (tagged properties
//! and the object GUID) runs first, then `UField`, then `UStruct`, then the
//! concrete class.
//!
//! `UStruct::Serialize` ends by writing two sizes and then the script itself.
//! They are not interchangeable: `BytecodeBufferSize` is the length of the buffer
//! the VM executes and `SerializedScriptSize` is the number of bytes on disk. The
//! second is what bounds the region here, and `FStructScriptLoader` reads it
//! exactly that way.

pub(crate) mod bytecode;
pub(crate) mod expr_token;
pub(crate) mod field;

use crate::package::Package;
use crate::reader::Reader;
use crate::version::{
    FCoreObjectVersion, FFortniteMainBranchObjectVersion, FFrameworkObjectVersion,
    FReleaseObjectVersion, ue4,
};
use anyhow::{Result, bail};
use bytecode::{BytecodeContext, BytecodeLayout, BytecodeSummary};
use field::{DecodedField, FieldContext, decode_property_list};

/// Whether a class writes compiled script bytecode through `UStruct::Serialize`.
/// Every Blueprint function and generated class does.
pub(crate) fn is_script_bytecode_class(class: &str) -> bool {
    let Some(simple) = class.rsplit(['.', '/']).next() else {
        return false;
    };
    matches!(
        simple,
        "Function" | "DelegateFunction" | "SparseDelegateFunction" | "Class" | "ScriptStruct"
    ) || simple.ends_with("GeneratedClass")
}

/// Whether the export is a reflected class or script struct, whose
/// `ChildProperties` declare the type of every variable an instance of it holds.
/// Its declarations are what a legacy set/map tag on such an instance cannot say.
pub(crate) fn is_reflected_class(class: &str) -> bool {
    is_script_bytecode_class(class) && !is_function_class(class)
}

/// Whether the export is a `UFunction`, which appends its own fields after the
/// script. `UClass` appends a different block, handled as a named remainder.
pub(crate) fn is_function_class(class: &str) -> bool {
    let Some(simple) = class.rsplit(['.', '/']).next() else {
        return false;
    };
    matches!(
        simple,
        "Function" | "DelegateFunction" | "SparseDelegateFunction"
    )
}

#[derive(Debug, Clone)]
pub(crate) struct DecodedScriptStruct {
    pub(crate) super_struct: Option<String>,
    /// The raw `FPackageIndex` behind `super_struct`: positive for an export of
    /// this package, negative for an import, `0` for none.
    pub(crate) super_struct_index: i32,
    pub(crate) children: Vec<String>,
    /// The raw `Children` entries: the head of the `UField::Next` list before
    /// `RemoveUField_Next`, the whole array from it.
    pub(crate) child_indices: Vec<i32>,
    /// `UField::Next` of this export itself, `0` when the package does not write it.
    pub(crate) next_index: i32,
    pub(crate) properties: Vec<DecodedField>,
    pub(crate) bytecode: Option<DecodedBytecode>,
    pub(crate) function: Option<DecodedFunction>,
    pub(crate) class: Option<DecodedClass>,
    /// Offset the decode reached.
    pub(crate) end: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct DecodedBytecode {
    /// `BytecodeBufferSize`: the in-memory length the VM executes.
    pub(crate) buffer_size: u32,
    /// `SerializedScriptSize`: the on-disk length, which bounds the region.
    pub(crate) serialized_size: u32,
    /// What the walk decoded. When `failure` is set this holds the expressions
    /// read before the stream stopped making sense — still real evidence (and
    /// real reference attribution) for that prefix.
    pub(crate) summary: Option<BytecodeSummary>,
    /// Why the walk stopped short, when it did. The region is skipped exactly
    /// either way, because its length is declared, so a failure here costs the
    /// rest of the bytecode evidence and nothing else.
    pub(crate) failure: Option<String>,
    /// The encodings the walk used, and whether it is not the most likely
    /// layout for the package's version (a mainline build between two releases).
    pub(crate) layout: BytecodeLayout,
    pub(crate) fallback: bool,
}

impl DecodedBytecode {
    /// Whether the walk agreed with both declared sizes. The disk total is
    /// enforced by the bounded read; this adds the in-memory total, which is
    /// derived independently from each expression's pointer and name widths.
    pub(crate) fn sizes_agree(&self) -> bool {
        self.summary
            .as_ref()
            .is_some_and(|summary| summary.icode == u64::from(self.buffer_size))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DecodedFunction {
    pub(crate) flags: u32,
    pub(crate) event_graph_function: Option<String>,
    pub(crate) event_graph_call_offset: i32,
}

/// `UClass::Serialize` after the `UStruct` block.
#[derive(Debug, Clone)]
pub(crate) struct DecodedClass {
    /// `FuncMap`: the class's functions by name.
    pub(crate) functions: Vec<(String, String)>,
    pub(crate) class_flags: u32,
    pub(crate) class_within: Option<String>,
    pub(crate) class_config_name: String,
    /// The Blueprint asset this class was generated from.
    pub(crate) class_generated_by: Option<String>,
    pub(crate) interfaces: Vec<String>,
    pub(crate) default_object: Option<String>,
}

/// `EFunctionFlags::FUNC_Net`, which adds the replication offset.
const FUNC_NET: u32 = 0x0000_0040;

pub(crate) struct ScriptStructContext<'a> {
    pub(crate) package: &'a Package,
    pub(crate) capture_bytecode_operations: bool,
    pub(crate) filter_editor_only: bool,
    /// `FFrameworkObjectVersion`; below `RemoveUField_Next` both `UField::Next`
    /// and a single-pointer `Children` list head are still written; from it on,
    /// `Children` is a counted array and `Next` is gone.
    pub(crate) framework_version: i32,
    /// `FCoreObjectVersion`; from `FProperties` on `UStruct::Serialize` writes its
    /// reflected fields as `FField`s (`ChildProperties`) through `SerializeProperties`.
    pub(crate) core_object_version: i32,
    pub(crate) release_object_version: i32,
    pub(crate) fortnite_main_version: i32,
    pub(crate) file_version_ue5: i32,
    pub(crate) file_version_ue4: i32,
    /// Which `EBlueprintTextLiteralType` numbering `EX_TextConst` uses.
    pub(crate) text_literals: bytecode::TextLiteralLayout,
}

impl<'a> ScriptStructContext<'a> {
    pub(crate) fn new(package: &'a Package) -> Self {
        Self {
            package,
            capture_bytecode_operations: false,
            text_literals: bytecode::TextLiteralLayout::for_package(
                package.summary.engine_version.major,
                package.summary.engine_version.minor,
                package
                    .summary
                    .custom_version(FFortniteMainBranchObjectVersion::GUID)
                    .unwrap_or(-1),
            ),
            filter_editor_only: package.summary.filter_editor_only(),
            framework_version: package
                .summary
                .custom_version(FFrameworkObjectVersion::GUID)
                .unwrap_or(-1),
            core_object_version: package
                .summary
                .custom_version(FCoreObjectVersion::GUID)
                .unwrap_or(-1),
            release_object_version: package
                .summary
                .custom_version(FReleaseObjectVersion::GUID)
                .unwrap_or(-1),
            fortnite_main_version: package
                .summary
                .custom_version(FFortniteMainBranchObjectVersion::GUID)
                .unwrap_or(-1),
            file_version_ue5: package.summary.file_version_ue5,
            file_version_ue4: package.summary.file_version_ue4,
        }
    }

    pub(crate) fn keeps_ufield_next(&self) -> bool {
        self.framework_version < FFrameworkObjectVersion::RemoveUField_Next
    }

    pub(crate) fn has_child_properties(&self) -> bool {
        self.core_object_version >= FCoreObjectVersion::FProperties
    }
}

/// Decode the `UStruct` serializer starting at the reader's position, bounded by
/// `end` (the export's serial end).
pub(crate) fn decode_script_struct(
    reader: &mut Reader,
    end: u64,
    class_full: &str,
    ctx: &ScriptStructContext<'_>,
) -> Result<DecodedScriptStruct> {
    // UField::Serialize.
    let next_index = if ctx.keeps_ufield_next() {
        reader.read_i32_within(end, "UField Next")?
    } else {
        0
    };

    let super_struct_index = reader.read_i32_within(end, "SuperStruct")?;
    let super_struct =
        (super_struct_index != 0).then(|| ctx.package.resolve_full_name(super_struct_index));

    let child_indices = if ctx.keeps_ufield_next() {
        // The pre-RemoveUField_Next layout stores the head of a linked list.
        vec![reader.read_i32_within(end, "Children")?]
    } else {
        let count = reader.read_i32_within(end, "Children count")?;
        if count < 0 {
            bail!("Children count out of range: {count}");
        }
        reader.ensure_within(end, (count as u64).saturating_mul(4), "Children")?;
        let mut children = Vec::with_capacity(count as usize);
        for _ in 0..count {
            children.push(reader.read_i32_within(end, "Children entry")?);
        }
        children
    };
    let children = child_indices
        .iter()
        .filter(|&&index| index != 0)
        .map(|&index| ctx.package.resolve_full_name(index))
        .collect();

    let properties = if ctx.has_child_properties() {
        let field_ctx = FieldContext {
            package: ctx.package,
            filter_editor_only: ctx.filter_editor_only,
        };
        decode_property_list(reader, end, &field_ctx)?
    } else {
        Vec::new()
    };

    let bytecode = decode_bytecode(reader, end, ctx)?;

    let function = if is_function_class(class_full) {
        Some(decode_function(reader, end, ctx)?)
    } else {
        None
    };
    let is_script_struct = class_full.rsplit(['.', '/']).next() == Some("ScriptStruct");
    let class = if function.is_none() && !is_script_struct {
        Some(decode_class(reader, end, ctx)?)
    } else {
        None
    };

    Ok(DecodedScriptStruct {
        super_struct,
        super_struct_index,
        children,
        child_indices,
        next_index,
        properties,
        bytecode,
        function,
        class,
        end: reader.pos(),
    })
}

fn decode_bytecode(
    reader: &mut Reader,
    end: u64,
    ctx: &ScriptStructContext<'_>,
) -> Result<Option<DecodedBytecode>> {
    let buffer_size = reader.read_i32_within(end, "BytecodeBufferSize")?;
    let serialized_size = reader.read_i32_within(end, "SerializedScriptSize")?;
    if buffer_size < 0 || serialized_size < 0 {
        bail!("script sizes out of range: buffer {buffer_size}, serialized {serialized_size}");
    }
    if buffer_size == 0 && serialized_size == 0 {
        return Ok(None);
    }
    let start = reader.pos();
    reader.ensure_within(end, serialized_size as u64, "script bytecode")?;
    let script_end = start + serialized_size as u64;

    // The first layout whose walk consumes exactly `SerializedScriptSize` and
    // agrees with `BytecodeBufferSize` wins (two independently declared sizes);
    // when none does, the most likely layout's result is the one reported.
    let candidates = bytecode::layout_candidates(ctx.file_version_ue4, ctx.core_object_version);
    let mut reported = None;
    let mut chosen = None;
    for (position, layout) in candidates.iter().enumerate() {
        reader.seek(start)?;
        let bytecode_ctx = BytecodeContext {
            package: ctx.package,
            capture_operations: ctx.capture_bytecode_operations,
            file_version_ue5: ctx.file_version_ue5,
            release_object_version: ctx.release_object_version,
            fortnite_main_version: ctx.fortnite_main_version,
            text_literals: ctx.text_literals,
            layout: *layout,
        };
        let (summary, failure) = reader.with_limit(script_end, |reader| {
            bytecode::disassemble(reader, script_end, &bytecode_ctx)
        });
        let agrees = failure.is_none() && summary.icode == u64::from(buffer_size as u32);
        let result = (summary, failure, *layout, position > 0);
        if agrees {
            chosen = Some(result);
            break;
        }
        reported.get_or_insert(result);
    }
    let (summary, failure, layout, fallback) = chosen
        .or(reported)
        .expect("layout_candidates yields at least one layout");
    // The region's length is declared, so a failed walk still leaves the stream
    // positioned correctly for whatever the class writes next.
    reader.seek(script_end)?;

    Ok(Some(DecodedBytecode {
        buffer_size: buffer_size as u32,
        serialized_size: serialized_size as u32,
        summary: Some(summary),
        failure,
        layout,
        fallback,
    }))
}

/// `UFunction::Serialize` after `Super::Serialize`.
fn decode_function(
    reader: &mut Reader,
    end: u64,
    ctx: &ScriptStructContext<'_>,
) -> Result<DecodedFunction> {
    reader.ensure_within(end, 4, "FunctionFlags")?;
    let flags = reader.read_u32()?;
    if flags & FUNC_NET != 0 {
        reader.ensure_within(end, 2, "function RepOffset")?;
        reader.read_i16()?;
    }
    // `UFunction::Serialize` (Class.cpp) writes the fast-call pair from
    // `VER_UE4_SERIALIZE_BLUEPRINT_EVENTGRAPH_FASTCALLS_IN_UFUNCTION` (4.8); 4.0-4.7
    // write neither.
    let (event_graph_function, event_graph_call_offset) = if ctx.file_version_ue4
        >= ue4::VER_UE4_SERIALIZE_BLUEPRINT_EVENTGRAPH_FASTCALLS_IN_UFUNCTION
    {
        (
            read_object(reader, end, ctx, "EventGraphFunction")?,
            reader.read_i32_within(end, "EventGraphCallOffset")?,
        )
    } else {
        (None, 0)
    };
    Ok(DecodedFunction {
        flags,
        event_graph_function,
        event_graph_call_offset,
    })
}

/// `UClass::Serialize` after `Super::Serialize`.
///
/// Below `VER_UE4_UCLASS_SERIALIZE_INTERFACES_AFTER_LINKING` UE reads the
/// interface array right after `ClassConfigName`, seeks over it to read
/// `ClassGeneratedBy`, and seeks back, so in the file the interface bytes sit
/// between `ClassConfigName` and `ClassGeneratedBy`; from it on they follow
/// `ClassGeneratedBy`. `bCooked` exists from `VER_UE4_ADD_COOKED_TO_UCLASS`.
/// `SparseClassDataStruct` is serialized only for archives that are neither
/// loading nor saving, so it never reaches a package.
fn decode_class(
    reader: &mut Reader,
    end: u64,
    ctx: &ScriptStructContext<'_>,
) -> Result<DecodedClass> {
    // FuncMap: TMap<FName, TObjectPtr<UFunction>>.
    let count = reader.read_i32_within(end, "FuncMap count")?;
    if count < 0 {
        bail!("FuncMap count out of range: {count}");
    }
    reader.ensure_within(
        end,
        (count as u64).saturating_mul(FUNC_MAP_ENTRY_BYTES),
        "FuncMap",
    )?;
    let mut functions = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let raw = reader.read_raw_name()?;
        let name = ctx.package.names.resolve_raw(raw);
        let target = read_object(reader, end, ctx, "FuncMap entry")?.unwrap_or_default();
        functions.push((name, target));
    }

    reader.ensure_within(end, 4, "ClassFlags")?;
    let class_flags = reader.read_u32()?;
    let class_within = read_object(reader, end, ctx, "ClassWithin")?;
    let class_config_name = {
        let raw = reader.read_raw_name_within(end, "ClassConfigName")?;
        ctx.package.names.resolve_raw(raw)
    };
    let interfaces_first =
        ctx.file_version_ue4 < ue4::VER_UE4_UCLASS_SERIALIZE_INTERFACES_AFTER_LINKING;
    let mut interfaces = Vec::new();
    if interfaces_first {
        interfaces = read_interfaces(reader, end, ctx)?;
    }
    let class_generated_by = read_object(reader, end, ctx, "ClassGeneratedBy")?;
    if !interfaces_first {
        interfaces = read_interfaces(reader, end, ctx)?;
    }

    reader.read_bool32_within(end, "bDeprecatedForceScriptOrder")?;
    reader.read_raw_name_within(end, "UClass reserved name")?;
    if ctx.file_version_ue4 >= ue4::VER_UE4_ADD_COOKED_TO_UCLASS {
        reader.read_bool32_within(end, "bCooked")?;
    }
    let default_object = read_object(reader, end, ctx, "ClassDefaultObject")?;

    Ok(DecodedClass {
        functions,
        class_flags,
        class_within,
        class_config_name,
        class_generated_by,
        interfaces,
        default_object,
    })
}

/// `TArray<FImplementedInterface>`: class, pointer offset, bImplementedByK2.
fn read_interfaces(
    reader: &mut Reader,
    end: u64,
    ctx: &ScriptStructContext<'_>,
) -> Result<Vec<String>> {
    let interface_count = reader.read_i32_within(end, "Interfaces count")?;
    if interface_count < 0 {
        bail!("Interfaces count out of range: {interface_count}");
    }
    reader.ensure_within(
        end,
        (interface_count as u64).saturating_mul(IMPLEMENTED_INTERFACE_BYTES),
        "Interfaces",
    )?;
    let mut interfaces = Vec::with_capacity(interface_count as usize);
    for _ in 0..interface_count {
        let class = read_object(reader, end, ctx, "interface class")?;
        reader.read_i32()?;
        reader.read_u32()?;
        if let Some(class) = class {
            interfaces.push(class);
        }
    }
    Ok(interfaces)
}

/// `FName` key plus an `FPackageIndex` value.
const FUNC_MAP_ENTRY_BYTES: u64 = 12;
/// `FImplementedInterface`: class index, pointer offset, and a 32-bit legacy bool.
const IMPLEMENTED_INTERFACE_BYTES: u64 = 12;

fn read_object(
    reader: &mut Reader,
    end: u64,
    ctx: &ScriptStructContext<'_>,
    what: &str,
) -> Result<Option<String>> {
    let index = reader.read_i32_within(end, what)?;
    Ok((index != 0).then(|| ctx.package.resolve_full_name(index)))
}

/// Named flags for a decoded `UFunction`, so a consumer does not have to carry
/// UE's `EFunctionFlags` table to read the report.
pub(crate) fn function_flag_names(flags: u32) -> Vec<&'static str> {
    const FLAGS: [(u32, &str); 24] = [
        (0x0000_0001, "Final"),
        (0x0000_0002, "RequiredAPI"),
        (0x0000_0004, "BlueprintAuthorityOnly"),
        (0x0000_0008, "BlueprintCosmetic"),
        (0x0000_0040, "Net"),
        (0x0000_0080, "NetReliable"),
        (0x0000_0100, "NetRequest"),
        (0x0000_0200, "Exec"),
        (0x0000_0400, "Native"),
        (0x0000_0800, "Event"),
        (0x0000_1000, "NetResponse"),
        (0x0000_2000, "Static"),
        (0x0000_4000, "NetMulticast"),
        (0x0000_8000, "UbergraphFunction"),
        (0x0001_0000, "MulticastDelegate"),
        (0x0002_0000, "Public"),
        (0x0004_0000, "Private"),
        (0x0008_0000, "Protected"),
        (0x0010_0000, "Delegate"),
        (0x0020_0000, "NetServer"),
        (0x0040_0000, "HasOutParms"),
        (0x0080_0000, "HasDefaults"),
        (0x0100_0000, "NetClient"),
        (0x0200_0000, "DLLImport"),
    ];
    FLAGS
        .iter()
        .filter(|(bit, _)| flags & bit != 0)
        .map(|(_, name)| *name)
        .collect()
}
