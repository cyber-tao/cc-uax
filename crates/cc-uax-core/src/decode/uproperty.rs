//! `UProperty` exports, in packages saved before `FCoreObjectVersion::FProperties`
//! (UE4.0–4.24).
//!
//! There a Blueprint's variables, function parameters and locals are exports of
//! class `/Script/CoreUObject.<X>Property` whose outer is the owning class or
//! function, and the inner properties of a container are exports whose outer is
//! the container property. After `UObject`'s tagged block and object-GUID field,
//! `UField::Serialize` writes `Next` (below `FFrameworkObjectVersion::
//! RemoveUField_Next`) and `UProperty::Serialize` writes `ArrayDim`, `PropertyFlags`,
//! `RepNotifyFunc` and, from `FReleaseObjectVersion::PropertiesSerializeRepCondition`,
//! `BlueprintReplicationCondition` — and no `ElementSize` or `RepIndex`, unlike
//! `FProperty`. Each concrete class then appends its own fields; the layouts
//! below are the `U*Property::Serialize` overrides, identical in 4.0, 4.12 and 4.24.
//! A class that is not in the table fails the decode rather than being guessed.

use super::DecodedExport;
use crate::diagnostic::{Diagnostic, DiagnosticCode};
use crate::limits::MAX_EXPANDED_NODES;
use crate::package::Package;
use crate::reader::Reader;
use crate::script::ScriptStructContext;
use crate::script::field::DecodedField;
use crate::structured_value::json;
use crate::version::FReleaseObjectVersion;
use anyhow::{Result, anyhow, bail};
use std::collections::{HashMap, HashSet};

const MAX_FIELD_DEPTH: u32 = 32;

struct FieldExpansion {
    active: HashSet<i32>,
    remaining: usize,
    limit_reported: bool,
}

impl Default for FieldExpansion {
    fn default() -> Self {
        Self {
            active: HashSet::new(),
            remaining: MAX_EXPANDED_NODES,
            limit_reported: false,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DecodedUProperty {
    /// The declaration, without its inner properties (see `inner_refs`).
    pub(crate) field: DecodedField,
    /// `UField::Next`: the next sibling's package index, `0` at the end of the
    /// list or when the package does not write it.
    pub(crate) next_index: i32,
    /// Package indices of the exports this property wraps: an array's `Inner`, a
    /// set's `ElementProp`, a map's `KeyProp` and `ValueProp`, an enum's
    /// `UnderlyingProp`.
    pub(crate) inner_refs: Vec<i32>,
}

/// One step of a concrete property class's `Serialize` override, in order.
enum Step {
    /// A `UObject*`: the type's own object (the first one becomes `type_object`).
    Object,
    /// A nested property export.
    Inner,
    /// Fixed-width payload with no reference in it.
    Bytes(u64),
}

fn layout(simple: &str) -> Option<&'static [Step]> {
    use Step::{Bytes, Inner, Object};
    const NONE: &[Step] = &[];
    const OBJECT: &[Step] = &[Object];
    const OBJECT_META: &[Step] = &[Object, Object];
    // BoolSize, NativeBool.
    const BOOL: &[Step] = &[Bytes(2)];
    const ENUM: &[Step] = &[Object, Inner];
    const ONE_INNER: &[Step] = &[Inner];
    const TWO_INNER: &[Step] = &[Inner, Inner];
    Some(match simple {
        "Int8Property" | "Int16Property" | "IntProperty" | "Int64Property" | "UInt16Property"
        | "UInt32Property" | "UInt64Property" | "FloatProperty" | "DoubleProperty"
        | "NameProperty" | "StrProperty" | "TextProperty" => NONE,
        "BoolProperty" => BOOL,
        "ByteProperty" | "StructProperty" | "InterfaceProperty" => OBJECT,
        "EnumProperty" => ENUM,
        "ArrayProperty" | "SetProperty" => ONE_INNER,
        "MapProperty" => TWO_INNER,
        "DelegateProperty"
        | "MulticastDelegateProperty"
        | "MulticastInlineDelegateProperty"
        | "MulticastSparseDelegateProperty" => OBJECT,
        "ObjectProperty"
        | "WeakObjectProperty"
        | "LazyObjectProperty"
        | "SoftObjectProperty"
        | "AssetObjectProperty" => OBJECT,
        "ClassProperty" | "SoftClassProperty" | "AssetClassProperty" => OBJECT_META,
        _ => return None,
    })
}

/// Whether the export is a `UProperty` of a package that stores properties as
/// objects. `UProperty` subclasses all live in `CoreUObject`.
pub(crate) fn is_uproperty_class(class_full: &str) -> bool {
    class_full
        .strip_prefix("/Script/CoreUObject.")
        .is_some_and(|simple| simple.ends_with("Property"))
}

pub(crate) fn decode_uproperty(
    reader: &mut Reader,
    end: u64,
    name: &str,
    class_full: &str,
    ctx: &ScriptStructContext<'_>,
) -> Result<DecodedUProperty> {
    let simple = class_full.rsplit(['.', '/']).next().unwrap_or(class_full);
    let layout = layout(simple).ok_or_else(|| anyhow!("unknown UProperty class `{simple}`"))?;

    // UField::Serialize.
    let next_index = if ctx.keeps_ufield_next() {
        reader.read_i32_within(end, "UField Next")?
    } else {
        0
    };
    // UProperty::Serialize.
    let array_dim = reader.read_i32_within(end, "UProperty ArrayDim")?;
    if array_dim <= 0 {
        bail!("UProperty ArrayDim must be positive: {array_dim}");
    }
    reader.ensure_within(end, 8, "UProperty PropertyFlags")?;
    let flags = reader.read_u64()?;
    let rep_notify = reader.read_raw_name_within(end, "UProperty RepNotifyFunc")?;
    let rep_notify_func = ctx.package.names.resolve_raw(rep_notify);
    if ctx.release_object_version >= FReleaseObjectVersion::PropertiesSerializeRepCondition {
        reader.read_u8_within(end, "UProperty BlueprintReplicationCondition")?;
    }

    let mut type_object = None;
    let mut inner_refs = Vec::new();
    for step in layout {
        match step {
            Step::Object => {
                let index = reader.read_i32_within(end, "UProperty object reference")?;
                if type_object.is_none() && index != 0 {
                    type_object = Some(ctx.package.resolve_full_name(index));
                }
            }
            Step::Inner => {
                inner_refs.push(reader.read_i32_within(end, "UProperty inner property")?);
            }
            Step::Bytes(count) => {
                reader.ensure_within(end, *count, "UProperty payload")?;
                reader.skip(*count)?;
            }
        }
    }
    Ok(DecodedUProperty {
        field: DecodedField {
            name: name.to_owned(),
            type_name: simple.to_owned(),
            array_dim,
            flags,
            rep_notify_func: (rep_notify_func != "None").then_some(rep_notify_func),
            type_object,
            inner: Vec::new(),
        },
        next_index,
        inner_refs,
    })
}

/// Fills `properties` and the full `children` chain of every struct export
/// (class or function) whose package stores its properties as objects: the head
/// of `Children` (or the whole array, from `RemoveUField_Next`) names the first
/// child, and each child's `UField::Next` names the following one. A chain that
/// breaks stops with a diagnostic rather than a guess. Only called for such
/// packages: from `FProperties` on the properties are `ChildProperties` fields.
pub(super) fn assemble_property_chains(
    package: &Package,
    keeps_ufield_next: bool,
    exports: &mut [Option<(DecodedExport, Vec<Diagnostic>)>],
) {
    let mut properties: HashMap<i32, DecodedUProperty> = HashMap::new();
    let mut next_of: HashMap<i32, i32> = HashMap::new();
    for (export, _) in exports.iter().flatten() {
        if let Some(property) = &export.uproperty {
            properties.insert(export.identity.index, property.clone());
            next_of.insert(export.identity.index, property.next_index);
        } else if let Some(script) = &export.script_struct
            && script.function.is_some()
        {
            next_of.insert(export.identity.index, script.next_index);
        }
    }

    let mut expansion = FieldExpansion::default();
    for slot in exports.iter_mut().flatten() {
        let (export, diagnostics) = slot;
        let Some(script) = &mut export.script_struct else {
            continue;
        };
        if script.child_indices.is_empty() {
            continue;
        }
        let path = format!("{}/properties", export.identity.path());
        let mut chain = Vec::new();
        if keeps_ufield_next {
            let mut seen = HashSet::new();
            let mut current = script.child_indices[0];
            while current != 0 {
                let known = current > 0 && next_of.contains_key(&current);
                if !known || !seen.insert(current) {
                    diagnostics.push(chain_break(&path, current, known));
                    break;
                }
                chain.push(current);
                current = next_of[&current];
            }
        } else {
            chain.extend(script.child_indices.iter().copied().filter(|&i| i != 0));
        }
        script.children = chain
            .iter()
            .map(|&index| package.resolve_full_name(index))
            .collect();
        script.properties = chain
            .iter()
            .filter(|index| properties.contains_key(index))
            .filter_map(|&index| {
                build_field(index, &properties, 0, &path, diagnostics, &mut expansion)
            })
            .collect();
    }
}

fn chain_break(path: &str, index: i32, known: bool) -> Diagnostic {
    Diagnostic::warning(
        DiagnosticCode::FieldChainBroken,
        path,
        if known {
            format!("the UField::Next chain loops back to export {index}")
        } else {
            format!(
                "the UField::Next chain reaches export {index}, which did not decode as a field"
            )
        },
    )
    .with_context(json!({ "export": index }))
}

fn build_field(
    index: i32,
    properties: &HashMap<i32, DecodedUProperty>,
    depth: u32,
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
    expansion: &mut FieldExpansion,
) -> Option<DecodedField> {
    if expansion.remaining == 0 {
        if !expansion.limit_reported {
            diagnostics.push(Diagnostic::warning(
                DiagnosticCode::UpropertyExpansionLimit,
                path,
                format!("UProperty expansion exceeded {MAX_EXPANDED_NODES} fields"),
            ));
            expansion.limit_reported = true;
        }
        return None;
    }
    let property = match properties.get(&index) {
        Some(property) if depth <= MAX_FIELD_DEPTH && !expansion.active.contains(&index) => {
            property
        }
        _ => {
            let reason = if depth > MAX_FIELD_DEPTH {
                format!("field nesting exceeded {MAX_FIELD_DEPTH}")
            } else if expansion.active.contains(&index) {
                "inner property references form a cycle".to_owned()
            } else {
                "export did not decode as a property".to_owned()
            };
            diagnostics.push(
                Diagnostic::warning(
                    DiagnosticCode::UpropertyInnerUnresolved,
                    path,
                    format!("inner property export {index}: {reason}"),
                )
                .with_context(json!({ "export": index })),
            );
            return None;
        }
    };
    expansion.remaining -= 1;
    expansion.active.insert(index);
    let mut field = property.field.clone();
    for &inner in &property.inner_refs {
        if inner == 0 {
            continue;
        }
        if let Some(inner_field) =
            build_field(inner, properties, depth + 1, path, diagnostics, expansion)
        {
            field.inner.push(inner_field);
        }
    }
    expansion.active.remove(&index);
    Some(field)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declaration(index: i32, inner_refs: Vec<i32>) -> DecodedUProperty {
        DecodedUProperty {
            field: DecodedField {
                name: format!("Field{index}"),
                type_name: "MapProperty".to_owned(),
                array_dim: 1,
                flags: 0,
                rep_notify_func: None,
                type_object: None,
                inner: Vec::new(),
            },
            next_index: 0,
            inner_refs,
        }
    }

    fn field_count(field: &DecodedField) -> usize {
        1 + field.inner.iter().map(field_count).sum::<usize>()
    }

    #[test]
    fn cyclic_inner_fields_stop_at_the_cycle() {
        let properties = HashMap::from([
            (1, declaration(1, vec![2, 2])),
            (2, declaration(2, vec![1, 1])),
        ]);
        let mut diagnostics = Vec::new();
        let field = build_field(
            1,
            &properties,
            0,
            "/test",
            &mut diagnostics,
            &mut FieldExpansion::default(),
        )
        .unwrap();
        assert_eq!(field_count(&field), 3);
        assert_eq!(diagnostics.len(), 4);
        assert!(diagnostics.iter().all(|d| d.message.contains("cycle")));
    }

    #[test]
    fn shared_inner_fields_cannot_expand_past_the_package_budget() {
        let properties = (1..=18)
            .map(|index| {
                let inner = if index == 18 {
                    Vec::new()
                } else {
                    vec![index + 1, index + 1]
                };
                (index, declaration(index, inner))
            })
            .collect();
        let mut expansion = FieldExpansion::default();
        let mut diagnostics = Vec::new();
        let field = build_field(
            1,
            &properties,
            0,
            "/first",
            &mut diagnostics,
            &mut expansion,
        )
        .unwrap();
        assert_eq!(field_count(&field), MAX_EXPANDED_NODES);
        assert!(
            build_field(
                1,
                &properties,
                0,
                "/second",
                &mut diagnostics,
                &mut expansion
            )
            .is_none()
        );
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, DiagnosticCode::UpropertyExpansionLimit);
    }
}
