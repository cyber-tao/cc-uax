use crate::resolution::{ReferenceResolver, qualify_object};
use crate::{ProjectIndex, RedirectStep, ReferenceResolutionStatus};
use cc_uax_core::{DecodedValue, PropertyDecodeStatus, package_path_from_object_path};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultValueSource {
    ExplicitSerialized,
    InheritedParentCdo,
    DeclaredDefaultOmitted,
    NativeDefaultUnknown,
    Unresolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultUnresolvedReason {
    NativeClassDefaultsUnavailable,
    ClassUnavailable,
    ClassDefaultObjectUnavailable,
    IncompleteSavedProperties,
    InheritanceCycle,
    NoParentClass,
    AmbiguousSavedProperty,
    SavedValueOpaque,
    InvalidArrayIndex,
    ArchetypeIsNotParentCdo,
    OmittedEqualsTypeDefault,
    DeclaredNotSerialized,
    StructValueMissing,
}

/// EPropertyFlags (ObjectMacros.h). `FProperty::ShouldSerializeValue` never writes
/// a property carrying either flag, so its absence from a CDO says nothing.
const CPF_DEPRECATED: u64 = 0x0000_0000_2000_0000;
const CPF_SKIP_SERIALIZATION: u64 = 0x0080_0000_0000_0000;
const STRUCT_PROPERTY: &str = "StructProperty";
const MAX_DEFAULT_FIELD_QUERIES: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultFieldError {
    InvalidArrayDimension {
        class: String,
        property: String,
        dimension: i32,
    },
    BudgetExceeded {
        class: String,
        limit: usize,
    },
}

impl std::fmt::Display for DefaultFieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArrayDimension {
                class,
                property,
                dimension,
            } => write!(
                f,
                "invalid_array_dimension: {class}.{property} has ArrayDim {dimension}"
            ),
            Self::BudgetExceeded { class, limit } => write!(
                f,
                "default_field_budget_exceeded: {class} exceeds the {limit}-item focus query budget"
            ),
        }
    }
}

impl std::error::Error for DefaultFieldError {}

impl DefaultFieldError {
    pub fn class(&self) -> &str {
        match self {
            Self::InvalidArrayDimension { class, .. } | Self::BudgetExceeded { class, .. } => class,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DefaultValueResolution {
    pub class: String,
    pub property: String,
    pub array_index: i32,
    pub source: DefaultValueSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<DecodedValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_object: Option<String>,
    pub inheritance_chain: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirect_chain: Vec<RedirectStep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unresolved_reason: Option<DefaultUnresolvedReason>,
}

/// One case-insensitive field across the class chain. The closest declaration
/// supplies the spelling for every element, including overrides on a child.
/// Without a declaration, keep the first saved spelling.
struct FieldIndices<'a> {
    name: &'a str,
    declared_dimension: i32,
    indices: BTreeSet<i32>,
}

impl<'a> FieldIndices<'a> {
    fn new(name: &'a str) -> Self {
        Self {
            name,
            declared_dimension: 0,
            indices: BTreeSet::new(),
        }
    }
}

impl ProjectIndex {
    /// Resolves fields named by saved Blueprint declarations and CDO overrides,
    /// including declarations inherited from indexed Blueprint parents.
    pub fn resolve_class_default_fields(
        &self,
        classes: &[String],
    ) -> Result<BTreeMap<String, Vec<DefaultValueResolution>>, DefaultFieldError> {
        if classes.is_empty() {
            return Ok(BTreeMap::new());
        }
        let resolver = ReferenceResolver::new(&self.assets, &self.mounts, &self.failures);
        let mut remaining = MAX_DEFAULT_FIELD_QUERIES;
        classes
            .iter()
            .map(|class| {
                let mut fields = BTreeMap::new();
                let mut current = class.clone();
                let mut visited = BTreeSet::new();
                while visited.insert(current.to_ascii_lowercase()) {
                    let Some(package) = package_path_from_object_path(&current) else {
                        break;
                    };
                    let resolution = resolver.resolve(&package, &current);
                    if resolution.status != ReferenceResolutionStatus::Resolved {
                        break;
                    }
                    let resolved = resolution.resolved_target.expect("resolved class target");
                    let Some(package) = package_path_from_object_path(&resolved) else {
                        break;
                    };
                    let Some(asset) = self.asset(&package) else {
                        break;
                    };
                    let Some(defaults) = asset.analysis.resolution.classes.iter().find(|d| {
                        qualify_object(&asset.package_path, &d.class)
                            .eq_ignore_ascii_case(&resolved)
                    }) else {
                        break;
                    };
                    for declaration in &defaults.declared_properties {
                        if declaration.array_dim <= 0 {
                            return Err(DefaultFieldError::InvalidArrayDimension {
                                class: current,
                                property: declaration.name.clone(),
                                dimension: declaration.array_dim,
                            });
                        }
                        let field = fields
                            .entry(declaration.name.to_ascii_lowercase())
                            .or_insert_with(|| FieldIndices::new(&declaration.name));
                        let covered = field.declared_dimension;
                        if declaration.array_dim <= covered {
                            continue;
                        }
                        if covered == 0 {
                            field.name = &declaration.name;
                        }
                        let existing = field.indices.range(covered..declaration.array_dim).count();
                        let additional = (declaration.array_dim - covered) as usize - existing;
                        remaining = remaining.checked_sub(additional).ok_or_else(|| {
                            DefaultFieldError::BudgetExceeded {
                                class: class.clone(),
                                limit: MAX_DEFAULT_FIELD_QUERIES,
                            }
                        })?;
                        field.indices.extend(covered..declaration.array_dim);
                        field.declared_dimension = declaration.array_dim;
                    }
                    for property in &defaults.saved_properties {
                        let field = fields
                            .entry(property.name.to_ascii_lowercase())
                            .or_insert_with(|| FieldIndices::new(&property.name));
                        if field.indices.insert(property.array_index) {
                            remaining = remaining.checked_sub(1).ok_or_else(|| {
                                DefaultFieldError::BudgetExceeded {
                                    class: class.clone(),
                                    limit: MAX_DEFAULT_FIELD_QUERIES,
                                }
                            })?;
                        }
                    }
                    let Some(parent) = &defaults.parent_class else {
                        break;
                    };
                    current = qualify_object(&asset.package_path, parent);
                }
                let mut fields = fields.into_values().collect::<Vec<_>>();
                fields.sort_unstable_by_key(|field| field.name);
                let values = fields
                    .into_iter()
                    .flat_map(|field| {
                        field
                            .indices
                            .into_iter()
                            .map(move |index| (field.name, index))
                    })
                    .map(|(name, index)| self.resolve_default_using(class, name, index, &resolver))
                    .collect();
                Ok((class.clone(), values))
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn resolve_default(
        &self,
        class: &str,
        property: &str,
        array_index: i32,
    ) -> DefaultValueResolution {
        let resolver = ReferenceResolver::new(&self.assets, &self.mounts, &self.failures);
        self.resolve_default_using(class, property, array_index, &resolver)
    }

    fn resolve_default_using(
        &self,
        class: &str,
        property: &str,
        array_index: i32,
        resolver: &ReferenceResolver<'_>,
    ) -> DefaultValueResolution {
        let mut result = DefaultValueResolution {
            class: class.to_owned(),
            property: property.to_owned(),
            array_index,
            source: DefaultValueSource::Unresolved,
            value: None,
            source_class: None,
            source_object: None,
            inheritance_chain: Vec::new(),
            redirect_chain: Vec::new(),
            unresolved_reason: None,
        };
        if array_index < 0 {
            result.unresolved_reason = Some(DefaultUnresolvedReason::InvalidArrayIndex);
            return result;
        }
        let mut current = class.to_owned();
        let mut visited = BTreeSet::new();
        let mut expected_cdo: Option<String> = None;
        loop {
            if !visited.insert(current.to_ascii_lowercase()) {
                result.unresolved_reason = Some(DefaultUnresolvedReason::InheritanceCycle);
                return result;
            }
            result.inheritance_chain.push(current.clone());
            if current
                .get(..8)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("/Script/"))
            {
                result.source = DefaultValueSource::NativeDefaultUnknown;
                result.source_class = Some(current);
                result.unresolved_reason =
                    Some(DefaultUnresolvedReason::NativeClassDefaultsUnavailable);
                return result;
            }
            let Some(package) = package_path_from_object_path(&current) else {
                result.unresolved_reason = Some(DefaultUnresolvedReason::ClassUnavailable);
                return result;
            };
            let resolution = resolver.resolve(&package, &current);
            result.redirect_chain.extend(resolution.redirect_chain);
            if resolution.status != ReferenceResolutionStatus::Resolved {
                result.unresolved_reason = Some(DefaultUnresolvedReason::ClassUnavailable);
                return result;
            }
            let resolved_class = resolution.resolved_target.expect("resolved class target");
            let package =
                package_path_from_object_path(&resolved_class).expect("resolved class package");
            let Some(asset) = self.asset(&package) else {
                result.unresolved_reason = Some(DefaultUnresolvedReason::ClassUnavailable);
                return result;
            };
            let Some(defaults) = asset.analysis.resolution.classes.iter().find(|defaults| {
                qualify_object(&asset.package_path, &defaults.class)
                    .eq_ignore_ascii_case(&resolved_class)
            }) else {
                result.unresolved_reason = Some(DefaultUnresolvedReason::ClassUnavailable);
                return result;
            };
            let Some(cdo) = &defaults.default_object else {
                result.unresolved_reason =
                    Some(DefaultUnresolvedReason::ClassDefaultObjectUnavailable);
                return result;
            };
            let cdo = qualify_object(&asset.package_path, cdo);
            if let Some(expected) = expected_cdo.take() {
                let expected = resolver.resolve(&asset.package_path, &expected);
                result.redirect_chain.extend(expected.redirect_chain);
                if expected.status != ReferenceResolutionStatus::Resolved
                    || !expected
                        .resolved_target
                        .as_deref()
                        .is_some_and(|target| target.eq_ignore_ascii_case(&cdo))
                {
                    result.unresolved_reason =
                        Some(DefaultUnresolvedReason::ArchetypeIsNotParentCdo);
                    return result;
                }
            }
            if !asset
                .analysis
                .resolution
                .contains_qualified(&asset.package_path, &cdo)
            {
                result.unresolved_reason =
                    Some(DefaultUnresolvedReason::ClassDefaultObjectUnavailable);
                return result;
            }
            let mut values = defaults.saved_properties.iter().filter(|saved| {
                saved.name.eq_ignore_ascii_case(property)
                    && saved.array_index == array_index
                    && !is_skipped_tag(&saved.value)
            });
            if let Some(saved) = values.next() {
                if values.next().is_some() {
                    result.unresolved_reason =
                        Some(DefaultUnresolvedReason::AmbiguousSavedProperty);
                    return result;
                }
                result.source = if result.inheritance_chain.len() == 1 {
                    DefaultValueSource::ExplicitSerialized
                } else {
                    DefaultValueSource::InheritedParentCdo
                };
                result.value = Some(saved.value.clone());
                result.source_class = Some(resolved_class);
                result.source_object = Some(cdo);
                if contains_opaque(&saved.value) {
                    result.unresolved_reason = Some(DefaultUnresolvedReason::SavedValueOpaque);
                }
                return result;
            }
            if !matches!(
                defaults.property_status,
                Some(PropertyDecodeStatus::Complete | PropertyDecodeStatus::Empty)
            ) {
                result.unresolved_reason = Some(DefaultUnresolvedReason::IncompleteSavedProperties);
                return result;
            }
            if let Some(declaration) = defaults
                .declared_properties
                .iter()
                .find(|declaration| declaration.name.eq_ignore_ascii_case(property))
            {
                if array_index >= declaration.array_dim {
                    result.unresolved_reason = Some(DefaultUnresolvedReason::InvalidArrayIndex);
                    return result;
                }
                // UClass::SerializeDefaultObject compares each property with the super
                // class CDO (SerializeVersionedTaggedProperties); a property this class
                // introduces has no super value (ContainerPtrToValuePtrForDefaults is
                // nullptr), so omission means its type's empty value. A struct is the
                // exception: CompareScriptStruct against nullptr is never identical.
                result.source = DefaultValueSource::DeclaredDefaultOmitted;
                result.source_class = Some(resolved_class);
                result.source_object = Some(cdo);
                result.unresolved_reason = Some(
                    if declaration.flags & (CPF_DEPRECATED | CPF_SKIP_SERIALIZATION) != 0 {
                        DefaultUnresolvedReason::DeclaredNotSerialized
                    } else if declaration.type_name == STRUCT_PROPERTY {
                        DefaultUnresolvedReason::StructValueMissing
                    } else {
                        DefaultUnresolvedReason::OmittedEqualsTypeDefault
                    },
                );
                return result;
            }
            let Some(parent) = &defaults.parent_class else {
                result.unresolved_reason = Some(DefaultUnresolvedReason::NoParentClass);
                return result;
            };
            current = qualify_object(&asset.package_path, parent);
            expected_cdo = defaults
                .archetype
                .as_ref()
                .map(|object| qualify_object(&asset.package_path, object));
        }
    }
}

fn is_skipped_tag(value: &DecodedValue) -> bool {
    value
        .get("@skipped")
        .and_then(DecodedValue::as_bool)
        .unwrap_or(false)
}

fn contains_opaque(value: &DecodedValue) -> bool {
    value.is_opaque()
        || value
            .as_array()
            .is_some_and(|values| values.iter().any(contains_opaque))
        || value
            .as_object()
            .is_some_and(|values| values.values().any(contains_opaque))
}
