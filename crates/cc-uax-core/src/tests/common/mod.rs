#![allow(dead_code)]

use crate::object::{ObjectExport, PackageIndex};
use crate::reader::RawName;

pub fn push_u16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
pub fn push_u32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}
pub fn push_i32(v: &mut Vec<u8>, x: i32) {
    v.extend_from_slice(&x.to_le_bytes());
}
pub fn push_i64(v: &mut Vec<u8>, x: i64) {
    v.extend_from_slice(&x.to_le_bytes());
}
pub fn push_u64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_le_bytes());
}
pub fn put_i32(v: &mut [u8], offset: usize, x: i32) {
    v[offset..offset + 4].copy_from_slice(&x.to_le_bytes());
}
pub fn push_raw_name(v: &mut Vec<u8>, index: i32) {
    push_i32(v, index);
    push_i32(v, 0);
}
pub fn push_fstring(v: &mut Vec<u8>, s: &str) {
    if s.is_empty() {
        push_i32(v, 0);
        return;
    }
    push_i32(v, (s.len() + 1) as i32);
    v.extend_from_slice(s.as_bytes());
    v.push(0);
}

const PKG_FILTER_EDITOR_ONLY: u32 = 0x8000_0000;

/// Everything the package summary records that a test varies. The same writer
/// serves UE4-format packages (`file_version_ue5` = 0, `legacy_file_version`
/// -1..=-7) and UE5-format ones (-8/-9), writing each field under exactly the
/// gates `PackageFileSummary::parse` reads it under.
#[derive(Clone)]
pub struct SummarySpec {
    pub legacy_file_version: i32,
    pub file_version_ue4: i32,
    pub file_version_ue5: i32,
    pub package_flags: u32,
    pub engine: (u16, u16),
    pub package_name: String,
    /// Custom versions in the entry layout `legacy_file_version` selects: -2
    /// writes `key.0[3]` as the enum tag, -3..=-5 add a friendly name, -6 and
    /// below write the optimized GUID + version entry. None are written for -1.
    pub custom_versions: Vec<(crate::reader::Guid, i32)>,
    pub compressed_chunks: i32,
}

impl SummarySpec {
    pub fn ue5(file_version_ue5: i32, engine: (u16, u16), legacy_file_version: i32) -> Self {
        Self {
            legacy_file_version,
            file_version_ue4: 522,
            file_version_ue5,
            package_flags: PKG_FILTER_EDITOR_ONLY,
            engine,
            package_name: "TestPkg".to_string(),
            custom_versions: Vec::new(),
            compressed_chunks: 0,
        }
    }

    pub fn ue4(legacy_file_version: i32, file_version_ue4: i32, engine: (u16, u16)) -> Self {
        Self {
            legacy_file_version,
            file_version_ue4,
            file_version_ue5: 0,
            package_flags: PKG_FILTER_EDITOR_ONLY,
            engine,
            package_name: "TestPkg".to_string(),
            custom_versions: Vec::new(),
            compressed_chunks: 0,
        }
    }

    fn filter_editor_only(&self) -> bool {
        self.package_flags & PKG_FILTER_EDITOR_ONLY != 0
    }
}

/// Byte positions of the `int32` fields a table writer patches after the fact.
/// `soft_*` stay zero when the version does not serialize the soft package
/// reference table.
#[derive(Default, Clone, Copy)]
pub struct SummaryOffsets {
    pub total_header_size: usize,
    pub name_count: usize,
    pub name_offset: usize,
    pub export_count: usize,
    pub export_offset: usize,
    pub import_count: usize,
    pub import_offset: usize,
    pub soft_count: usize,
    pub soft_offset: usize,
}

pub fn write_summary(spec: &SummarySpec) -> (Vec<u8>, SummaryOffsets) {
    use crate::version::{ue4, ue5};
    let legacy = spec.legacy_file_version;
    let ue4v = spec.file_version_ue4;
    let ue5v = spec.file_version_ue5;
    let filter_editor_only = spec.filter_editor_only();
    let (major, minor) = spec.engine;
    let mut at = SummaryOffsets::default();
    let mut d = Vec::new();
    push_u32(&mut d, 0x9E2A_83C1); // PACKAGE_FILE_TAG
    push_i32(&mut d, legacy);
    if legacy != -4 {
        push_i32(&mut d, 0); // legacy ue3 version
    }
    push_i32(&mut d, ue4v);
    if legacy <= -8 {
        push_i32(&mut d, ue5v);
    }
    push_i32(&mut d, 0); // file_version_licensee
    if ue5v >= ue5::PACKAGE_SAVED_HASH {
        d.extend_from_slice(&[0u8; 20]); // saved_hash
        at.total_header_size = d.len();
        push_i32(&mut d, 0);
    }
    if legacy <= -2 {
        push_i32(&mut d, spec.custom_versions.len() as i32);
        for (key, version) in &spec.custom_versions {
            match legacy {
                -2 => {
                    push_u32(&mut d, key.0[3]);
                    push_i32(&mut d, *version);
                }
                -5..=-3 => {
                    for word in key.0 {
                        push_u32(&mut d, word);
                    }
                    push_i32(&mut d, *version);
                    push_fstring(&mut d, "Dev-Version");
                }
                _ => {
                    for word in key.0 {
                        push_u32(&mut d, word);
                    }
                    push_i32(&mut d, *version);
                }
            }
        }
    }
    if ue5v < ue5::PACKAGE_SAVED_HASH {
        at.total_header_size = d.len();
        push_i32(&mut d, 0);
    }
    push_fstring(&mut d, &spec.package_name);
    push_u32(&mut d, spec.package_flags);
    at.name_count = d.len();
    push_i32(&mut d, 0);
    at.name_offset = d.len();
    push_i32(&mut d, 0);
    if ue5v >= ue5::ADD_SOFTOBJECTPATH_LIST {
        push_i32(&mut d, 0); // soft_object_paths_count
        push_i32(&mut d, 0); // soft_object_paths_offset
    }
    if !filter_editor_only && ue4v >= ue4::VER_UE4_ADDED_PACKAGE_SUMMARY_LOCALIZATION_ID {
        push_fstring(&mut d, ""); // localization_id
    }
    if ue4v >= ue4::VER_UE4_SERIALIZE_TEXT_IN_PACKAGES {
        push_i32(&mut d, 0); // gatherable_text_data_count
        push_i32(&mut d, 0); // gatherable_text_data_offset
    }
    at.export_count = d.len();
    push_i32(&mut d, 0);
    at.export_offset = d.len();
    push_i32(&mut d, 0);
    at.import_count = d.len();
    push_i32(&mut d, 0);
    at.import_offset = d.len();
    push_i32(&mut d, 0);
    if ue5v >= ue5::VERSE_CELLS {
        for _ in 0..4 {
            push_i32(&mut d, 0); // cell export/import count and offset
        }
    }
    if ue5v >= ue5::METADATA_SERIALIZATION_OFFSET {
        push_i32(&mut d, 0); // metadata_offset
    }
    push_i32(&mut d, 0); // depends_offset
    if ue4v >= ue4::VER_UE4_ADD_STRING_ASSET_REFERENCES_MAP {
        at.soft_count = d.len();
        push_i32(&mut d, 0);
        at.soft_offset = d.len();
        push_i32(&mut d, 0);
    }
    if ue4v >= ue4::VER_UE4_ADDED_SEARCHABLE_NAMES {
        push_i32(&mut d, 0); // searchable_names_offset
    }
    push_i32(&mut d, 0); // thumbnail_table_offset
    if ue5v >= ue5::IMPORT_TYPE_HIERARCHIES {
        push_i32(&mut d, 0); // import_type_hierarchies_count
        push_i32(&mut d, 0); // import_type_hierarchies_offset
    }
    if ue5v < ue5::PACKAGE_SAVED_HASH {
        push_guid(&mut d, 0, 0, 0, 0); // legacy_guid
    }
    if !filter_editor_only && ue4v >= ue4::VER_UE4_ADDED_PACKAGE_OWNER {
        push_guid(&mut d, 0, 0, 0, 0); // PersistentGuid
    }
    if !filter_editor_only
        && (ue4::VER_UE4_ADDED_PACKAGE_OWNER..ue4::VER_UE4_NON_OUTER_PACKAGE_IMPORT).contains(&ue4v)
    {
        push_guid(&mut d, 0, 0, 0, 0); // OwnerPersistentGuid
    }
    push_i32(&mut d, 0); // generation_count
    if ue4v >= ue4::VER_UE4_ENGINE_VERSION_OBJECT {
        push_engine_version(&mut d, major, minor);
    } else {
        push_i32(&mut d, 0); // engine changelist
    }
    if ue4v >= ue4::VER_UE4_PACKAGE_SUMMARY_HAS_COMPATIBLE_ENGINE_VERSION {
        push_engine_version(&mut d, major, minor);
    }
    push_u32(&mut d, 0); // compression_flags
    push_i32(&mut d, spec.compressed_chunks);
    push_u32(&mut d, 0); // package_source
    push_i32(&mut d, 0); // additional_packages_to_cook count
    if legacy > -7 {
        push_i32(&mut d, 0); // num_texture_allocations
    }
    push_i32(&mut d, 0); // asset_registry_data_offset
    push_i64(&mut d, 0); // bulk_data_start_offset
    if ue4v >= ue4::VER_UE4_WORLD_LEVEL_INFO {
        push_i32(&mut d, 0); // world_tile_info_data_offset
    }
    if ue4v >= ue4::VER_UE4_CHANGED_CHUNKID_TO_BE_AN_ARRAY_OF_CHUNKIDS {
        push_i32(&mut d, 0); // chunk id count
    } else if ue4v >= ue4::VER_UE4_ADDED_CHUNKID_TO_ASSETDATA_AND_UPACKAGE {
        push_i32(&mut d, 0); // chunk id
    }
    if ue4v >= ue4::VER_UE4_PRELOAD_DEPENDENCIES_IN_COOKED_EXPORTS {
        push_i32(&mut d, 0); // preload_dependency_count
        push_i32(&mut d, 0); // preload_dependency_offset
    }
    if ue5v >= ue5::NAMES_REFERENCED_FROM_EXPORT_DATA {
        push_i32(&mut d, 0); // names_referenced_from_export_data_count
    }
    if ue5v >= ue5::PAYLOAD_TOC {
        push_i64(&mut d, 0); // payload_toc_offset
    }
    if ue5v >= ue5::DATA_RESOURCES {
        push_i32(&mut d, 0); // data_resource_offset
    }
    (d, at)
}

fn push_engine_version(d: &mut Vec<u8>, major: u16, minor: u16) {
    push_u16(d, major);
    push_u16(d, minor);
    push_u16(d, 0); // patch
    push_u32(d, 0); // changelist
    push_fstring(d, ""); // branch
}

// Minimal versioned UE5 package header (legacy=-8, ue4=522,
// FilterEditorOnly set to skip editor-only fields, all tables empty).
pub fn build_minimal_package() -> Vec<u8> {
    build_minimal_package_with_version(1018, 5, 7)
}

/// Build a minimal package for a specific UE5 file version and engine version.
/// `file_version_ue5` controls which summary fields are included; for 1017
/// (UE5.6) the ImportTypeHierarchies fields are omitted.
// Builds a minimal but *valid* versioned package summary for any supported
// FileVersionUE5. Every version-gated field is written only when the parser reads
// it for that version (mirroring PackageFileSummary::parse), so the bytes line up
// for UE5.0 (1000) through UE5.8 (1018) alike. ue4v is always 522 and
// FilterEditorOnly is set, which keeps the editor-only/localization fields absent.
pub fn build_minimal_package_with_version(
    file_version_ue5: i32,
    major: u16,
    minor: u16,
) -> Vec<u8> {
    build_minimal_package_header(file_version_ue5, major, minor, -8, true)
}

/// Unfiltered editor summary (localization id + PersistentGuid) for a given
/// FileVersionUE5. UE5.6+ editor packages write LegacyFileVersion -9.
pub fn build_minimal_editor_package_with_version(
    file_version_ue5: i32,
    major: u16,
    minor: u16,
) -> Vec<u8> {
    let legacy = if file_version_ue5 >= crate::version::ue5::PACKAGE_SAVED_HASH {
        -9
    } else {
        -8
    };
    build_minimal_package_header(file_version_ue5, major, minor, legacy, false)
}

/// Minimal package whose `CompressedChunks` count is `chunk_count`, so callers can
/// exercise the sign classification without hunting for the field's offset.
pub fn build_minimal_package_with_compressed_chunks(chunk_count: i32) -> Vec<u8> {
    let mut spec = SummarySpec::ue5(1018, (5, 7), -8);
    spec.compressed_chunks = chunk_count;
    write_summary(&spec).0
}

fn build_minimal_package_header(
    file_version_ue5: i32,
    major: u16,
    minor: u16,
    legacy_file_version: i32,
    filter_editor_only: bool,
) -> Vec<u8> {
    let mut spec = SummarySpec::ue5(file_version_ue5, (major, minor), legacy_file_version);
    if !filter_editor_only {
        spec.package_flags = 0;
    }
    write_summary(&spec).0
}

/// One import row for [`PackageBuilder`], by name-table index.
pub struct ImportSpec {
    pub class_package: usize,
    pub class_name: usize,
    pub outer_index: i32,
    pub object_name: usize,
}

/// One export for [`PackageBuilder`]: its identity and the payload bytes that
/// become its serial window. `script_range` is the tagged-property range
/// relative to the payload, which is also how UE writes
/// `ScriptSerializationStart/EndOffset`: `FLinkerSave` records absolute `Tell()`
/// positions and `SavePackage2.cpp` subtracts `SerialOffset` before the export
/// table is written.
pub struct ExportSpec {
    pub class_index: i32,
    pub outer_index: i32,
    pub object_name: usize,
    pub payload: Vec<u8>,
    pub script_range: Option<(u64, u64)>,
}

/// Builds a complete package — summary, name table, import table, soft package
/// references, export table and export payloads — for a UE5-format or a
/// UE4-format package, so a test can go through `PackageView::parse` and
/// exercise the header offsets, table readers and export windows together
/// instead of hand-assembling a `Package`.
///
/// The summary comes from [`write_summary`] and the table rows are written under
/// the same gates `NameMap::parse`, `ObjectImport::parse_table` and
/// `ObjectExport::parse_table` read them under. `FilterEditorOnly` is set by
/// default and the engine version is `major.minor`. `TotalHeaderSize` stays zero
/// unless [`PackageBuilder::build_declaring_header_size`] is used.
pub struct PackageBuilder {
    pub legacy_file_version: i32,
    pub file_version_ue4: i32,
    pub file_version_ue5: i32,
    pub package_flags: u32,
    pub package_name: String,
    pub engine: (u16, u16),
    pub names: Vec<String>,
    pub imports: Vec<ImportSpec>,
    pub exports: Vec<ExportSpec>,
    /// Custom versions the summary records, in the entry layout
    /// `legacy_file_version` selects.
    pub custom_versions: Vec<(crate::reader::Guid, i32)>,
    /// Package names the soft package reference table lists: FNames appended to
    /// the name table from `VER_UE4_ADDED_SOFT_OBJECT_PATH`, FStrings before it.
    pub soft_package_references: Vec<String>,
}

impl PackageBuilder {
    pub fn new(file_version_ue5: i32, engine: (u16, u16)) -> Self {
        Self {
            legacy_file_version: -8,
            file_version_ue4: 522,
            file_version_ue5,
            ..Self::empty(engine)
        }
    }

    pub fn new_ue4(legacy_file_version: i32, file_version_ue4: i32, engine: (u16, u16)) -> Self {
        Self {
            legacy_file_version,
            file_version_ue4,
            file_version_ue5: 0,
            ..Self::empty(engine)
        }
    }

    fn empty(engine: (u16, u16)) -> Self {
        Self {
            legacy_file_version: 0,
            file_version_ue4: 0,
            file_version_ue5: 0,
            package_flags: PKG_FILTER_EDITOR_ONLY,
            package_name: "TestPkg".to_string(),
            engine,
            names: Vec::new(),
            imports: Vec::new(),
            exports: Vec::new(),
            custom_versions: Vec::new(),
            soft_package_references: Vec::new(),
        }
    }

    pub fn name(&mut self, name: &str) -> usize {
        if let Some(index) = self.names.iter().position(|existing| existing == name) {
            return index;
        }
        self.names.push(name.to_string());
        self.names.len() - 1
    }

    /// Adds a `/Script/<module>` package import and a class import under it,
    /// returning the class's `FPackageIndex` (negative).
    pub fn script_class(&mut self, module: &str, class: &str) -> i32 {
        let package_name = self.name("Package");
        let class_name = self.name("Class");
        let core = self.name("/Script/CoreUObject");
        let module_name = self.name(module);
        let class_object = self.name(class);
        self.imports.push(ImportSpec {
            class_package: core,
            class_name: package_name,
            outer_index: 0,
            object_name: module_name,
        });
        let package_index = -(self.imports.len() as i32);
        self.imports.push(ImportSpec {
            class_package: core,
            class_name,
            outer_index: package_index,
            object_name: class_object,
        });
        -(self.imports.len() as i32)
    }

    pub fn build(&self) -> Vec<u8> {
        self.assemble(false, false)
    }

    /// Like [`PackageBuilder::build`], with `TotalHeaderSize` set to where the
    /// export data starts, as UE writes it.
    pub fn build_declaring_header_size(&self) -> Vec<u8> {
        self.assemble(true, false)
    }

    pub fn build_with_offset_table(&self) -> Vec<u8> {
        assert_eq!(self.legacy_file_version, -9);
        self.assemble(true, true)
    }

    fn assemble(&self, declare_header_size: bool, with_offset_table: bool) -> Vec<u8> {
        use crate::version::{ue4, ue5};
        let ue4v = self.file_version_ue4;
        let ue5v = self.file_version_ue5;
        let filter_editor_only = self.package_flags & PKG_FILTER_EDITOR_ONLY != 0;
        let mut spec = SummarySpec::ue4(self.legacy_file_version, ue4v, self.engine);
        spec.file_version_ue5 = ue5v;
        spec.package_flags = self.package_flags;
        spec.package_name = self.package_name.clone();
        spec.custom_versions = self.custom_versions.clone();
        let (mut d, at) = write_summary(&spec);
        if with_offset_table {
            // UE5.9 PackOffsetTableOffset and FPackageOffsetTableBuilder::WritePrimary.
            // A header with no rows has size 16 and no overflow table.
            let position = d.len().next_multiple_of(4);
            d.resize(position, 0);
            d.extend_from_slice(b"SPOT\x01\x10\x00\x00");
            push_u32(&mut d, 0);
            push_u32(&mut d, 16);
            let packed = 0x8000_0000u32 | ((position as u32) << 8) | 0xf7;
            d[4..8].copy_from_slice(&packed.to_le_bytes());
        }

        let soft_as_names = ue4v >= ue4::VER_UE4_ADDED_SOFT_OBJECT_PATH;
        let mut all_names = self.names.clone();
        let soft_name_base = all_names.len();
        if soft_as_names {
            all_names.extend(self.soft_package_references.iter().cloned());
        }
        let has_package_name = ue4v >= ue4::VER_UE4_NON_OUTER_PACKAGE_IMPORT
            && (!filter_editor_only || self.engine >= (5, 8));
        let none_name = if has_package_name && !filter_editor_only && !self.imports.is_empty() {
            all_names
                .iter()
                .position(|name| name == "None")
                .unwrap_or_else(|| {
                    all_names.push("None".to_string());
                    all_names.len() - 1
                })
        } else {
            0
        };

        let has_hashes = ue4v >= ue4::VER_UE4_NAME_HASHES_SERIALIZED;
        let name_offset = d.len();
        for name in &all_names {
            push_fstring(&mut d, name);
            if has_hashes {
                push_u32(&mut d, 0);
            }
        }

        let import_offset = d.len();
        for import in &self.imports {
            push_raw_name(&mut d, import.class_package as i32);
            push_raw_name(&mut d, import.class_name as i32);
            push_i32(&mut d, import.outer_index);
            push_raw_name(&mut d, import.object_name as i32);
            if has_package_name {
                let package = if filter_editor_only {
                    import.object_name
                } else {
                    none_name
                };
                push_raw_name(&mut d, package as i32);
            }
            if ue5v >= ue5::OPTIONAL_RESOURCES {
                push_i32(&mut d, 0); // bImportOptional
            }
        }

        let soft_offset = d.len();
        for (index, reference) in self.soft_package_references.iter().enumerate() {
            if soft_as_names {
                push_raw_name(&mut d, (soft_name_base + index) as i32);
            } else {
                push_fstring(&mut d, reference);
            }
        }

        let export_offset = d.len();
        let row_len = crate::object::ObjectExport::entry_bytes(ue4v, ue5v);
        let payload_base = export_offset + self.exports.len() * row_len as usize;
        let mut payload_cursor = payload_base as u64;
        for export in &self.exports {
            let serial_offset = payload_cursor;
            payload_cursor += export.payload.len() as u64;
            push_i32(&mut d, export.class_index);
            push_i32(&mut d, 0); // super
            if ue4v >= ue4::VER_UE4_TemplateIndex_IN_COOKED_EXPORTS {
                push_i32(&mut d, 0); // template
            }
            push_i32(&mut d, export.outer_index);
            push_raw_name(&mut d, export.object_name as i32);
            push_u32(&mut d, 0); // object flags
            if ue4v >= ue4::VER_UE4_64BIT_EXPORTMAP_SERIALSIZES {
                push_i64(&mut d, export.payload.len() as i64);
                push_i64(&mut d, serial_offset as i64);
            } else {
                push_i32(&mut d, export.payload.len() as i32);
                push_i32(&mut d, serial_offset as i32);
            }
            push_i32(&mut d, 0); // forced export
            push_i32(&mut d, 0); // not for client
            push_i32(&mut d, 0); // not for server
            if ue5v < ue5::REMOVE_OBJECT_EXPORT_PACKAGE_GUID {
                push_guid(&mut d, 0, 0, 0, 0);
            }
            if ue5v >= ue5::TRACK_OBJECT_EXPORT_IS_INHERITED {
                push_i32(&mut d, 0);
            }
            push_u32(&mut d, 0); // package flags
            if ue4v >= ue4::VER_UE4_LOAD_FOR_EDITOR_GAME {
                push_i32(&mut d, 0); // not always loaded for editor game
            }
            if ue4v >= ue4::VER_UE4_COOKED_ASSETS_IN_EDITOR_SUPPORT {
                push_i32(&mut d, 0); // is asset
            }
            if ue5v >= ue5::OPTIONAL_RESOURCES {
                push_i32(&mut d, 0); // generate public hash
            }
            if ue4v >= ue4::VER_UE4_PRELOAD_DEPENDENCIES_IN_COOKED_EXPORTS {
                for _ in 0..5 {
                    push_i32(&mut d, 0); // preload dependency fields
                }
            }
            if ue5v >= ue5::SCRIPT_SERIALIZATION_OFFSET {
                let (start, end) = export.script_range.unwrap_or((0, 0));
                push_i64(&mut d, start as i64);
                push_i64(&mut d, end as i64);
            }
        }
        assert_eq!(
            d.len(),
            payload_base,
            "export row width drifted from the parser"
        );
        for export in &self.exports {
            d.extend_from_slice(&export.payload);
        }

        put_i32(&mut d, at.name_count, all_names.len() as i32);
        put_i32(&mut d, at.name_offset, name_offset as i32);
        put_i32(&mut d, at.export_count, self.exports.len() as i32);
        put_i32(&mut d, at.export_offset, export_offset as i32);
        put_i32(&mut d, at.import_count, self.imports.len() as i32);
        put_i32(&mut d, at.import_offset, import_offset as i32);
        if at.soft_count != 0 {
            put_i32(
                &mut d,
                at.soft_count,
                self.soft_package_references.len() as i32,
            );
            put_i32(&mut d, at.soft_offset, soft_offset as i32);
        } else {
            assert!(
                self.soft_package_references.is_empty(),
                "this version serializes no soft package reference table"
            );
        }
        if declare_header_size {
            put_i32(&mut d, at.total_header_size, payload_base as i32);
        }
        d
    }
}

/// An import-table row with `class_package` left as name 0; `outer_index` is a
/// `FPackageIndex` (negative for another import).
pub fn test_import(
    class_name: i32,
    object_name: i32,
    outer_index: i32,
    class_package: i32,
) -> crate::object::ObjectImport {
    crate::object::ObjectImport {
        class_package: RawName {
            index: class_package,
            number: 0,
        },
        class_name: RawName {
            index: class_name,
            number: 0,
        },
        outer_index: PackageIndex(outer_index),
        object_name: RawName {
            index: object_name,
            number: 0,
        },
        package_name: None,
    }
}

pub fn test_export(
    object_name: i32,
    serial_size: i64,
    script_start: i64,
    script_end: i64,
) -> ObjectExport {
    ObjectExport {
        class_index: PackageIndex(0),
        super_index: PackageIndex(0),
        template_index: PackageIndex(0),
        outer_index: PackageIndex(0),
        object_name: RawName {
            index: object_name,
            number: 0,
        },
        object_flags: 0,
        serial_size,
        serial_offset: 0,
        is_asset: false,
        script_serialization_start_offset: script_start,
        script_serialization_end_offset: script_end,
    }
}

pub fn push_f32(v: &mut Vec<u8>, x: f32) {
    v.extend_from_slice(&x.to_le_bytes());
}
pub fn push_f64(v: &mut Vec<u8>, x: f64) {
    v.extend_from_slice(&x.to_le_bytes());
}
pub fn push_mesh_to_mesh_vert_data(v: &mut Vec<u8>, weight: f32) {
    for x in 0..12 {
        push_f32(v, x as f32);
    }
    for x in 0..4 {
        push_u16(v, x as u16);
    }
    push_f32(v, weight);
    push_u32(v, 0);
}

// Wrap pre-built `value` bytes as a single StructProperty named index 0 with a
// struct type name at `struct_idx`, then a trailing None (index `none_idx`).
pub fn build_struct_property(struct_idx: i32, none_idx: i32, value: &[u8]) -> Vec<u8> {
    let mut d = Vec::new();
    push_raw_name(&mut d, 0); // property name
    push_raw_name(&mut d, 1); // "StructProperty"
    push_i32(&mut d, 1); // one type parameter
    push_raw_name(&mut d, struct_idx); // struct name
    push_i32(&mut d, 0);
    push_i32(&mut d, value.len() as i32);
    d.push(0x08); // HasBinaryOrNativeSerialize
    d.extend_from_slice(value);
    push_raw_name(&mut d, none_idx); // None
    d
}

pub fn push_legacy_tag_header(v: &mut Vec<u8>, name_idx: i32, type_idx: i32, size: i32) {
    push_raw_name(v, name_idx);
    push_raw_name(v, type_idx);
    push_i32(v, size);
    push_i32(v, 0); // ArrayIndex
}

// Legacy (pre-`PROPERTY_TAG_COMPLETE_TYPE_NAME`) tag tail. FPropertyTag stores
// `HasPropertyGuid` as uint8 (PropertyTag.h). The PropertyTagExtensions byte is
// appended only when `file_version_ue5 >= 1011`.
pub fn push_legacy_tag_tail(v: &mut Vec<u8>, file_version_ue5: i32) {
    v.push(0); // HasPropertyGuid = false (uint8)
    if file_version_ue5 >= crate::version::ue5::PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION
    {
        v.push(0); // PropertyTagExtensions = NoExtension
    }
}

pub fn push_legacy_tag_tail_with_guid(v: &mut Vec<u8>, file_version_ue5: i32) {
    v.push(1); // HasPropertyGuid = true (uint8)
    push_guid(v, 1, 2, 3, 4);
    if file_version_ue5 >= crate::version::ue5::PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION
    {
        v.push(0); // PropertyTagExtensions = NoExtension
    }
}

/// A legacy-layout `FEdGraphPinType` with the given category name and no
/// sub-category, object, container, or member reference.
pub fn push_minimal_pin_type(data: &mut Vec<u8>, category: i32, none: i32) {
    push_raw_name(data, category);
    push_raw_name(data, none);
    push_i32(data, 0);
    data.push(0);
    push_i32(data, 0);
    push_i32(data, 0);
    push_i32(data, 0);
    push_raw_name(data, none);
    push_guid(data, 0, 0, 0, 0);
    push_i32(data, 0);
}

pub fn push_guid(v: &mut Vec<u8>, a: u32, b: u32, c: u32, d: u32) {
    push_u32(v, a);
    push_u32(v, b);
    push_u32(v, c);
    push_u32(v, d);
}

// Empty FText: flags + history type -1 (None) + no culture-invariant string.
pub fn push_empty_ftext(v: &mut Vec<u8>) {
    push_u32(v, 0);
    v.push(0xFF);
    push_i32(v, 0);
}

/// A policy for a package that carries the editor custom version at its newest
/// value, as every real editor package does; the rest are missing (-1).
pub fn modern_policy() -> crate::version::SerializationPolicy {
    crate::version::SerializationPolicy {
        editor_version: crate::version::FEditorObjectVersion::LatestVersion,
        ..Default::default()
    }
}

/// The custom versions every real editor package records for the editor and
/// framework streams, at their newest values.
pub fn modern_custom_versions() -> Vec<crate::summary::CustomVersion> {
    use crate::version::{FEditorObjectVersion, FFrameworkObjectVersion};
    vec![
        crate::summary::CustomVersion {
            key: FEditorObjectVersion::GUID,
            version: FEditorObjectVersion::LatestVersion,
        },
        crate::summary::CustomVersion {
            key: FFrameworkObjectVersion::GUID,
            version: FFrameworkObjectVersion::LatestVersion,
        },
    ]
}
