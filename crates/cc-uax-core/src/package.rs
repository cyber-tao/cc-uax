//! Parsed representation of a UE5 package and the top-level parse orchestration:
//! header → name/import/export tables → soft-object-path and soft-package-reference
//! tables, plus the name/object index resolution shared by the output and reference
//! layers.

use crate::asset_registry::{DependencyFlags, read_dependency_flags};
use crate::name::NameMap;
use crate::object::{ObjectExport, ObjectImport};
use crate::property::read_soft_object_path;
use crate::reader::{FSTRING_LENGTH_BYTES, RAW_NAME_BYTES, RawName, Reader, seek_to_table};
use crate::structured_value::{Value, json};
use crate::summary::PackageFileSummary;
use crate::version::{ue4, ue5};
use anyhow::{Result, bail};

/// Maximum outer-chain depth when resolving a full object name; guards against
/// cyclic outer references in malformed packages.
const MAX_RESOLVE_DEPTH: u32 = 64;

pub struct Package {
    pub(crate) summary: PackageFileSummary,
    pub(crate) names: NameMap,
    pub(crate) imports: Vec<ObjectImport>,
    pub(crate) exports: Vec<ObjectExport>,
    pub(crate) soft_object_paths: Vec<Value>,
    pub(crate) soft_object_path_error: Option<String>,
    pub(crate) soft_package_references: Vec<String>,
    pub(crate) soft_package_reference_error: Option<String>,
    /// The package-level metadata table (`METADATA_SERIALIZATION_OFFSET`, UE5.6+):
    /// `{ object_metadata: [{object, values}], root_metadata: {..} }`, the same
    /// shape the `UMetaData` export carries on older packages. `None` when the
    /// package has no table.
    pub(crate) package_metadata: Option<Value>,
    pub(crate) package_metadata_error: Option<String>,
    /// Which imports and soft package references UE recorded as used in game, when
    /// the package carries them (see [`crate::asset_registry`]).
    pub(crate) dependency_flags: Option<DependencyFlags>,
    pub(crate) dependency_flags_error: Option<String>,
}

impl Package {
    pub(crate) fn parse(data: &[u8]) -> Result<Package> {
        let mut r = Reader::new(data);
        let summary = PackageFileSummary::parse(&mut r)?;
        // A physical slice bounds seeks and skips as well as primitive reads.
        // An extent failure can send us the entire file including bulk data.
        let header_size = summary.header_size(r.pos(), r.len())?;
        let data = &data[..header_size];
        let mut r = Reader::new(data);

        let ue4 = summary.file_version_ue4;
        let ue5 = summary.file_version_ue5;
        let filter_editor = summary.filter_editor_only();

        let names = NameMap::parse(&mut r, summary.name_offset, summary.name_count, ue4)?;
        let mut imports = ObjectImport::parse_table(
            &mut r,
            summary.import_offset,
            summary.import_count,
            ue4,
            ue5,
            filter_editor,
            &summary.engine_version,
        )?;
        let exports = ObjectExport::parse_table(
            &mut r,
            summary.export_offset,
            summary.export_count,
            ue4,
            ue5,
        )?;
        validate_table_indices(&names, &imports, &exports)?;
        // FObjectImport::Serialize (5.8+) reuses ObjectName for an absent
        // PackageName in filtered packages. Validate both fields before fixup.
        if filter_editor {
            for import in &mut imports {
                if let Some(package) = import.package_name
                    && package.number == import.object_name.number
                    && (package.index == import.object_name.index
                        || names
                            .resolve_raw(package)
                            .eq_ignore_ascii_case(&names.resolve_raw(import.object_name)))
                {
                    import.package_name = None;
                }
            }
        }

        let (soft_object_paths, soft_object_path_error) = parse_soft_object_path_table(
            &mut r,
            &names,
            summary.soft_object_paths_offset,
            summary.soft_object_paths_count,
            ue4,
            ue5,
        );

        let (soft_package_references, soft_package_reference_error) = parse_soft_package_references(
            &mut r,
            &names,
            summary.soft_package_references_offset,
            summary.soft_package_references_count,
            ue4,
        );

        let mut package = Package {
            summary,
            names,
            imports,
            exports,
            soft_object_paths,
            soft_object_path_error,
            soft_package_references,
            soft_package_reference_error,
            package_metadata: None,
            package_metadata_error: None,
            dependency_flags: None,
            dependency_flags_error: None,
        };
        let (package_metadata, package_metadata_error) =
            parse_package_metadata_table(&mut r, &package);
        package.package_metadata = package_metadata;
        package.package_metadata_error = package_metadata_error;
        // A broken soft-reference table already has its own diagnostic and leaves
        // no count the bit array could be checked against.
        if package.soft_package_reference_error.is_none() {
            match read_dependency_flags(
                data,
                &package.summary,
                package.imports.len(),
                package.soft_package_references.len(),
            ) {
                Ok(flags) => package.dependency_flags = flags,
                Err(error) => package.dependency_flags_error = Some(format!("{error:#}")),
            }
        }
        Ok(package)
    }

    pub fn resolve_full_name(&self, index: i32) -> String {
        self.resolve_full_name_at(index, 0)
    }

    /// Walk the outer chain to build a dotted full name. `depth` guards against
    /// cyclic outer references in malformed packages; see `MAX_RESOLVE_DEPTH`.
    fn resolve_full_name_at(&self, index: i32, depth: u32) -> String {
        if index == 0 || depth > MAX_RESOLVE_DEPTH {
            return String::new();
        }
        if index < 0 {
            let Some(i) = index
                .checked_neg()
                .and_then(|value| value.checked_sub(1))
                .and_then(|value| usize::try_from(value).ok())
            else {
                return format!("<invalid_package_index#{index}>");
            };
            match self.imports.get(i) {
                Some(imp) => {
                    let name = self.names.resolve_raw(imp.object_name);
                    let outer = self.resolve_full_name_at(imp.outer_index.0, depth + 1);
                    if outer.is_empty() {
                        name
                    } else {
                        format!("{outer}.{name}")
                    }
                }
                None => format!("<invalid_import#{i}>"),
            }
        } else {
            let i = (index - 1) as usize;
            match self.exports.get(i) {
                Some(exp) => {
                    let name = self.names.resolve_raw(exp.object_name);
                    let outer = self.resolve_full_name_at(exp.outer_index.0, depth + 1);
                    if outer.is_empty() {
                        name
                    } else {
                        format!("{outer}.{name}")
                    }
                }
                None => format!("<invalid_export#{i}>"),
            }
        }
    }

    pub fn resolve_object_ref(&self, index: i32) -> Value {
        if index == 0 {
            return Value::Null;
        }
        let full = self.resolve_full_name(index);
        json!({ "ref": full, "index": index })
    }
}

fn validate_table_indices(
    names: &NameMap,
    imports: &[ObjectImport],
    exports: &[ObjectExport],
) -> Result<()> {
    let validate_name = |raw: RawName, table: &str, row: usize, field: &str| -> Result<()> {
        if !names.is_valid(raw) {
            bail!(
                "{table} row {row} {field} has invalid FName (index {}, number {}, name count {})",
                raw.index,
                raw.number,
                names.names.len()
            );
        }
        Ok(())
    };
    let validate_index = |index: i32, table: &str, row: usize, field: &str| -> Result<()> {
        let valid = if index < 0 {
            (-i64::from(index)) as u64 <= imports.len() as u64
        } else {
            index as u64 <= exports.len() as u64
        };
        if !valid {
            bail!(
                "{table} row {row} {field} has invalid package index {index} ({} imports, {} exports)",
                imports.len(),
                exports.len()
            );
        }
        Ok(())
    };
    for (row, import) in imports.iter().enumerate() {
        for (field, value) in [
            ("ClassPackage", import.class_package),
            ("ClassName", import.class_name),
            ("ObjectName", import.object_name),
        ] {
            validate_name(value, "import", row + 1, field)?;
        }
        if let Some(value) = import.package_name {
            validate_name(value, "import", row + 1, "PackageName")?;
        }
        validate_index(import.outer_index.0, "import", row + 1, "OuterIndex")?;
    }
    for (row, export) in exports.iter().enumerate() {
        validate_name(export.object_name, "export", row + 1, "ObjectName")?;
        for (field, value) in [
            ("ClassIndex", export.class_index.0),
            ("SuperIndex", export.super_index.0),
            ("TemplateIndex", export.template_index.0),
            ("OuterIndex", export.outer_index.0),
        ] {
            validate_index(value, "export", row + 1, field)?;
        }
    }

    const UNVISITED: u8 = 0;
    const ACTIVE: u8 = 1;
    const COMPLETE: u8 = 2;
    let mut states = vec![UNVISITED; imports.len() + exports.len()];
    for start in 0..states.len() {
        if states[start] != UNVISITED {
            continue;
        }
        let mut chain = Vec::new();
        let mut current = Some(start);
        while let Some(slot) = current {
            if states[slot] == COMPLETE {
                break;
            }
            if states[slot] == ACTIVE {
                let (table, row) = if slot < imports.len() {
                    ("import", slot + 1)
                } else {
                    ("export", slot - imports.len() + 1)
                };
                bail!("{table} row {row} OuterIndex forms a cycle");
            }
            states[slot] = ACTIVE;
            chain.push(slot);
            let outer = if slot < imports.len() {
                imports[slot].outer_index.0
            } else {
                exports[slot - imports.len()].outer_index.0
            };
            current = if outer < 0 {
                Some((-i64::from(outer) - 1) as usize)
            } else if outer > 0 {
                Some(imports.len() + (outer - 1) as usize)
            } else {
                None
            };
        }
        for slot in chain {
            states[slot] = COMPLETE;
        }
    }
    Ok(())
}

fn parse_soft_object_path_table(
    r: &mut Reader,
    names: &NameMap,
    offset: i32,
    count: i32,
    file_version_ue4: i32,
    file_version_ue5: i32,
) -> (Vec<Value>, Option<String>) {
    let mut out = Vec::new();
    // Same guard as every other header table, but a failure here is reported to
    // the caller rather than aborting the parse: a package with an unreadable
    // soft-path table still yields usable name/import/export evidence.
    match seek_to_table(
        r,
        "soft object path table",
        offset,
        count,
        soft_object_path_min_bytes(file_version_ue5),
    ) {
        Ok(true) => {}
        Ok(false) => return (out, None),
        Err(err) => return (out, Some(format!("{err:#}"))),
    }
    out.reserve(count as usize);
    // The table has no separate end offset. The reader ends at TotalHeaderSize.
    let table_end = r.len();
    for i in 0..count {
        match read_soft_object_path(r, names, file_version_ue4, file_version_ue5, table_end) {
            Ok(v) => out.push(v),
            Err(err) => {
                return (
                    out,
                    Some(format!(
                        "soft object path table entry {}/{} failed at offset {}: {err:#}",
                        i + 1,
                        count,
                        r.pos()
                    )),
                );
            }
        }
    }
    (out, None)
}

/// Smallest on-disk `FSoftObjectPath` entry: an `FTopLevelAssetPath` (two FNames)
/// from `FSOFTOBJECTPATH_REMOVE_ASSET_PATH_FNAMES` on, one FName before it, plus
/// the 4-byte length of an empty sub-path FString.
fn soft_object_path_min_bytes(file_version_ue5: i32) -> u64 {
    let asset_path = if file_version_ue5 >= ue5::FSOFTOBJECTPATH_REMOVE_ASSET_PATH_FNAMES {
        2 * RAW_NAME_BYTES
    } else {
        RAW_NAME_BYTES
    };
    asset_path + FSTRING_LENGTH_BYTES
}

/// The package metadata table `SavePackageUtilities.cpp::SaveMetaData` writes at
/// `Summary.MetaDataOffset` from `METADATA_SERIALIZATION_OFFSET` on, read the way
/// `FLinkerLoad::SerializeMetaData` reads it: `int32 NumObjectMetaDataMap`,
/// `int32 NumRootMetaDataMap`, then that many `(FSoftObjectPath, TMap<FName,
/// FString>)` pairs and `(FName, FString)` pairs. The soft path goes through the
/// linker, so it is an index into the header's soft-object-path list when that
/// list is non-empty and an inline path otherwise — the same rule every tagged
/// `FSoftObjectPath` follows.
///
/// A failure is reported to the caller rather than aborting the parse: the table
/// is evidence about the package (Blueprint tooltips, categories, `BlueprintType`)
/// but every name/import/export table is still usable without it.
pub(crate) fn parse_package_metadata_table(
    r: &mut Reader,
    package: &Package,
) -> (Option<Value>, Option<String>) {
    let offset = package.summary.metadata_offset;
    if package.summary.file_version_ue5 < ue5::METADATA_SERIALIZATION_OFFSET || offset == 0 {
        return (None, None);
    }
    match read_package_metadata_table(r, package, offset) {
        Ok(value) => (Some(value), None),
        Err(err) => (
            None,
            Some(format!(
                "package metadata table at offset {offset} failed at offset {}: {err:#}",
                r.pos()
            )),
        ),
    }
}

fn read_package_metadata_table(r: &mut Reader, package: &Package, offset: i32) -> Result<Value> {
    if offset < 0 {
        anyhow::bail!("package metadata offset {offset} is negative");
    }
    r.seek(offset as u64)?;
    // The table has no separate end offset. The reader ends at TotalHeaderSize.
    let end = r.len();
    let object_count = r.read_i32_within(end, "object metadata map count")?;
    let root_count = r.read_i32_within(end, "root metadata map count")?;
    // Each object entry is at least a soft path (index or two names) plus a map
    // count; each root entry at least a name plus a string length.
    crate::reader::validate_dynamic_count(
        object_count,
        r.remaining(),
        FSTRING_LENGTH_BYTES * 2,
        "object metadata map",
    )?;
    crate::reader::validate_dynamic_count(
        root_count,
        r.remaining(),
        RAW_NAME_BYTES + FSTRING_LENGTH_BYTES,
        "root metadata map",
    )?;

    let mut object_metadata = Vec::with_capacity(object_count as usize);
    for _ in 0..object_count {
        let object = read_linker_soft_object_path(r, package, end)?;
        let count = r.read_i32_within(end, "metadata value count")?;
        let values = read_metadata_values(r, &package.names, end, count)?;
        object_metadata.push(json!({ "object": object, "values": values }));
    }
    let root_metadata = read_metadata_values(r, &package.names, end, root_count)?;
    Ok(json!({
        "object_metadata": object_metadata,
        "root_metadata": root_metadata,
    }))
}

/// `FLinkerLoad::operator<<(FSoftObjectPath&)`: an index into the header list
/// when the package carries one, the inline path otherwise.
fn read_linker_soft_object_path(r: &mut Reader, package: &Package, end: u64) -> Result<Value> {
    if package.soft_object_path_error.is_some() {
        anyhow::bail!(
            "the soft object path list could not be read, so the metadata object key cannot be resolved"
        );
    }
    if !package.soft_object_paths.is_empty() {
        let index = r.read_i32_within(end, "metadata object path index")?;
        return usize::try_from(index)
            .ok()
            .and_then(|index| package.soft_object_paths.get(index).cloned())
            .ok_or_else(|| anyhow::anyhow!("soft object path index out of range: {index}"));
    }
    read_soft_object_path(
        r,
        &package.names,
        package.summary.file_version_ue4,
        package.summary.file_version_ue5,
        end,
    )
}

/// The header table stores both outer counts up front, whereas UMetaData
/// writes the root count after the objects. The FName/FString entries match.
pub(crate) fn read_metadata_values(
    r: &mut Reader,
    names: &NameMap,
    end: u64,
    count: i32,
) -> Result<Value> {
    let end = end.min(r.limit());
    crate::reader::validate_dynamic_count(
        count,
        end.saturating_sub(r.pos()),
        RAW_NAME_BYTES + FSTRING_LENGTH_BYTES,
        "metadata value",
    )?;
    let mut map = crate::structured_value::Map::new();
    for _ in 0..count {
        let key = names.read_checked(r, end, "metadata key")?;
        let value = r.read_fstring_within(end, "metadata value")?;
        map.insert(key, json!(value));
    }
    Ok(Value::Object(map))
}

/// The SoftPackageReferences header table (written by SavePackage from
/// FLinkerSave::SoftPackageReferenceList), read the way
/// `FPackageReader::SerializeSoftPackageReferenceList` reads it: one FName package
/// name per entry from `VER_UE4_ADDED_SOFT_OBJECT_PATH`, an FString before it, and
/// before `VER_UE4_KEEP_ONLY_PACKAGE_NAMES_IN_STRING_ASSET_REFERENCES_MAP` that
/// FString is an object path that is reduced to its package name.
pub(crate) fn parse_soft_package_references(
    r: &mut Reader,
    names: &NameMap,
    offset: i32,
    count: i32,
    file_version_ue4: i32,
) -> (Vec<String>, Option<String>) {
    let mut out = Vec::new();
    let as_names = file_version_ue4 >= ue4::VER_UE4_ADDED_SOFT_OBJECT_PATH;
    match seek_to_table(
        r,
        "soft package reference table",
        offset,
        count,
        if as_names {
            RAW_NAME_BYTES
        } else {
            FSTRING_LENGTH_BYTES
        },
    ) {
        Ok(true) => {}
        Ok(false) => return (out, None),
        Err(err) => return (out, Some(format!("{err:#}"))),
    }
    out.reserve(count as usize);
    for i in 0..count {
        let entry = if as_names {
            names.read_checked(r, r.limit(), "soft package name")
        } else {
            r.read_fstring().map(|path| {
                if file_version_ue4
                    >= ue4::VER_UE4_KEEP_ONLY_PACKAGE_NAMES_IN_STRING_ASSET_REFERENCES_MAP
                {
                    path
                } else {
                    normalize_legacy_soft_reference(&path)
                }
            })
        };
        match entry {
            Ok(reference) => out.push(reference),
            Err(err) => {
                return (
                    out,
                    Some(format!(
                        "soft package reference entry {}/{} failed at offset {}: {err:#}",
                        i + 1,
                        count,
                        r.pos()
                    )),
                );
            }
        }
    }
    (out, None)
}

/// Reduces a pre-`KEEP_ONLY_PACKAGE_NAMES` soft reference to its package name:
/// `Class'/Game/A/B.B'` and `/Game/A/B.B:Sub` both become `/Game/A/B`. An entry
/// that names no mount-rooted package becomes empty, which the reference
/// builders drop.
fn normalize_legacy_soft_reference(path: &str) -> String {
    let unquoted = match (path.find('\''), path.rfind('\'')) {
        (Some(open), Some(close)) if close > open => &path[open + 1..close],
        _ => path,
    };
    crate::references::package_path_from_object_path(unquoted).unwrap_or_default()
}
