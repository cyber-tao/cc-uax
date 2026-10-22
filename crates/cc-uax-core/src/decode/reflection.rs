//! The package's own reflected class declarations.
//!
//! A legacy (`FileVersionUE5` < 1012) `TSet`/`TMap` tag records no element struct
//! name (below `VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT` no element type at all), but a
//! generated class's `ChildProperties` do: every Blueprint variable is an `FProperty` whose inner fields name the key and value struct. An export whose
//! class is a reflected class of the same package can therefore be resolved from
//! the package alone, with no table of engine declarations.

use super::DecodedExport;
use crate::property::{ContainerDeclarations, ContainerTypes, TypeName};
use crate::script::field::DecodedField;
use std::collections::HashMap;

/// Superclass chains are short; this only bounds a malformed or cyclic one.
const MAX_SUPER_STRUCT_DEPTH: usize = 64;

/// What one reflected class declares.
struct ReflectedStruct {
    /// The export index of the super struct when it lives in this package. An
    /// import (negative) or none (`0`) ends the walk: what it declares is not
    /// reachable from here.
    super_struct: Option<i32>,
    fields: Vec<DecodedField>,
    functions: HashMap<String, String>,
}

/// The `ChildProperties` of every reflected class export of a package, by
/// `FPackageIndex`.
pub(super) struct PackageReflection {
    structs: HashMap<i32, ReflectedStruct>,
}

impl PackageReflection {
    /// Collects the declarations of the already decoded class exports.
    pub(super) fn from_classes<'a>(classes: impl Iterator<Item = &'a DecodedExport>) -> Self {
        let structs = classes
            .filter_map(|export| {
                let script_struct = export.script_struct.as_ref()?;
                Some((
                    export.identity.index,
                    ReflectedStruct {
                        super_struct: (script_struct.super_struct_index > 0)
                            .then_some(script_struct.super_struct_index),
                        fields: script_struct.properties.clone(),
                        functions: script_struct
                            .class
                            .as_ref()
                            .map(|class| class.functions.iter().cloned().collect())
                            .unwrap_or_default(),
                    },
                ))
            })
            .collect();
        Self { structs }
    }

    /// The declarations behind an export whose class is `class_index`, when that
    /// class is a reflected class of this package.
    pub(super) fn class_handle(&self, class_index: i32) -> Option<ReflectedClass<'_>> {
        (class_index > 0 && self.structs.contains_key(&class_index)).then_some(ReflectedClass {
            reflection: self,
            class: class_index,
        })
    }

    pub(super) fn field(&self, mut index: i32, name: &str) -> Option<&DecodedField> {
        for _ in 0..MAX_SUPER_STRUCT_DEPTH {
            let declaration = self.structs.get(&index)?;
            if let Some(field) = declaration.fields.iter().find(|field| field.name == name) {
                return Some(field);
            }
            index = declaration.super_struct?;
        }
        None
    }

    pub(super) fn function(&self, mut index: i32, name: &str) -> Option<&str> {
        for _ in 0..MAX_SUPER_STRUCT_DEPTH {
            let declaration = self.structs.get(&index)?;
            if let Some(target) = declaration.functions.get(name) {
                return Some(target);
            }
            index = declaration.super_struct?;
        }
        None
    }
}

/// A reflected class and the declarations it inherits from super classes of this
/// package.
pub(super) struct ReflectedClass<'r> {
    reflection: &'r PackageReflection,
    class: i32,
}

impl ContainerDeclarations for ReflectedClass<'_> {
    fn container_types(&self, property: &str, container: &str) -> Option<ContainerTypes> {
        let mut index = self.class;
        for _ in 0..MAX_SUPER_STRUCT_DEPTH {
            let declaration = self.reflection.structs.get(&index)?;
            if let Some(field) = declaration
                .fields
                .iter()
                .find(|field| field.name == property)
            {
                // A property of another kind is not what the tag describes, so
                // nothing here can name its elements.
                if field.type_name != container {
                    return None;
                }
                return Some(ContainerTypes {
                    key: slot_type(field.inner.first()),
                    value: slot_type(field.inner.get(1)),
                });
            }
            index = declaration.super_struct?;
        }
        None
    }
}

/// The property type a container slot declares. A `StructProperty` carries the
/// short struct name (`LinearColor` for `/Script/CoreUObject.LinearColor`, `S_Foo`
/// for `/Game/X/S_Foo.S_Foo`); an enum-backed byte or `EnumProperty` keeps its
/// enum; anything else is its bare property class.
fn slot_type(field: Option<&DecodedField>) -> Option<TypeName> {
    let field = field?;
    let short_object = || {
        let full_name = field.type_object.as_deref()?;
        let short = full_name.rsplit(['.', '/']).next()?;
        (!short.is_empty()).then(|| short.to_string())
    };
    Some(match field.type_name.as_str() {
        "StructProperty" => TypeName::struct_of(short_object()?),
        "ByteProperty" => match short_object() {
            Some(enum_name) => TypeName::byte_enum_of(enum_name),
            None => TypeName::leaf("ByteProperty".to_string()),
        },
        "EnumProperty" => TypeName::with_params(
            "EnumProperty".to_string(),
            vec![
                TypeName::leaf(short_object()?),
                TypeName::leaf("ByteProperty".to_string()),
            ],
        ),
        other => TypeName::leaf(other.to_string()),
    })
}
