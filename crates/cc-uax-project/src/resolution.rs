use crate::{AssetAnalysisSummary, AssetRecord, MountTable, ScanFailure, ScanFailureStage};
use cc_uax_core::{
    AnalysisStatus, AssetAnalysis, AssetProperty, DecodedValue, PropertyDecodeStatus,
    package_path_from_object_path,
};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const REFERENCE_SOURCE_EXAMPLES: usize = 4;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AssetResolutionEvidence {
    /// Hashed names of the package's own exports (see [`ObjectKeys`]).
    #[serde(default, skip_serializing_if = "ObjectKeys::is_empty")]
    pub object_keys: ObjectKeys,
    /// Exports named by an absolute path, in export order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_objects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirectors: Vec<SerializedRedirector>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<SerializedClassDefaults>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_references: Vec<ObjectReferenceEvidence>,
}

impl AssetResolutionEvidence {
    pub fn is_empty(&self) -> bool {
        self.object_keys.is_empty()
            && self.external_objects.is_empty()
            && self.redirectors.is_empty()
            && self.classes.is_empty()
            && self.object_references.is_empty()
    }

    /// Records the export names of a package: relative names become hashed keys
    /// and absolute names stay as strings.
    pub fn set_objects<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        let mut keys = Vec::new();
        self.external_objects.clear();
        for name in names {
            if name.starts_with('/') {
                self.external_objects.push(name.to_owned());
            } else {
                keys.push(object_key(name));
            }
        }
        self.object_keys = ObjectKeys::from_keys(keys);
    }

    /// Whether the package has an export with this relative name, ignoring ASCII
    /// case and treating `:` as `.`.
    pub fn contains_object(&self, relative_name: &str) -> bool {
        self.object_keys.contains(object_key(relative_name))
    }

    /// Whether `qualified`, an object path in `package`, names one of its exports.
    pub(crate) fn contains_qualified(&self, package: &str, qualified: &str) -> bool {
        let relative = qualified
            .get(..package.len())
            .filter(|prefix| prefix.eq_ignore_ascii_case(package))
            .and_then(|_| qualified[package.len()..].strip_prefix('.'));
        relative.is_some_and(|name| self.contains_object(name))
            || self
                .external_objects
                .iter()
                .any(|object| qualify_object(package, object).eq_ignore_ascii_case(qualified))
    }

    pub(crate) fn from_analysis(analysis: &AssetAnalysis) -> Self {
        let mut references = BTreeMap::new();
        let mut redirectors = Vec::new();
        let mut classes = Vec::new();
        let local_objects: HashSet<_> = analysis
            .exports
            .iter()
            .filter(|export| !cc_uax_core::is_object_redirector_class(&export.class))
            .map(|export| export.full_name.as_str())
            .collect();
        for export in &analysis.exports {
            let source = format!("/exports/{}", export.index);
            for (index, property) in export.properties.iter().enumerate() {
                if property.value.as_object().is_none() && property.value.as_array().is_none() {
                    continue;
                }
                collect_references(
                    &property.value,
                    &format!("{source}/properties/{index}/value"),
                    &local_objects,
                    &mut references,
                );
            }
            if cc_uax_core::is_object_redirector_class(&export.class) {
                let destination = export.redirector_destination.as_ref();
                redirectors.push(SerializedRedirector {
                    object: export.full_name.clone(),
                    destination_decoded: destination.is_some(),
                    destination: destination
                        .and_then(|value| value.get("ref"))
                        .and_then(DecodedValue::as_str)
                        .map(str::to_owned),
                });
            }
            if let Some(script) = &export.script {
                if let Some(class) = &script.class
                    && class.generated_by.is_some()
                {
                    let cdo = class.default_object.as_ref().and_then(|name| {
                        analysis
                            .exports
                            .iter()
                            .find(|object| object.full_name == *name)
                    });
                    classes.push(SerializedClassDefaults {
                        class: export.full_name.clone(),
                        parent_class: script.super_struct.clone(),
                        default_object: class.default_object.clone(),
                        archetype: cdo
                            .filter(|object| !object.template_name.is_empty())
                            .map(|object| object.template_name.clone()),
                        declared_properties: script
                            .properties
                            .iter()
                            .map(|property| DefaultPropertyDeclaration {
                                name: property.name.clone(),
                                array_dim: property.array_dim,
                                type_name: property.type_name.clone(),
                                flags: property.flags,
                            })
                            .collect(),
                        property_status: cdo.and_then(|object| object.property_status),
                        saved_properties: cdo
                            .map_or_else(Vec::new, |object| object.properties.clone()),
                    });
                }
                if let Some(code) = &script.bytecode {
                    for (index, reference) in code.references.iter().enumerate() {
                        if matches!(
                            reference.kind.as_str(),
                            "object" | "class" | "function" | "struct" | "soft_object"
                        ) {
                            record_reference(
                                &reference.target,
                                &format!("{source}/script/bytecode/references/{index}"),
                                &local_objects,
                                &mut references,
                            );
                        }
                    }
                }
            }
        }
        for graph in &analysis.graphs {
            for node in &graph.nodes {
                for pin in &node.pins {
                    if let Some(value) = &pin.default_object {
                        collect_references(
                            value,
                            &format!(
                                "/graphs/{}/nodes/{}/pins/{}/default_object",
                                graph.index, node.index, pin.pin_id
                            ),
                            &local_objects,
                            &mut references,
                        );
                    }
                }
            }
        }
        let mut evidence = Self {
            redirectors,
            classes,
            object_references: references.into_values().collect(),
            ..Self::default()
        };
        evidence.set_objects(
            analysis
                .exports
                .iter()
                .map(|export| export.full_name.as_str()),
        );
        evidence
    }
}

/// FNV-1a 64-bit hash of an export name, ASCII-lowercased with `:` read as `.`.
///
/// A collision would only make a missing object look present. At the ~500k names a
/// large project holds, the chance of one is about 1e-8.
fn object_key(name: &str) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    name.bytes().fold(OFFSET, |hash, byte| {
        let byte = if byte == b':' {
            b'.'
        } else {
            byte.to_ascii_lowercase()
        };
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    })
}

/// The sorted, deduplicated hashes of a package's relative export names. It
/// serializes as one string of 16 lowercase hex digits per key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectKeys(Vec<u64>);

impl ObjectKeys {
    fn from_keys(mut keys: Vec<u64>) -> Self {
        keys.sort_unstable();
        keys.dedup();
        keys.shrink_to_fit();
        Self(keys)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    fn contains(&self, key: u64) -> bool {
        self.0.binary_search(&key).is_ok()
    }
}

impl Serialize for ObjectKeys {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(self.0.len() * 16);
        for key in &self.0 {
            text.push_str(&format!("{key:016x}"));
        }
        serializer.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for ObjectKeys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if !text.is_ascii() || text.len() % 16 != 0 {
            return Err(serde::de::Error::custom(
                "object keys are 16 hex digits each",
            ));
        }
        let keys = text
            .as_bytes()
            .chunks(16)
            .map(|chunk| {
                std::str::from_utf8(chunk)
                    .ok()
                    .and_then(|digits| u64::from_str_radix(digits, 16).ok())
                    .ok_or_else(|| serde::de::Error::custom("object key is not hex"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::from_keys(keys))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerializedRedirector {
    pub object: String,
    pub destination_decoded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SerializedClassDefaults {
    pub class: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_object: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archetype: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_properties: Vec<DefaultPropertyDeclaration>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub property_status: Option<PropertyDecodeStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_properties: Vec<AssetProperty>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultPropertyDeclaration {
    pub name: String,
    pub array_dim: i32,
    /// The `FFieldClass` name, e.g. `IntProperty` or `StructProperty`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub type_name: String,
    /// `EPropertyFlags` as saved.
    #[serde(default, skip_serializing_if = "is_zero_flags")]
    pub flags: u64,
}

fn is_zero_flags(flags: &u64) -> bool {
    *flags == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectReferenceEvidence {
    pub target: String,
    pub occurrences: usize,
    pub source_paths: Vec<String>,
    pub omitted_sources: usize,
}

fn collect_references(
    value: &DecodedValue,
    source: &str,
    local_objects: &HashSet<&str>,
    references: &mut BTreeMap<String, ObjectReferenceEvidence>,
) {
    if let Some(object) = value.as_object() {
        if let Some(target) = object.get("ref").and_then(DecodedValue::as_str) {
            record_reference(target, source, local_objects, references);
            return;
        }
        if let Some(target) = object.get("asset_path").and_then(DecodedValue::as_str) {
            let target = match object.get("sub_path").and_then(DecodedValue::as_str) {
                Some(subpath) if !subpath.is_empty() => format!("{target}:{subpath}"),
                _ => target.to_owned(),
            };
            record_reference(&target, source, local_objects, references);
            return;
        }
        for (name, nested) in object.iter() {
            if nested.as_object().is_none() && nested.as_array().is_none() {
                continue;
            }
            let name = name.replace('~', "~0").replace('/', "~1");
            collect_references(
                nested,
                &format!("{source}/{name}"),
                local_objects,
                references,
            );
        }
    } else if let Some(array) = value.as_array() {
        for (index, nested) in array.iter().enumerate() {
            if nested.as_object().is_none() && nested.as_array().is_none() {
                continue;
            }
            collect_references(
                nested,
                &format!("{source}/{index}"),
                local_objects,
                references,
            );
        }
    }
}

fn record_reference(
    target: &str,
    source: &str,
    local_objects: &HashSet<&str>,
    references: &mut BTreeMap<String, ObjectReferenceEvidence>,
) {
    if target.is_empty() || target.eq_ignore_ascii_case("None") {
        return;
    }
    if target
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("/Script/"))
        || (!target.starts_with('/') && local_objects.contains(target))
    {
        return;
    }
    let evidence = references
        .entry(target.to_owned())
        .or_insert_with(|| ObjectReferenceEvidence {
            target: target.to_owned(),
            occurrences: 0,
            source_paths: Vec::new(),
            omitted_sources: 0,
        });
    evidence.occurrences += 1;
    if evidence.source_paths.len() < REFERENCE_SOURCE_EXAMPLES {
        evidence.source_paths.push(source.to_owned());
    } else {
        evidence.omitted_sources += 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceResolutionStatus {
    Resolved,
    OutsideIndexedMounts,
    MissingPackage,
    /// No matching export was serialized in the indexed package. Native
    /// constructors or PostLoad may create it, so this does not prove runtime absence.
    ObjectNotSerialized,
    PackageUnavailable,
    RedirectCycle,
    RedirectDestinationUndecoded,
    NullRedirectDestination,
    InvalidReference,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedirectStep {
    pub object: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectReferenceResolution {
    pub serialized_target: String,
    pub qualified_target: String,
    pub status: ReferenceResolutionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_target: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirect_chain: Vec<RedirectStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyResolution {
    pub source_package: String,
    pub source_paths: Vec<String>,
    pub occurrences: usize,
    pub omitted_sources: usize,
    pub resolution: ObjectReferenceResolution,
}

pub(crate) fn qualify_object(package: &str, object: &str) -> String {
    if object.starts_with('/') {
        object.replace(':', ".")
    } else {
        format!("{package}.{}", object.replace(':', "."))
    }
}

/// An export a reference resolved to. `object` is the stored absolute name of an
/// export of another package; a package's own exports are only hashed, so for
/// those it is `None` and the queried name is the spelling.
#[derive(Clone, Copy)]
struct IndexedObject<'a> {
    package: &'a str,
    object: Option<&'a str>,
    ordinal: usize,
}

type ObjectLookup<'a> = HashMap<String, HashMap<String, Option<IndexedObject<'a>>>>;

pub(crate) struct ReferenceResolver<'a> {
    assets: &'a BTreeMap<String, AssetRecord>,
    mounts: &'a MountTable,
    packages: BTreeMap<String, &'a str>,
    objects: RefCell<ObjectLookup<'a>>,
    external_objects: HashMap<String, Vec<IndexedObject<'a>>>,
    redirects: BTreeMap<String, (String, &'a SerializedRedirector)>,
    unavailable: BTreeSet<String>,
}

impl<'a> ReferenceResolver<'a> {
    pub(crate) fn new(
        assets: &'a BTreeMap<String, AssetRecord>,
        mounts: &'a MountTable,
        failures: &[ScanFailure],
    ) -> Self {
        let mut external_objects: HashMap<String, Vec<IndexedObject<'_>>> = HashMap::new();
        let mut redirects = BTreeMap::new();
        for (package, asset) in assets {
            for (ordinal, object) in asset
                .analysis
                .resolution
                .external_objects
                .iter()
                .enumerate()
            {
                let Some((owner, _)) = object.split_once('.') else {
                    continue;
                };
                external_objects
                    .entry(owner.to_ascii_lowercase())
                    .or_default()
                    .push(IndexedObject {
                        package,
                        object: Some(object),
                        ordinal,
                    });
            }
            for redirect in &asset.analysis.resolution.redirectors {
                let path = qualify_object(package, &redirect.object);
                redirects.insert(path.to_ascii_lowercase(), (path, redirect));
            }
        }
        let mut unavailable = BTreeSet::new();
        for failure in failures.iter().filter(|failure| {
            matches!(
                failure.stage,
                ScanFailureStage::Read | ScanFailureStage::Parse | ScanFailureStage::Index
            )
        }) {
            for mount in mounts.mounts() {
                if let Ok(relative) = failure.path.strip_prefix(mount.disk_root())
                    && let Ok(package) = crate::package_path_from_relative(
                        &relative.to_string_lossy().replace('\\', "/"),
                        mount.package_root(),
                    )
                {
                    unavailable.insert(package.to_ascii_lowercase());
                }
            }
        }
        Self {
            assets,
            mounts,
            packages: assets
                .keys()
                .map(|package| (package.to_ascii_lowercase(), package.as_str()))
                .collect(),
            objects: RefCell::new(HashMap::new()),
            external_objects,
            redirects,
            unavailable,
        }
    }

    fn find_object(&self, package: &str, name: &str) -> Option<IndexedObject<'a>> {
        let mut packages = self.objects.borrow_mut();
        if let Some(found) = packages.get(package).and_then(|objects| objects.get(name)) {
            return *found;
        }
        let local = self.packages.get(package).and_then(|canonical| {
            self.assets[*canonical]
                .analysis
                .resolution
                .contains_object(name)
                .then_some(IndexedObject {
                    package: canonical,
                    object: None,
                    ordinal: usize::MAX,
                })
        });
        let external = self.external_objects.get(package).and_then(|objects| {
            objects
                .iter()
                .rev()
                .find(|object| {
                    object_name_matches(
                        object
                            .object
                            .and_then(|object| object.split_once('.'))
                            .expect("indexed absolute object")
                            .1,
                        name,
                    )
                })
                .copied()
        });
        let found = local
            .into_iter()
            .chain(external)
            .max_by_key(|object| (object.package, object.ordinal));
        if let Some(objects) = packages.get_mut(package) {
            objects.insert(name.to_owned(), found);
        } else {
            packages.insert(
                package.to_owned(),
                HashMap::from([(name.to_owned(), found)]),
            );
        }
        found
    }

    pub(crate) fn resolve(
        &self,
        source_package: &str,
        serialized_target: &str,
    ) -> ObjectReferenceResolution {
        let qualified = qualify_object(source_package, serialized_target);
        let mut result = ObjectReferenceResolution {
            serialized_target: serialized_target.to_owned(),
            qualified_target: qualified.clone(),
            status: ReferenceResolutionStatus::InvalidReference,
            resolved_target: None,
            redirect_chain: Vec::new(),
        };
        if serialized_target.is_empty() || serialized_target.starts_with('<') {
            return result;
        }
        let mut current = qualified;
        let mut visited = BTreeSet::new();
        loop {
            let key = current.to_ascii_lowercase();
            if let Some((object, redirect)) = self.redirects.get(&key) {
                if !visited.insert(key.clone()) {
                    result.status = ReferenceResolutionStatus::RedirectCycle;
                    return result;
                }
                let package =
                    package_path_from_object_path(object).expect("qualified redirector path");
                let destination = redirect
                    .destination
                    .as_ref()
                    .map(|target| qualify_object(&package, target));
                result.redirect_chain.push(RedirectStep {
                    object: object.clone(),
                    destination: destination.clone(),
                });
                if !redirect.destination_decoded {
                    result.status = ReferenceResolutionStatus::RedirectDestinationUndecoded;
                    return result;
                }
                let Some(destination) = destination else {
                    result.status = ReferenceResolutionStatus::NullRedirectDestination;
                    return result;
                };
                current = destination;
                continue;
            }
            let Some(package) = package_path_from_object_path(&current) else {
                return result;
            };
            let Some(canonical) = self.packages.get(&package.to_ascii_lowercase()) else {
                result.status = if self.unavailable.contains(&package.to_ascii_lowercase()) {
                    ReferenceResolutionStatus::PackageUnavailable
                } else if self.mounts.mounts().iter().any(|mount| {
                    package
                        .to_ascii_lowercase()
                        .starts_with(&format!("{}/", mount.package_root().to_ascii_lowercase()))
                }) {
                    ReferenceResolutionStatus::MissingPackage
                } else {
                    ReferenceResolutionStatus::OutsideIndexedMounts
                };
                return result;
            };
            let summary: &AssetAnalysisSummary = &self.assets[*canonical].analysis;
            if summary.status == AnalysisStatus::Unsupported {
                result.status = ReferenceResolutionStatus::PackageUnavailable;
                return result;
            }
            if !current.contains('.') {
                result.status = ReferenceResolutionStatus::Resolved;
                result.resolved_target = Some((*canonical).to_owned());
            } else if let Some((object, queried)) = key
                .split_once('.')
                .and_then(|(owner, object)| self.find_object(owner, object))
                .zip(current.split_once('.').map(|(_, name)| name))
            {
                result.status = ReferenceResolutionStatus::Resolved;
                result.resolved_target = Some(qualify_object(
                    object.package,
                    object.object.unwrap_or(queried),
                ));
            } else {
                result.status = ReferenceResolutionStatus::ObjectNotSerialized;
            }
            return result;
        }
    }
}

fn object_name_matches(object: &str, name: &str) -> bool {
    object.eq_ignore_ascii_case(name)
        || (object.len() == name.len()
            && object.contains(':')
            && object.bytes().zip(name.bytes()).all(|(left, right)| {
                let left = if left == b':' { b'.' } else { left };
                left.eq_ignore_ascii_case(&right)
            }))
}

pub(crate) fn dependency_resolutions(
    assets: &BTreeMap<String, AssetRecord>,
    mounts: &MountTable,
    failures: &[ScanFailure],
) -> Vec<DependencyResolution> {
    let resolver = ReferenceResolver::new(assets, mounts, failures);
    let mut results = Vec::new();
    for (package, asset) in assets {
        for occurrence in &asset.analysis.resolution.object_references {
            results.extend(dependency_resolution(
                &resolver,
                package,
                &occurrence.target,
                occurrence.occurrences,
                occurrence.source_paths.iter().map(String::as_str),
                occurrence.omitted_sources,
            ));
        }
        for target in &asset.forward_references {
            results.extend(dependency_resolution(
                &resolver,
                package,
                target,
                1,
                std::iter::once("/references"),
                0,
            ));
        }
        for redirector in &asset.analysis.resolution.redirectors {
            results.extend(dependency_resolution(
                &resolver,
                package,
                &redirector.object,
                1,
                std::iter::once("/redirectors"),
                0,
            ));
        }
    }
    results
}

fn dependency_resolution<'a>(
    resolver: &ReferenceResolver<'_>,
    package: &str,
    target: &str,
    occurrences: usize,
    source_paths: impl Iterator<Item = &'a str>,
    omitted_sources: usize,
) -> Option<DependencyResolution> {
    let resolution = resolver.resolve(package, target);
    if resolution.redirect_chain.is_empty()
        && matches!(
            resolution.status,
            ReferenceResolutionStatus::Resolved | ReferenceResolutionStatus::OutsideIndexedMounts
        )
    {
        return None;
    }
    Some(DependencyResolution {
        source_package: package.to_owned(),
        source_paths: source_paths.map(str::to_owned).collect(),
        occurrences,
        omitted_sources,
        resolution,
    })
}
