//! Kismet script bytecode disassembly.
//!
//! `UStruct::SerializeExpr` — spelled out in `UObject/ScriptSerialization.inl` —
//! is the authority for this format, and the rules below mirror it expression by
//! expression.
//!
//! Two sizes bracket the stream and they are not the same number.
//! `BytecodeBufferSize` counts the *in-memory* buffer the VM executes, where a
//! pointer occupies `sizeof(ScriptPointerType)` (8) and a name occupies
//! `sizeof(FScriptName)` (12). `SerializedScriptSize` counts the *on-disk* bytes,
//! where the same pointer is a 4-byte `FPackageIndex` and the same name is an
//! 8-byte linker `FName`. Both are tracked here, because agreeing with both is a
//! far stronger statement than consuming the right number of file bytes alone.
//!
//! Across UE5.0–5.8 the only changes to this format were new opcodes; every
//! opcode that already existed kept its encoding. The one layout gate a reader
//! must honour is `LARGE_WORLD_COORDINATES`, which widens the vector, rotation
//! and transform constants.
//!
//! UE4 changed a few encodings (`ScriptSerialization.h`, diffed branch by
//! branch): the in-memory name width (4.5), `EX_Let`'s property pointer and
//! `EX_Context`'s r-value type byte (4.9), `EX_TextConst`'s literal-type byte
//! (4.12), `EX_SetArray` (`VER_UE4_CHANGE_SETARRAY_BYTECODE`) and the pointer kind
//! (`UProperty*` objects until `FCoreObjectVersion::FProperties`). The bytecode
//! carries no version of its own, so [`BytecodeLayout`] is chosen from
//! `FileVersionUE4` and, between two releases, confirmed by the declared sizes.

use crate::package::Package;
use crate::reader::{RAW_NAME_BYTES, Reader};
use crate::script::expr_token::{
    self, EX_AddMulticastDelegate, EX_ArrayConst, EX_ArrayGetByRef, EX_Assert, EX_AutoRtfmAbort,
    EX_AutoRtfmAbortIfNot, EX_AutoRtfmStopTransact, EX_AutoRtfmTransact, EX_BindDelegate,
    EX_BitFieldConst, EX_Breakpoint, EX_ByteConst, EX_CallMath, EX_CallMulticastDelegate, EX_Cast,
    EX_ClassContext, EX_ClassSparseDataVariable, EX_ClearMulticastDelegate, EX_ComputedJump,
    EX_Context, EX_Context_FailSilent, EX_CrossInterfaceCast, EX_DefaultVariable,
    EX_DeprecatedOp4A, EX_DoubleConst, EX_DynamicCast, EX_EndArray, EX_EndArrayConst,
    EX_EndFunctionParms, EX_EndMap, EX_EndMapConst, EX_EndOfScript, EX_EndParmValue, EX_EndSet,
    EX_EndSetConst, EX_EndStructConst, EX_False, EX_FieldPathConst, EX_FinalFunction,
    EX_FloatConst, EX_InstanceDelegate, EX_InstanceVariable, EX_InstrumentationEvent,
    EX_Int64Const, EX_IntConst, EX_IntConstByte, EX_IntOne, EX_IntZero, EX_InterfaceContext,
    EX_InterfaceToObjCast, EX_Jump, EX_JumpIfNot, EX_Let, EX_LetBool, EX_LetDelegate,
    EX_LetMulticastDelegate, EX_LetObj, EX_LetValueOnPersistentFrame, EX_LetWeakObjPtr,
    EX_LocalFinalFunction, EX_LocalOutVariable, EX_LocalVariable, EX_LocalVirtualFunction,
    EX_MapConst, EX_MetaCast, EX_NameConst, EX_NoInterface, EX_NoObject, EX_Nothing,
    EX_NothingInt32, EX_ObjToInterfaceCast, EX_ObjectConst, EX_PopExecutionFlow,
    EX_PopExecutionFlowIfNot, EX_PropertyConst, EX_PushExecutionFlow, EX_RemoveMulticastDelegate,
    EX_Return, EX_RotationConst, EX_Self, EX_SetArray, EX_SetConst, EX_SetMap, EX_SetSet, EX_Skip,
    EX_SkipOffsetConst, EX_SoftObjectConst, EX_StringConst, EX_StructConst, EX_StructMemberContext,
    EX_SwitchValue, EX_TextConst, EX_Tracepoint, EX_TransformConst, EX_True, EX_UInt64Const,
    EX_UnicodeStringConst, EX_Vector3fConst, EX_VectorConst, EX_VirtualFunction, EX_WireTracepoint,
};
use crate::version::{
    FCoreObjectVersion, FFortniteMainBranchObjectVersion, ReleaseEra, release_era, ue4, ue5,
};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};

/// `sizeof(ScriptPointerType)` (`ObjectMacros.h`): the in-memory width of every
/// pointer the bytecode stores, regardless of how it is serialized.
const SCRIPT_POINTER_ICODE_BYTES: u64 = 8;

/// `sizeof(FScriptName)`: two `FNameEntryId`s plus the number (4.5 and later).
const SCRIPT_NAME_ICODE_BYTES: u64 = 12;

/// `sizeof(FName)` in the 4.0-4.4 executed buffer: one index and the number.
const LEGACY_NAME_ICODE_BYTES: u64 = 8;

/// On-disk width of an `FPackageIndex`, which is how a linker archive writes any
/// `UObject*` the bytecode references.
const PACKAGE_INDEX_BYTES: u64 = 4;

/// Expression nesting is shallow in compiled Blueprints; this only exists so a
/// corrupt stream cannot recurse without bound.
const MAX_EXPR_DEPTH: u32 = 256;

/// What a bytecode reference points at, so a consumer can tell a called function
/// from a cast target or an asset constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ScriptRefKind {
    /// `EX_ObjectConst`: an asset or object literal.
    Object,
    /// A class literal: cast targets, interface conversions, metaclasses.
    Class,
    /// `EX_FinalFunction`/`EX_CallMath`/`EX_LocalFinalFunction`/delegate calls.
    Function,
    /// `EX_StructConst`'s `UScriptStruct`.
    Struct,
    /// `EX_SoftObjectConst`: a path loaded at runtime, not a linker reference.
    SoftObject,
    /// A virtual call or delegate bound by name rather than by pointer.
    FunctionName,
}

impl ScriptRefKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Object => "object",
            Self::Class => "class",
            Self::Function => "function",
            Self::Struct => "struct",
            Self::SoftObject => "soft_object",
            Self::FunctionName => "function_name",
        }
    }
}

/// Everything one `Script` stream yields: how much of it was consumed, what it is
/// made of, and what it points at.
#[derive(Debug, Clone, Default)]
pub(crate) struct BytecodeSummary {
    pub(crate) expressions: usize,
    /// In-memory bytes the walk accounted for; compared against
    /// `BytecodeBufferSize` as an independent check on the disk-side total.
    pub(crate) icode: u64,
    pub(crate) opcodes: BTreeMap<&'static str, usize>,
    pub(crate) references: BTreeSet<(ScriptRefKind, String)>,
}

/// Which numbering of `EBlueprintTextLiteralType` (`Script.h`) the stream uses.
///
/// UE5.8 inserted `LocalizedTextWithNotes` *in the middle* of the enum, shifting
/// `InvariantText`, `LiteralString` and `StringTableEntry` up by one. The
/// bytecode carries no version of its own — the editor discards and recompiles it
/// on load, so UE never needed one — which leaves the saving engine as the only
/// signal. Reading a 5.0–5.7 stream with the 5.8 table turns every
/// culture-invariant or string-table literal into the wrong number of
/// sub-expressions and desynchronizes the rest of the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextLiteralLayout {
    /// `Empty, LocalizedText, InvariantText, LiteralString, StringTableEntry`.
    BeforeDevNotes,
    /// `Empty, LocalizedText, LocalizedTextWithNotes, InvariantText,
    /// LiteralString, StringTableEntry`.
    WithDevNotes,
}

impl TextLiteralLayout {
    /// `LocalizedTextWithNotes` shipped with `FFortniteMainBranchObjectVersion::
    /// AddDevNotesToFText`, the same change that made `FText` carry dev notes; a
    /// package written by 5.8 or later records that custom version.
    pub(crate) fn for_package(
        engine_major: u16,
        engine_minor: u16,
        fortnite_main_version: i32,
    ) -> Self {
        if (engine_major, engine_minor) >= (5, 8)
            || fortnite_main_version >= FFortniteMainBranchObjectVersion::AddDevNotesToFText
        {
            Self::WithDevNotes
        } else {
            Self::BeforeDevNotes
        }
    }

    fn literal(self, value: u8) -> Option<TextLiteral> {
        Some(match (self, value) {
            (_, 0) => TextLiteral::Empty,
            (_, 1) => TextLiteral::LocalizedText,
            (Self::WithDevNotes, 2) => TextLiteral::LocalizedTextWithNotes,
            (Self::WithDevNotes, 3) | (Self::BeforeDevNotes, 2) => TextLiteral::InvariantText,
            (Self::WithDevNotes, 4) | (Self::BeforeDevNotes, 3) => TextLiteral::LiteralString,
            (Self::WithDevNotes, 5) | (Self::BeforeDevNotes, 4) => TextLiteral::StringTableEntry,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextLiteral {
    Empty,
    LocalizedText,
    LocalizedTextWithNotes,
    InvariantText,
    LiteralString,
    StringTableEntry,
}

/// How a bytecode property pointer (`XFERPTR(UProperty*)`/`XFERPTR(FProperty*)`)
/// is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropertyPointer {
    /// A `UProperty` object: an `FPackageIndex`, before `FCoreObjectVersion::FProperties`.
    Object,
    /// An `FFieldPath` (`PropertyProxyArchive`).
    FieldPath,
}

/// How `EX_TextConst` is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextConstLayout {
    /// Three sub-expressions with no literal-type byte (4.0-4.11).
    ThreeExpressions,
    /// `XFERTEXT`: a literal-type byte selects the sub-expressions (4.12 on).
    Literal,
}

/// The encodings of the opcodes that differ across UE4 releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BytecodeLayout {
    pub(crate) property_pointer: PropertyPointer,
    /// In-memory width of an `XFERNAME` (the disk width is always the 8-byte FName).
    pub(crate) name_icode_bytes: u64,
    /// `EX_Let` starts with a property pointer (4.9 on).
    pub(crate) let_property: bool,
    /// `EX_Context` writes an r-value property-type byte after its property
    /// pointer (through 4.8).
    pub(crate) context_type_byte: bool,
    pub(crate) text_const: TextConstLayout,
    /// `EX_SetArray` writes the inner property instead of the target expression
    /// (below `VER_UE4_CHANGE_SETARRAY_BYTECODE`).
    pub(crate) set_array_property: bool,
}

impl BytecodeLayout {
    pub(crate) fn describe(&self) -> String {
        format!(
            "{:?} pointers, {}-byte names, EX_Let {}, EX_Context {}, EX_TextConst {:?}, EX_SetArray {}",
            self.property_pointer,
            self.name_icode_bytes,
            if self.let_property {
                "with a property"
            } else {
                "without a property"
            },
            if self.context_type_byte {
                "with a type byte"
            } else {
                "without a type byte"
            },
            self.text_const,
            if self.set_array_property {
                "writes the inner property"
            } else {
                "writes the target"
            },
        )
    }
}

/// The layouts a package can use, the most likely first. A change introduced in
/// release R+1 is certain only outside `(latest(R), latest(R+1)]`; inside that
/// band the package may come from a mainline build on either side of it, so both
/// layouts are offered, the newer one first, and the declared sizes decide.
pub(crate) fn layout_candidates(
    file_version_ue4: i32,
    core_object_version: i32,
) -> Vec<BytecodeLayout> {
    let name_era = release_era(file_version_ue4, (4, 4), (4, 5));
    let let_era = release_era(file_version_ue4, (4, 8), (4, 9));
    let text_era = release_era(file_version_ue4, (4, 11), (4, 12));
    let options = |era: ReleaseEra| match era {
        ReleaseEra::Before => vec![false],
        ReleaseEra::After => vec![true],
        ReleaseEra::Ambiguous => vec![true, false],
    };
    let mut candidates = Vec::new();
    for new_names in options(name_era) {
        for new_let in options(let_era) {
            for new_text in options(text_era) {
                candidates.push(BytecodeLayout {
                    property_pointer: if core_object_version >= FCoreObjectVersion::FProperties {
                        PropertyPointer::FieldPath
                    } else {
                        PropertyPointer::Object
                    },
                    name_icode_bytes: if new_names {
                        SCRIPT_NAME_ICODE_BYTES
                    } else {
                        LEGACY_NAME_ICODE_BYTES
                    },
                    let_property: new_let,
                    context_type_byte: !new_let,
                    text_const: if new_text {
                        TextConstLayout::Literal
                    } else {
                        TextConstLayout::ThreeExpressions
                    },
                    set_array_property: file_version_ue4 < ue4::VER_UE4_CHANGE_SETARRAY_BYTECODE,
                });
            }
        }
    }
    candidates
}

pub(crate) struct BytecodeContext<'a> {
    pub(crate) package: &'a Package,
    pub(crate) file_version_ue5: i32,
    /// `FReleaseObjectVersion` and `FFortniteMainBranchObjectVersion`, which decide
    /// whether an `FFieldPath` carries its owner. Missing (`-1`) selects the
    /// pre-owner layout, as UE does.
    pub(crate) release_object_version: i32,
    pub(crate) fortnite_main_version: i32,
    pub(crate) text_literals: TextLiteralLayout,
    pub(crate) layout: BytecodeLayout,
}

impl BytecodeContext<'_> {
    fn large_world_coordinates(&self) -> bool {
        self.file_version_ue5 >= ue5::LARGE_WORLD_COORDINATES
    }

    fn field_path_has_owner(&self) -> bool {
        crate::version::field_path_has_owner(
            self.fortnite_main_version,
            self.release_object_version,
        )
    }
}

/// Disassemble one `Script` region, consuming exactly `[start, end)`.
///
/// On failure the summary still holds every expression that decoded before the
/// walk stopped — they are valid evidence (and valid reference attribution) up to
/// that point — together with the reason it stopped. An unknown opcode has an
/// unknown payload, so nothing after the failure is read.
pub(crate) fn disassemble(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
) -> (BytecodeSummary, Option<String>) {
    let mut summary = BytecodeSummary::default();
    while reader.pos() < end {
        if let Err(error) = read_expr(reader, end, ctx, &mut summary, 0) {
            return (summary, Some(format!("{error:#}")));
        }
    }
    if reader.pos() != end {
        return (
            summary,
            Some(format!(
                "script stream overran its declared size by {} byte(s)",
                reader.pos().saturating_sub(end)
            )),
        );
    }
    (summary, None)
}

/// One expression. Returns its opcode so the callers that loop until a terminator
/// (`EX_EndFunctionParms` and friends) can see it, mirroring `SerializeExpr`'s
/// return value.
fn read_expr(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
    depth: u32,
) -> Result<Expr> {
    if depth > MAX_EXPR_DEPTH {
        bail!("script expression nesting exceeded {MAX_EXPR_DEPTH}");
    }
    let token = xfer_u8(reader, end, ctx, summary)?;
    let expr = read_expr_payload(token, reader, end, ctx, summary, depth)?;
    // Counted only once the whole expression decoded, so a partial summary
    // describes what was read, not what was attempted.
    summary.expressions += 1;
    *summary.opcodes.entry(opcode_name(token)).or_default() += 1;
    Ok(expr)
}

#[allow(non_upper_case_globals)]
fn read_expr_payload(
    token: u8,
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
    depth: u32,
) -> Result<Expr> {
    let mut text = None;

    match token {
        // XFER(uint8) for the conversion kind, then the value.
        EX_Cast => {
            xfer_u8(reader, end, ctx, summary)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_ObjToInterfaceCast
        | EX_CrossInterfaceCast
        | EX_InterfaceToObjCast
        | EX_MetaCast
        | EX_DynamicCast => {
            xfer_object(reader, end, ctx, summary, ScriptRefKind::Class)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        // EX_Let falls through to the two-expression cases after its property.
        EX_Let => {
            if ctx.layout.let_property {
                xfer_property(reader, end, ctx, summary)?;
            }
            read_expr(reader, end, ctx, summary, depth + 1)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_LetObj
        | EX_LetWeakObjPtr
        | EX_LetBool
        | EX_LetDelegate
        | EX_LetMulticastDelegate
        | EX_AddMulticastDelegate
        | EX_RemoveMulticastDelegate
        | EX_ArrayGetByRef => {
            read_expr(reader, end, ctx, summary, depth + 1)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_LetValueOnPersistentFrame | EX_StructMemberContext => {
            xfer_property(reader, end, ctx, summary)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_Jump | EX_PushExecutionFlow | EX_SkipOffsetConst => {
            xfer_code_skip(reader, end, ctx, summary)?;
        }
        EX_ComputedJump
        | EX_InterfaceContext
        | EX_Return
        | EX_ClearMulticastDelegate
        | EX_PopExecutionFlowIfNot
        | EX_FieldPathConst
        | EX_AutoRtfmAbortIfNot => {
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_LocalVariable
        | EX_InstanceVariable
        | EX_DefaultVariable
        | EX_LocalOutVariable
        | EX_ClassSparseDataVariable
        | EX_PropertyConst => {
            xfer_property(reader, end, ctx, summary)?;
        }
        EX_NothingInt32 | EX_IntConst => {
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
        }
        // Zero-payload opcodes. EX_Breakpoint is rewritten to EX_Tracepoint on
        // load and carries nothing either way.
        EX_Nothing | EX_EndOfScript | EX_EndFunctionParms | EX_EndStructConst | EX_EndArray
        | EX_EndArrayConst | EX_EndSet | EX_EndMap | EX_EndSetConst | EX_EndMapConst
        | EX_IntZero | EX_IntOne | EX_True | EX_False | EX_NoObject | EX_NoInterface | EX_Self
        | EX_EndParmValue | EX_PopExecutionFlow | EX_DeprecatedOp4A | EX_WireTracepoint
        | EX_Tracepoint | EX_Breakpoint | EX_AutoRtfmAbort => {}
        // Reads its argument straight out of the in-memory buffer without going
        // through the archive, so it contributes no serialized bytes at all. The
        // iCode advance depends on a byte that is not on disk, which is why the
        // caller stops trusting the iCode total once this appears.
        EX_InstrumentationEvent => {
            bail!("EX_InstrumentationEvent carries no serialized payload to resynchronize from");
        }
        EX_CallMath | EX_LocalFinalFunction | EX_FinalFunction | EX_CallMulticastDelegate => {
            xfer_object(reader, end, ctx, summary, ScriptRefKind::Function)?;
            read_until(reader, end, ctx, summary, depth, EX_EndFunctionParms)?;
        }
        EX_LocalVirtualFunction | EX_VirtualFunction => {
            let name = xfer_name(reader, end, ctx, summary)?;
            summary
                .references
                .insert((ScriptRefKind::FunctionName, name));
            read_until(reader, end, ctx, summary, depth, EX_EndFunctionParms)?;
        }
        EX_ClassContext | EX_Context | EX_Context_FailSilent => {
            read_expr(reader, end, ctx, summary, depth + 1)?;
            xfer_code_skip(reader, end, ctx, summary)?;
            xfer_property(reader, end, ctx, summary)?;
            if ctx.layout.context_type_byte {
                xfer_u8(reader, end, ctx, summary)?;
            }
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_Int64Const | EX_UInt64Const | EX_DoubleConst => {
            xfer_bytes(reader, end, ctx, summary, 8, 8)?;
        }
        EX_FloatConst => {
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
        }
        EX_StringConst => {
            text = Some(xfer_ansi_string(reader, end, ctx, summary)?);
        }
        EX_UnicodeStringConst => {
            text = Some(xfer_utf16_string(reader, end, ctx, summary)?);
        }
        EX_TextConst => {
            xfer_text(reader, end, ctx, summary, depth)?;
        }
        EX_ObjectConst => {
            xfer_object(reader, end, ctx, summary, ScriptRefKind::Object)?;
        }
        // On load this is simply the nested string-literal expression; the
        // reference-collector branch in UE only runs while saving.
        EX_SoftObjectConst => {
            let inner = read_expr(reader, end, ctx, summary, depth + 1)?;
            if let Some(path) = inner.text.filter(|path| !path.is_empty()) {
                summary.references.insert((ScriptRefKind::SoftObject, path));
            }
        }
        EX_NameConst => {
            xfer_name(reader, end, ctx, summary)?;
        }
        EX_RotationConst => {
            let width = if ctx.large_world_coordinates() { 8 } else { 4 };
            xfer_bytes(reader, end, ctx, summary, width * 3, width * 3)?;
        }
        EX_VectorConst => {
            let width = if ctx.large_world_coordinates() { 8 } else { 4 };
            xfer_bytes(reader, end, ctx, summary, width * 3, width * 3)?;
        }
        EX_Vector3fConst => {
            xfer_bytes(reader, end, ctx, summary, 12, 12)?;
        }
        EX_TransformConst => {
            // Rotation (4) + Translation (3) + Scale (3).
            let width = if ctx.large_world_coordinates() { 8 } else { 4 };
            xfer_bytes(reader, end, ctx, summary, width * 10, width * 10)?;
        }
        EX_StructConst => {
            xfer_object(reader, end, ctx, summary, ScriptRefKind::Struct)?;
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
            read_until(reader, end, ctx, summary, depth, EX_EndStructConst)?;
        }
        // Below `VER_UE4_CHANGE_SETARRAY_BYTECODE` the inner property stands in
        // for the target expression.
        EX_SetArray => {
            if ctx.layout.set_array_property {
                xfer_property(reader, end, ctx, summary)?;
            } else {
                read_expr(reader, end, ctx, summary, depth + 1)?;
            }
            read_until(reader, end, ctx, summary, depth, EX_EndArray)?;
        }
        EX_SetSet => {
            read_expr(reader, end, ctx, summary, depth + 1)?;
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
            read_until(reader, end, ctx, summary, depth, EX_EndSet)?;
        }
        EX_SetMap => {
            read_expr(reader, end, ctx, summary, depth + 1)?;
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
            read_until(reader, end, ctx, summary, depth, EX_EndMap)?;
        }
        EX_ArrayConst => {
            xfer_property(reader, end, ctx, summary)?;
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
            read_until(reader, end, ctx, summary, depth, EX_EndArrayConst)?;
        }
        EX_SetConst => {
            xfer_property(reader, end, ctx, summary)?;
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
            read_until(reader, end, ctx, summary, depth, EX_EndSetConst)?;
        }
        EX_MapConst => {
            xfer_property(reader, end, ctx, summary)?;
            xfer_property(reader, end, ctx, summary)?;
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
            read_until(reader, end, ctx, summary, depth, EX_EndMapConst)?;
        }
        EX_BitFieldConst => {
            xfer_property(reader, end, ctx, summary)?;
            xfer_u8(reader, end, ctx, summary)?;
        }
        EX_ByteConst | EX_IntConstByte => {
            xfer_u8(reader, end, ctx, summary)?;
        }
        EX_JumpIfNot | EX_Skip => {
            xfer_code_skip(reader, end, ctx, summary)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_Assert => {
            xfer_bytes(reader, end, ctx, summary, 2, 2)?;
            xfer_u8(reader, end, ctx, summary)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_InstanceDelegate => {
            let name = xfer_name(reader, end, ctx, summary)?;
            summary
                .references
                .insert((ScriptRefKind::FunctionName, name));
        }
        EX_BindDelegate => {
            let name = xfer_name(reader, end, ctx, summary)?;
            summary
                .references
                .insert((ScriptRefKind::FunctionName, name));
            read_expr(reader, end, ctx, summary, depth + 1)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_SwitchValue => {
            let cases = read_u16_tracked(reader, end, ctx, summary)?;
            xfer_code_skip(reader, end, ctx, summary)?;
            read_expr(reader, end, ctx, summary, depth + 1)?;
            for _ in 0..cases {
                read_expr(reader, end, ctx, summary, depth + 1)?;
                xfer_code_skip(reader, end, ctx, summary)?;
                read_expr(reader, end, ctx, summary, depth + 1)?;
            }
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        EX_AutoRtfmTransact => {
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
            xfer_code_skip(reader, end, ctx, summary)?;
            read_until(reader, end, ctx, summary, depth, EX_AutoRtfmStopTransact)?;
        }
        EX_AutoRtfmStopTransact => {
            xfer_bytes(reader, end, ctx, summary, 4, 4)?;
            xfer_u8(reader, end, ctx, summary)?;
        }
        // UE logs and carries on, but it cannot: an unknown opcode has an unknown
        // payload, so the rest of the stream is no longer addressable.
        other => bail!("unknown script opcode 0x{other:02X}"),
    }

    Ok(Expr { token, text })
}

struct Expr {
    token: u8,
    text: Option<String>,
}

/// `while (SerializeExpr(...) != Terminator)`.
fn read_until(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
    depth: u32,
    terminator: u8,
) -> Result<()> {
    loop {
        if reader.pos() >= end {
            bail!(
                "script stream ended before opcode 0x{terminator:02X} ({})",
                opcode_name(terminator)
            );
        }
        if read_expr(reader, end, ctx, summary, depth + 1)?.token == terminator {
            return Ok(());
        }
    }
}

fn xfer_bytes(
    reader: &mut Reader,
    end: u64,
    _ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
    disk: u64,
    icode: u64,
) -> Result<()> {
    reader.ensure_within(end, disk, "script expression payload")?;
    reader.skip(disk)?;
    summary.icode += icode;
    Ok(())
}

fn xfer_u8(
    reader: &mut Reader,
    end: u64,
    _ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
) -> Result<u8> {
    let value = reader.read_u8_within(end, "script opcode")?;
    summary.icode += 1;
    Ok(value)
}

fn read_u16_tracked(
    reader: &mut Reader,
    end: u64,
    _ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
) -> Result<u16> {
    reader.ensure_within(end, 2, "script uint16")?;
    let value = reader.read_u16()?;
    summary.icode += 2;
    Ok(value)
}

/// `XFER(CodeSkipSizeType)`. `SCRIPT_LIMIT_BYTECODE_TO_64KB` is 0 in every
/// shipped configuration, making this a `uint32`.
fn xfer_code_skip(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
) -> Result<()> {
    xfer_bytes(reader, end, ctx, summary, 4, 4)
}

/// `XFERNAME`: an 8-byte linker `FName` on disk standing in for a 12-byte
/// `FScriptName` in the executed buffer.
fn xfer_name(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
) -> Result<String> {
    reader.ensure_within(end, RAW_NAME_BYTES, "script name")?;
    let raw = reader.read_raw_name()?;
    summary.icode += ctx.layout.name_icode_bytes;
    Ok(ctx.package.names.resolve_raw(raw))
}

/// `XFERPTR`/`XFERTOBJPTR` for a `UObject`-derived pointer: an `FPackageIndex`.
fn xfer_object(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
    kind: ScriptRefKind,
) -> Result<()> {
    reader.ensure_within(end, PACKAGE_INDEX_BYTES, "script object reference")?;
    let index = reader.read_i32()?;
    summary.icode += SCRIPT_POINTER_ICODE_BYTES;
    if index != 0 {
        summary
            .references
            .insert((kind, ctx.package.resolve_full_name(index)));
    }
    Ok(())
}

/// A property pointer in whichever form the package stores it.
fn xfer_property(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
) -> Result<()> {
    match ctx.layout.property_pointer {
        PropertyPointer::FieldPath => xfer_field_path(reader, end, ctx, summary),
        PropertyPointer::Object => {
            reader.ensure_within(end, PACKAGE_INDEX_BYTES, "script property pointer")?;
            reader.read_i32()?;
            summary.icode += SCRIPT_POINTER_ICODE_BYTES;
            Ok(())
        }
    }
}

/// `XFERPTR(FProperty*)`/`XFERPTR(FField*)`. A field is not a `UObject`, so
/// `FPropertyProxyArchive` writes it as an `FFieldPath`: the path names, then the
/// owning struct once `FReleaseObjectVersion::FFieldPathOwnerSerialization` is in
/// effect.
fn xfer_field_path(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
) -> Result<()> {
    let count = reader.read_i32_within(end, "script field path length")?;
    if count < 0 {
        bail!("script field path length out of range: {count}");
    }
    let names = count as u64;
    reader.ensure_within(
        end,
        names.saturating_mul(RAW_NAME_BYTES),
        "script field path",
    )?;
    for _ in 0..names {
        reader.read_raw_name()?;
    }
    if ctx.field_path_has_owner() {
        reader.ensure_within(end, PACKAGE_INDEX_BYTES, "script field path owner")?;
        reader.read_i32()?;
    }
    summary.icode += SCRIPT_POINTER_ICODE_BYTES;
    Ok(())
}

/// `XFERSTRING`: bytes up to and including the terminator.
fn xfer_ansi_string(
    reader: &mut Reader,
    end: u64,
    _ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
) -> Result<String> {
    let mut bytes = Vec::new();
    loop {
        let byte = reader.read_u8_within(end, "script string constant")?;
        summary.icode += 1;
        if byte == 0 {
            break;
        }
        bytes.push(byte);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `XFERUNICODESTRING`: UTF-16 code units up to and including the terminator.
fn xfer_utf16_string(
    reader: &mut Reader,
    end: u64,
    _ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
) -> Result<String> {
    let mut units = Vec::new();
    loop {
        reader.ensure_within(end, 2, "script unicode string constant")?;
        let unit = reader.read_u16()?;
        summary.icode += 2;
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    Ok(String::from_utf16_lossy(&units))
}

/// `XFERTEXT`: a literal-kind byte selecting how many sub-expressions follow.
/// `LocalizedTextWithNotes` deliberately falls through to `LocalizedText` in UE,
/// giving it one extra leading expression.
fn xfer_text(
    reader: &mut Reader,
    end: u64,
    ctx: &BytecodeContext<'_>,
    summary: &mut BytecodeSummary,
    depth: u32,
) -> Result<()> {
    if ctx.layout.text_const == TextConstLayout::ThreeExpressions {
        for _ in 0..3 {
            read_expr(reader, end, ctx, summary, depth + 1)?;
        }
        return Ok(());
    }
    let literal = xfer_u8(reader, end, ctx, summary)?;
    let Some(literal) = ctx.text_literals.literal(literal) else {
        bail!(
            "unknown EBlueprintTextLiteralType {literal} for {:?}",
            ctx.text_literals
        );
    };
    let expressions = match literal {
        TextLiteral::Empty => 0,
        TextLiteral::LocalizedText => 3,
        TextLiteral::LocalizedTextWithNotes => 4,
        TextLiteral::InvariantText | TextLiteral::LiteralString => 1,
        TextLiteral::StringTableEntry => {
            xfer_object(reader, end, ctx, summary, ScriptRefKind::Object)?;
            2
        }
    };
    for _ in 0..expressions {
        read_expr(reader, end, ctx, summary, depth + 1)?;
    }
    Ok(())
}

pub(crate) fn opcode_name(token: u8) -> &'static str {
    expr_token::name(token).unwrap_or("EX_Unknown")
}
