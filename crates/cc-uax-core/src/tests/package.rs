use super::common::*;
use crate::analysis::analyze_package;
use crate::name::NameMap;
use crate::object::ObjectExport;
use crate::reader::Reader;
use crate::{
    AnalysisDiagnostic, AnalysisStatus, AssetView, CapabilityKind, DiagnosticSeverity,
    KnownOpaqueKind, Package, PackageRejection, PackageView, PropertyDecodeStatus,
};

fn indexed_package_for_validation(engine: (u16, u16)) -> Vec<u8> {
    let mut builder = PackageBuilder::new(crate::version::ue5::AUTOMATIC_VERSION, engine);
    let class_index = builder.script_class("/Script/Engine", "Actor");
    let object_name = builder.name("Actor_0");
    builder.exports.push(ExportSpec {
        class_index,
        outer_index: 0,
        object_name,
        payload: Vec::new(),
        script_range: None,
    });
    builder.build()
}

fn assert_malformed_table(bytes: &[u8], expected: &str) {
    let error = PackageView::parse(bytes)
        .err()
        .expect("invalid table accepted");
    assert_eq!(error.rejection(), PackageRejection::Malformed);
    assert!(error.to_string().contains(expected), "{error}");
}

#[test]
fn package_tables_reject_invalid_names_and_negative_suffixes() {
    for engine in [(5, 7), (5, 8)] {
        let valid = indexed_package_for_validation(engine);
        let parsed = Package::parse(&valid).unwrap();
        let import = parsed.summary.import_offset as usize;
        let export = parsed.summary.export_offset as usize;
        let mut name_fields = vec![import, import + 8, import + 20, export + 16];
        if engine >= (5, 8) {
            name_fields.push(import + 28);
        }
        for offset in name_fields {
            for index in [-1, parsed.summary.name_count, i32::MAX] {
                let mut bytes = valid.clone();
                put_i32(&mut bytes, offset, index);
                assert_malformed_table(&bytes, "invalid FName");
            }
            let mut bytes = valid.clone();
            put_i32(&mut bytes, offset + 4, -1);
            assert_malformed_table(&bytes, "invalid FName");
        }
        let analysis = PackageView::parse(&valid).unwrap().analyze(AssetView::Full);
        assert_eq!(analysis.status, AnalysisStatus::Complete);
    }
}

#[test]
fn package_tables_reject_out_of_range_object_indices() {
    let valid = indexed_package_for_validation((5, 7));
    let parsed = Package::parse(&valid).unwrap();
    let import = parsed.summary.import_offset as usize;
    let export = parsed.summary.export_offset as usize;
    for offset in [import + 16, export, export + 4, export + 8, export + 12] {
        for index in [i32::MIN, -3, 2, i32::MAX] {
            let mut bytes = valid.clone();
            put_i32(&mut bytes, offset, index);
            assert_malformed_table(&bytes, "invalid package index");
        }
    }
    for index in [-2, -1, 0, 1] {
        let mut bytes = valid.clone();
        put_i32(&mut bytes, export, index);
        assert!(PackageView::parse(&bytes).is_ok(), "index {index}");
    }
}

#[test]
fn package_tables_reject_outer_cycles_across_imports_and_exports() {
    let valid = indexed_package_for_validation((5, 7));
    let parsed = Package::parse(&valid).unwrap();
    let import_outer = parsed.summary.import_offset as usize + 16;
    let export_outer = parsed.summary.export_offset as usize + 12;
    for changes in [
        vec![(import_outer, -1)],
        vec![(export_outer, 1)],
        vec![(import_outer, -2)],
        vec![(import_outer, 1), (export_outer, -1)],
    ] {
        let mut bytes = valid.clone();
        for (offset, index) in changes {
            put_i32(&mut bytes, offset, index);
        }
        assert_malformed_table(&bytes, "OuterIndex forms a cycle");
    }
    let mut bytes = valid;
    put_i32(&mut bytes, export_outer, -2);
    assert!(PackageView::parse(&bytes).is_ok());
}

fn diagnostic_with_code<'a>(
    diagnostics: &'a [AnalysisDiagnostic],
    code: &str,
) -> &'a AnalysisDiagnostic {
    diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == code)
        .unwrap_or_else(|| panic!("missing diagnostic code {code}: {diagnostics:#?}"))
}

#[test]
fn ue5_format_rejects_the_ue4_half_below_the_floor_before_reading_the_layout() {
    use crate::version::{ue4, ue5};
    let oldest = ue4::VER_UE4_OLDEST_LOADABLE_PACKAGE;
    for (legacy, version) in [(-8, ue5::DATA_RESOURCES), (-9, ue5::AUTOMATIC_VERSION)] {
        let short = version_only_header(legacy, oldest - 1, version, 0);
        let error = PackageView::parse(&short).err().unwrap();
        assert!(error.is_out_of_scope(), "{error}");
        assert!(error.to_string().contains("FileVersionUE4"));
        let current = version_only_header(legacy, oldest, version, 0);
        assert_malformed_table(&current, "read");
    }
}

#[test]
fn metadata_and_soft_path_tables_must_fit_before_the_header_boundary() {
    let (mut data, at) = write_summary(&SummarySpec::ue5(
        crate::version::ue5::AUTOMATIC_VERSION,
        (5, 9),
        -9,
    ));
    let table = data.len() as i32;
    put_i32(&mut data, at.metadata_offset, table);
    data.extend([0; 8]); // empty object and root metadata counts
    put_i32(&mut data, at.total_header_size, table + 8);
    assert!(
        Package::parse(&data)
            .unwrap()
            .package_metadata_error
            .is_none()
    );
    put_i32(&mut data, at.total_header_size, table + 7);
    assert!(
        Package::parse(&data)
            .unwrap()
            .package_metadata_error
            .is_some()
    );

    let mut builder = PackageBuilder::new(crate::version::ue5::AUTOMATIC_VERSION, (5, 9));
    builder.name("None");
    let mut data = builder.build();
    let table = data.len() as i32;
    put_i32(&mut data, 76, 1);
    put_i32(&mut data, 80, table);
    push_raw_name(&mut data, 0);
    push_raw_name(&mut data, 0);
    push_fstring(&mut data, "subpath");
    let end = data.len() as i32;
    put_i32(&mut data, 44, end);
    assert_eq!(Package::parse(&data).unwrap().soft_object_paths.len(), 1);
    put_i32(&mut data, 44, end - 1);
    let package = Package::parse(&data).unwrap();
    assert!(package.soft_object_paths.is_empty());
    assert!(package.soft_object_path_error.is_some());
}

#[test]
fn tables_cannot_borrow_bytes_beyond_the_declared_header() {
    let mut builder = PackageBuilder::new(crate::version::ue5::AUTOMATIC_VERSION, (5, 9));
    builder.soft_package_references.push("/Game/Outside".into());
    let valid = builder.build();
    let summary = Package::parse(&valid).unwrap().summary;
    for end in [
        summary.soft_package_references_offset,
        summary.total_header_size - 1,
    ] {
        let mut data = valid.clone();
        put_i32(&mut data, 44, end);
        let view = PackageView::parse(&data).unwrap();
        assert!(view.references().soft.is_empty());
        let report = view.analyze(AssetView::References);
        assert_eq!(report.status, AnalysisStatus::Partial);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "soft_package_reference_table_error")
        );
    }
    for size in [-1, 0, 1, summary.total_header_size + 1] {
        let mut broken = valid.clone();
        put_i32(&mut broken, 44, size);
        assert_malformed_table(&broken, "TotalHeaderSize");
    }
    // The name string fits but its trailing hash straddles the boundary.
    let mut broken = valid;
    put_i32(&mut broken, 44, summary.soft_package_references_offset - 1);
    assert!(PackageView::parse(&broken).is_err());

    let mut data = indexed_package_for_validation((5, 9));
    let summary = Package::parse(&data).unwrap().summary;
    let end = data.len() as i32;
    for cut in [summary.export_offset - 1, end - 1] {
        put_i32(&mut data, 44, cut);
        assert!(PackageView::parse(&data).is_err());
        assert!(crate::package_read_extent(&data, data.len() as u64).is_err());
    }
}

#[test]
fn package_rejects_pre_ue5_version() {
    let mut data = Vec::new();
    push_u32(&mut data, 0x9E2A_83C1);
    push_i32(&mut data, -8);
    push_i32(&mut data, 0);
    push_i32(&mut data, 522);
    push_i32(&mut data, 999);
    push_i32(&mut data, 0);

    let error = Package::parse(&data).err().unwrap().to_string();
    assert!(error.contains("FileVersionUE5=999"));
}

/// A header that stops right after the version fields, so `PackageView::parse`
/// rejects it on the version check rather than on a later table read.
fn version_only_header(legacy: i32, ue4: i32, ue5: i32, licensee: i32) -> Vec<u8> {
    let mut data = Vec::new();
    push_u32(&mut data, 0x9E2A_83C1);
    push_i32(&mut data, legacy);
    push_i32(&mut data, 0);
    push_i32(&mut data, ue4);
    if legacy <= -8 {
        push_i32(&mut data, ue5);
    }
    push_i32(&mut data, licensee);
    data
}

// A package this tool deliberately does not target is `OutOfScope`: callers that
// scan whole projects must be able to record it as `unsupported` evidence instead
// of a scan failure. Bytes that are not a readable package stay `Malformed`.
#[test]
fn out_of_scope_packages_are_classified_apart_from_malformed_ones() {
    let out_of_scope: [(&str, Vec<u8>); 6] = [
        // UE4 package below the oldest loadable FileVersionUE4.
        ("ue4 package too old", version_only_header(-7, 213, 0, 0)),
        // UE4 package above the newest known FileVersionUE4.
        (
            "ue4 package too new",
            version_only_header(-7, crate::version::ue4::VER_UE4_AUTOMATIC_VERSION + 1, 0, 0),
        ),
        // Cooked/unversioned package: every version field is 0.
        ("unversioned", version_only_header(-8, 0, 0, 0)),
        // UE3 package: LegacyFileVersion is not negative.
        ("ue3 package", version_only_header(1, 0, 0, 0)),
        // FileVersionUE5 below the supported floor but non-zero.
        ("below floor", version_only_header(-8, 522, 999, 0)),
        // Above the highest known layout: UE refuses to read a package whose file
        // version is too new, because every later field may have changed.
        (
            "above ceiling",
            version_only_header(-8, 522, crate::version::ue5::AUTOMATIC_VERSION + 1, 0),
        ),
    ];
    for (label, data) in out_of_scope {
        let error = PackageView::parse(&data)
            .err()
            .unwrap_or_else(|| panic!("{label} should be rejected"));
        assert_eq!(
            error.rejection(),
            PackageRejection::OutOfScope,
            "{label} should be out of scope, got: {error}"
        );
        assert!(error.is_out_of_scope(), "{label}");
    }

    // Wrong package magic is not a package at all.
    let mut wrong_magic = Vec::new();
    push_u32(&mut wrong_magic, 0x1234_5678);
    push_i32(&mut wrong_magic, -8);
    let error = PackageView::parse(&wrong_magic)
        .err()
        .expect("wrong magic should be rejected");
    assert_eq!(error.rejection(), PackageRejection::Malformed);
    assert!(!error.is_out_of_scope());

    // A truncated but otherwise in-scope header is malformed, not out of scope:
    // the version fields pass and the name table read runs off the end.
    let mut truncated = build_minimal_package();
    truncated.truncate(40);
    let error = PackageView::parse(&truncated)
        .err()
        .expect("truncated package should be rejected");
    assert_eq!(
        error.rejection(),
        PackageRejection::Malformed,
        "truncated package should be malformed, got: {error}"
    );
}

#[test]
fn ue59_normalizes_legacy_versions_before_applying_version_and_layout_gates() {
    use crate::version::{ue4, ue5};

    let mut builder = PackageBuilder::new(ue5::AUTOMATIC_VERSION, (5, 9));
    builder.legacy_file_version = -9;
    for raw in [-9, 0xf7] {
        let mut bytes = builder.build();
        put_i32(&mut bytes, 4, raw);
        let package = Package::parse(&bytes).unwrap();
        assert_eq!(package.summary.legacy_file_version, -9);
        assert_eq!(package.summary.engine_version.minor, 9);
    }

    for (raw, version, message) in [
        (-10, ue5::AUTOMATIC_VERSION, "LegacyFileVersion=-10"),
        (
            0x8001_00f6u32 as i32,
            ue5::AUTOMATIC_VERSION,
            "LegacyFileVersion=-10",
        ),
        (
            0x8001_00f7u32 as i32,
            ue5::AUTOMATIC_VERSION + 1,
            "FileVersionUE5=",
        ),
    ] {
        let bytes = version_only_header(raw, ue4::VER_UE4_AUTOMATIC_VERSION, version, 0);
        let error = PackageView::parse(&bytes).err().unwrap();
        assert_eq!(error.rejection(), PackageRejection::OutOfScope);
        assert!(error.to_string().contains(message), "{error}");
    }
}

#[test]
fn ue59_offset_table_at_an_invalid_position_is_malformed() {
    let mut builder = PackageBuilder::new(crate::version::ue5::AUTOMATIC_VERSION, (5, 9));
    builder.legacy_file_version = -9;
    builder.name("Name");
    let mut bytes = builder.build_with_offset_table();
    let packed = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let table_offset = ((packed >> 8) & 0x007f_ffff) as usize;
    let error = PackageView::parse(&bytes[..table_offset]).err().unwrap();
    assert_eq!(error.rejection(), PackageRejection::Malformed);

    // Moving the offset by one breaks alignment; moving it by four skips bytes.
    for wrong in [packed - (4 << 8), packed + (1 << 8), packed + (4 << 8)] {
        bytes[4..8].copy_from_slice(&wrong.to_le_bytes());
        let error = PackageView::parse(&bytes).err().unwrap();
        assert_eq!(error.rejection(), PackageRejection::Malformed);
        assert!(error.to_string().contains("offset table position"));
    }

    // A correctly located table still needs room before the declared header end.
    bytes[4..8].copy_from_slice(&packed.to_le_bytes());
    put_i32(&mut bytes, 44, (table_offset + 15) as i32);
    let error = PackageView::parse(&bytes).err().unwrap();
    assert_eq!(error.rejection(), PackageRejection::Malformed);
    assert!(error.to_string().contains("offset table position"));
}

/// `build_minimal_package` with its package flags replaced.
fn minimal_package_with_flags(flags: u32) -> Vec<u8> {
    let mut data = build_minimal_package();
    let filter_only = 0x8000_0000u32.to_le_bytes();
    let at = data
        .windows(4)
        .position(|window| window == filter_only)
        .expect("the fixture sets PKG_FilterEditorOnly");
    data[at..at + 4].copy_from_slice(&flags.to_le_bytes());
    data
}

// A versioned package can still be cooked, and a cooked package is not an editor
// asset: its exports, properties and tables are laid out for the runtime. The
// flags say so, so it is rejected up front instead of parsed as an editor package.
#[test]
fn cooked_and_unversioned_property_packages_are_out_of_scope() {
    for (label, flags, needle) in [
        ("cooked", 0x8000_0000u32 | 0x0000_0200, "PKG_Cooked"),
        (
            "unversioned properties",
            0x8000_0000 | 0x0000_2000,
            "PKG_UnversionedProperties",
        ),
        ("cooked without filtering", 0x0000_0200, "PKG_Cooked"),
    ] {
        let error = PackageView::parse(&minimal_package_with_flags(flags))
            .err()
            .unwrap_or_else(|| panic!("{label} should be rejected"));
        assert!(error.is_out_of_scope(), "{label}: {error}");
        assert!(error.to_string().contains(needle), "{label}: {error}");
    }
}

#[test]
fn a_package_filtered_for_editor_only_data_alone_still_parses() {
    assert!(PackageView::parse(&minimal_package_with_flags(0x8000_0000)).is_ok());
}

// Big-endian console packages and package-level compression are readable formats
// this tool does not target, so they must not look like corruption either.
#[test]
fn swapped_byte_order_is_out_of_scope() {
    let mut data = Vec::new();
    push_u32(&mut data, 0xC183_2A9E);
    let error = PackageView::parse(&data)
        .err()
        .expect("swapped tag should be rejected");
    assert_eq!(error.rejection(), PackageRejection::OutOfScope);
}

// `CompressedChunks` is a TArray, so a negative count is not an empty list.
// Treating it as empty would read PackageSource and every later summary field
// from the wrong offset, surfacing later as an unrelated malformed-table error.
// A positive count stays out of scope: the payload really is compressed.
#[test]
fn compressed_chunk_counts_are_classified_by_sign() {
    let negative = build_minimal_package_with_compressed_chunks(-1);
    let error = PackageView::parse(&negative)
        .err()
        .expect("negative chunk count should be rejected");
    assert!(
        error.to_string().contains("CompressedChunks count"),
        "unexpected error: {error}"
    );
    assert_eq!(error.rejection(), PackageRejection::Malformed);

    let positive = build_minimal_package_with_compressed_chunks(1);
    let error = PackageView::parse(&positive)
        .err()
        .expect("compressed package should be rejected");
    assert_eq!(error.rejection(), PackageRejection::OutOfScope);
    assert!(error.to_string().contains("package-level compression"));
}

#[test]
fn package_accepts_ue50_file_versions() {
    // FileVersionUE5 1000 is INITIAL_VERSION; 1007 is the last UE5.0 AUTOMATIC value.
    for (fv, major, minor) in [(1000, 5, 0), (1004, 5, 0), (1007, 5, 0)] {
        let data = build_minimal_package_with_version(fv, major, minor);
        let package = Package::parse(&data)
            .unwrap_or_else(|err| panic!("UE5.0 FileVersionUE5 {fv} failed to parse: {err:#}"));
        assert_eq!(package.summary.file_version_ue5, fv);
    }
}

// Every FileVersionUE5 in the supported range must parse, including the ones no
// real corpus asset happens to carry. The reference corpora cover 1004, 1007-1009
// and 1013-1018; without this the summary field order for 1000-1003, 1010-1012 is
// asserted by nothing at all, and 1010 (script offsets), 1011 (tag extensions) and
// 1012 (complete type names) are three of the most consequential gates there are.
#[test]
fn every_supported_file_version_parses() {
    use crate::version::ue5;

    for fv in ue5::INITIAL_VERSION..=ue5::AUTOMATIC_VERSION {
        // Engine version only has to be plausible; the summary layout is gated on
        // FileVersionUE5 except for the import PackageName field, covered elsewhere.
        let filtered = build_minimal_package_with_version(fv, 5, 8);
        let package = Package::parse(&filtered)
            .unwrap_or_else(|err| panic!("FileVersionUE5 {fv} failed to parse: {err:#}"));
        assert_eq!(package.summary.file_version_ue5, fv);

        // Editor packages are not FilterEditorOnly, which adds the localization id
        // and PersistentGuid to the same header.
        let editor = build_minimal_editor_package_with_version(fv, 5, 8);
        let package = Package::parse(&editor).unwrap_or_else(|err| {
            panic!("unfiltered FileVersionUE5 {fv} failed to parse: {err:#}")
        });
        assert_eq!(package.summary.file_version_ue5, fv);
    }
}

// Threshold and threshold-1 for the gates that change the summary layout. A field
// read on the wrong side of one of these shifts every later offset, so each pair
// has to disagree about the header size in the expected direction.
#[test]
fn summary_layout_gates_change_the_header_at_their_threshold() {
    use crate::version::ue5;

    for (threshold, label) in [
        (ue5::NAMES_REFERENCED_FROM_EXPORT_DATA, "names referenced"),
        (ue5::PAYLOAD_TOC, "payload toc"),
        (ue5::DATA_RESOURCES, "data resources"),
        (ue5::ADD_SOFTOBJECTPATH_LIST, "soft object path list"),
        (ue5::METADATA_SERIALIZATION_OFFSET, "metadata offset"),
        (ue5::VERSE_CELLS, "verse cells"),
        (ue5::PACKAGE_SAVED_HASH, "saved hash"),
        (ue5::IMPORT_TYPE_HIERARCHIES, "import type hierarchies"),
    ] {
        let below = build_minimal_package_with_version(threshold - 1, 5, 8);
        let at = build_minimal_package_with_version(threshold, 5, 8);
        assert!(
            at.len() > below.len(),
            "{label} gate at {threshold} did not add header fields"
        );
        for (data, fv) in [(&below, threshold - 1), (&at, threshold)] {
            let package = Package::parse(data)
                .unwrap_or_else(|err| panic!("{label} at {fv} failed to parse: {err:#}"));
            assert_eq!(package.summary.file_version_ue5, fv);
        }
    }
}

#[test]
fn unfiltered_editor_package_parses_localization_and_persistent_guid() {
    for (fv, major, minor, legacy) in [(1008, 5, 1, -8), (1017, 5, 6, -9), (1018, 5, 8, -9)] {
        let data = build_minimal_editor_package_with_version(fv, major, minor);
        let package = Package::parse(&data).unwrap_or_else(|err| {
            panic!("unfiltered FileVersionUE5 {fv} failed to parse: {err:#}")
        });
        assert_eq!(package.summary.file_version_ue5, fv);
        assert_eq!(package.summary.legacy_file_version, legacy);
        assert!(!package.summary.filter_editor_only());
    }
}

#[test]
fn name_map_rejects_negative_count() {
    let data = [];
    let mut reader = Reader::new(&data);

    let error = NameMap::parse(&mut reader, 0, -1, 522)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("name table count out of range"));
}

#[test]
fn package_view_analyzes_the_bound_minimal_package() {
    let data = build_minimal_package();
    let view = PackageView::parse(&data).expect("minimal package should parse");
    let analysis = view.analyze(AssetView::Full);

    assert_eq!(analysis.summary.file_version_ue4, 522);
    assert_eq!(analysis.summary.file_version_ue5, 1018);
    assert_eq!(analysis.summary.package_name, "TestPkg");
    assert_eq!(analysis.summary.export_count, 0);
    assert!(analysis.imports.is_empty());
    assert!(analysis.exports.is_empty());
}

#[test]
fn package_view_parses_ue56_file_version_1017() {
    let data = build_minimal_package_with_version(1017, 5, 6);
    let view = PackageView::parse(&data).expect("UE5.6 package should parse");
    let analysis = view.analyze(AssetView::Full);

    assert_eq!(analysis.summary.file_version_ue5, 1017);
    assert_eq!(analysis.summary.package_name, "TestPkg");
    assert_eq!(analysis.summary.export_count, 0);
    assert!(analysis.imports.is_empty());
    assert!(analysis.exports.is_empty());
}

#[test]
fn minimal_package_parses_across_supported_ue5_versions() {
    // The version-aware summary builder must emit a header the parser accepts for
    // every supported FileVersionUE5, from UE5.0 (1000) through UE5.8 (1018). Each
    // version gates a different set of summary fields, so a layout bug for any one
    // of them surfaces here as a parse failure.
    // 1010 (script offsets) and 1012 (complete tag type name) are the two gates
    // with the most branches behind them, and 1010/1011/1012 have no real-corpus
    // asset, so keep each of them in the matrix explicitly.
    for (fv, major, minor) in [
        (1000, 5, 0),
        (1004, 5, 0),
        (1007, 5, 0),
        (1008, 5, 1),
        (1009, 5, 2),
        (1010, 5, 3),
        (1011, 5, 3),
        (1012, 5, 4),
        (1013, 5, 5),
        (1014, 5, 5),
        (1015, 5, 5),
        (1016, 5, 6),
        (1017, 5, 6),
        (1018, 5, 7),
        (1018, 5, 8),
    ] {
        let data = build_minimal_package_with_version(fv, major, minor);
        let package = Package::parse(&data).unwrap_or_else(|err| {
            panic!("FileVersionUE5 {fv} (UE{major}.{minor}) failed to parse: {err:#}")
        });
        assert_eq!(package.summary.file_version_ue5, fv);
    }
}

// SCRIPT_SERIALIZATION_OFFSET (1010) adds the two int64 tagged-property offsets to
// every export map entry. No corpus asset sits on either side of this gate, and the
// offsets decide the export window shape, so pin the layout at threshold-1 and
// threshold and confirm a stray value is rejected rather than mis-sliced.
#[test]
fn export_map_script_offsets_appear_exactly_at_their_version_gate() {
    use crate::object::ObjectExport;

    let ue4 = crate::version::ue4::VER_UE4_AUTOMATIC_VERSION;
    let gate = crate::version::ue5::SCRIPT_SERIALIZATION_OFFSET;

    let entry = |ue5v: i32, script: Option<(i64, i64)>| {
        // parse_table requires a positive table offset, so pad the front.
        let mut table = vec![0u8; 4];
        let start = table.len();
        push_i32(&mut table, 0); // class_index
        push_i32(&mut table, 0); // super_index
        push_i32(&mut table, 0); // template_index
        push_i32(&mut table, 0); // outer_index
        push_raw_name(&mut table, 0); // object_name
        push_u32(&mut table, 0); // object_flags
        push_i64(&mut table, 64); // serial_size
        push_i64(&mut table, 1024); // serial_offset
        for _ in 0..3 {
            push_i32(&mut table, 0); // forced/not-for-client/not-for-server
        }
        push_i32(&mut table, 0); // bIsInheritedInstance (>= 1006)
        push_u32(&mut table, 0); // package_flags
        push_i32(&mut table, 0); // not_always_loaded_for_editor_game
        push_i32(&mut table, 0); // is_asset
        push_i32(&mut table, 0); // bGeneratePublicHash (>= 1003)
        for _ in 0..5 {
            push_i32(&mut table, 0); // preload dependency counts
        }
        if let Some((script_start, script_end)) = script {
            push_i64(&mut table, script_start);
            push_i64(&mut table, script_end);
        }
        let mut reader = Reader::new(&table);
        let parsed = ObjectExport::parse_table(&mut reader, start as i32, 1, ue4, ue5v);
        (parsed, table.len(), reader.pos())
    };

    // At threshold-1 the offsets are absent and the entry ends without them.
    let (parsed, len, pos) = entry(gate - 1, None);
    let exports = parsed.expect("a pre-gate entry parses without script offsets");
    assert_eq!(exports[0].script_serialization_start_offset, 0);
    assert_eq!(exports[0].script_serialization_end_offset, 0);
    assert_eq!(pos, len as u64, "pre-gate entry must consume exactly");

    // At the threshold both offsets are read, and a non-zero range is preserved so
    // the export window can bracket the tagged-property block.
    let (parsed, len, pos) = entry(gate, Some((8, 40)));
    let exports = parsed.expect("a gated entry parses with script offsets");
    assert_eq!(exports[0].script_serialization_start_offset, 8);
    assert_eq!(exports[0].script_serialization_end_offset, 40);
    assert_eq!(pos, len as u64, "gated entry must consume exactly");

    // A pre-gate byte layout read as if it were gated runs off the end rather than
    // silently reinterpreting neighbouring bytes as offsets.
    let (parsed, _, _) = entry(gate, None);
    assert!(
        parsed.is_err(),
        "reading absent script offsets must fail, not invent a window"
    );
}

// PROPERTY_TAG_COMPLETE_TYPE_NAME (1012) switches FPropertyTag from the legacy
// FName type plus type-specific extras to a TypeName tree with a flag byte. The
// same bytes must decode under exactly one layout, and no corpus asset sits on
// either side of this gate.
#[test]
fn property_tag_layout_switches_exactly_at_its_version_gate() {
    use crate::name::NameMap;
    use crate::pin::PinSerCtx;
    use crate::property::{ParseCtx, parse_properties_report};

    let names = NameMap {
        names: vec![
            "Count".to_string(),       // 0
            "IntProperty".to_string(), // 1
            "None".to_string(),        // 2
        ],
    };
    let gate = crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME;

    // Modern layout: name, TypeName tree (name + param count), size, flags, value.
    let mut modern = Vec::new();
    push_raw_name(&mut modern, 0);
    push_raw_name(&mut modern, 1);
    push_i32(&mut modern, 0); // inner type param count
    push_i32(&mut modern, 4); // size
    modern.push(0); // flags
    push_i32(&mut modern, 7);
    push_raw_name(&mut modern, 2);

    // Legacy layout: name, type FName, size, array index, HasPropertyGuid, then at
    // 1011 the property-extension flags, then the value.
    let mut legacy = Vec::new();
    push_raw_name(&mut legacy, 0);
    push_raw_name(&mut legacy, 1);
    push_i32(&mut legacy, 4); // size
    push_i32(&mut legacy, 0); // array index
    legacy.push(0); // HasPropertyGuid (uint8, not bool32)
    legacy.push(0); // EPropertyTagExtension flags (>= 1011)
    push_i32(&mut legacy, 7);
    push_raw_name(&mut legacy, 2);

    let decode = |bytes: &[u8], file_version_ue5: i32| {
        let ctx = ParseCtx {
            names: &names,
            resolve_object: &|_idx: i32| crate::DecodedValue::Null,
            pins: PinSerCtx::default(),
            soft_object_paths: &[],
            soft_object_paths_unavailable: false,
            serialization: crate::version::SerializationPolicy::default(),
            file_version_ue4: crate::version::ue4::VER_UE4_AUTOMATIC_VERSION,
            file_version_ue5,
            nested_diagnostics: Default::default(),
            nesting_depth: Default::default(),
        };
        let mut reader = Reader::new(bytes);
        let parse = parse_properties_report(&mut reader, &ctx, bytes.len() as u64, "/properties");
        (parse, reader.pos())
    };

    for (label, bytes, version) in [
        ("modern at the gate", &modern, gate),
        ("legacy below the gate", &legacy, gate - 1),
    ] {
        let (parse, pos) = decode(bytes, version);
        assert_eq!(parse.entries.len(), 1, "{label}: {:#?}", parse.entries);
        assert_eq!(parse.entries[0].name, "Count", "{label}");
        assert_eq!(parse.entries[0].value.as_i64(), Some(7), "{label}");
        assert!(
            parse.diagnostics.is_empty(),
            "{label}: {:#?}",
            parse.diagnostics
        );
        assert_eq!(pos, bytes.len() as u64, "{label} must consume exactly");
    }

    // Each layout read under the other version must not silently produce a clean
    // decode: the tag fields do not line up.
    for (label, bytes, version) in [
        ("legacy bytes at the gate", &legacy, gate),
        ("modern bytes below the gate", &modern, gate - 1),
    ] {
        let (parse, _) = decode(bytes, version);
        let clean = parse.entries.len() == 1
            && parse.entries[0].name == "Count"
            && parse.entries[0].value.as_i64() == Some(7)
            && parse.diagnostics.is_empty();
        assert!(
            !clean,
            "{label} must not decode cleanly: {:#?}",
            parse.entries
        );
    }
}

#[test]
fn filtered_import_object_name_sentinel_is_not_a_package_dependency() {
    for minor in [8, 9] {
        let mut builder = PackageBuilder::new(crate::version::ue5::AUTOMATIC_VERSION, (5, minor));
        builder.name("None");
        builder.script_class("/Script/Engine", "Actor");
        let external = builder.name("/Game/External");
        let mut bytes = builder.build();
        let package = Package::parse(&bytes).unwrap();
        let second_package_field = package.summary.import_offset as usize + 40 + 28;
        put_i32(
            &mut bytes,
            second_package_field,
            package.imports[1].object_name.index,
        );
        let report = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
        assert_eq!(report.imports[1].package_name, None);
        assert_eq!(report.references.scripts, ["/Script/Engine"]);
        assert!(report.references.assets.is_empty());

        put_i32(&mut bytes, second_package_field, external as i32);
        let report = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
        assert_eq!(
            report.imports[1].package_name.as_deref(),
            Some("/Game/External")
        );
        assert_eq!(report.references.assets, ["/Game/External"]);
    }
}

#[test]
fn import_package_name_gate_follows_engine_version_for_filtered_packages() {
    // UE5.6/5.7 omit FObjectImport::PackageName for FilterEditorOnly packages, but UE5.8
    // always writes it, and both share FileVersionUE5 = 1018. The engine version is the
    // only signal separating the layouts, so a 5.8 filtered package must read PackageName
    // while a 5.7 filtered package must not.
    use crate::object::ObjectImport;
    use crate::summary::EngineVersion;

    let ue4 = crate::version::ue4::VER_UE4_AUTOMATIC_VERSION;
    let ue5 = crate::version::ue5::IMPORT_TYPE_HIERARCHIES; // 1018

    let entry = |with_package_name: bool| {
        // parse_table requires a positive table offset, so pad the front and point at it.
        let mut table = vec![0u8; 4];
        let start = table.len();
        push_raw_name(&mut table, 0); // class_package
        push_raw_name(&mut table, 1); // class_name
        push_i32(&mut table, 0); // outer_index
        push_raw_name(&mut table, 2); // object_name
        if with_package_name {
            push_raw_name(&mut table, 3); // package_name
        }
        push_i32(&mut table, 0); // is_optional (bool32, OPTIONAL_RESOURCES)
        (table, start as i32)
    };

    // UE5.8 filtered package: bytes carry PackageName, and it must be read.
    let (table, offset) = entry(true);
    let mut r = Reader::new(&table);
    let engine_58 = EngineVersion {
        major: 5,
        minor: 8,
        ..Default::default()
    };
    let imports = ObjectImport::parse_table(&mut r, offset, 1, ue4, ue5, true, &engine_58)
        .expect("5.8 filtered import table parses");
    assert_eq!(imports[0].package_name.as_ref().map(|n| n.index), Some(3));
    assert_eq!(
        r.pos(),
        table.len() as u64,
        "5.8 entry must consume PackageName"
    );

    // UE5.7 filtered package: bytes omit PackageName, and none is read.
    let (table, offset) = entry(false);
    let mut r = Reader::new(&table);
    let engine_57 = EngineVersion {
        major: 5,
        minor: 7,
        ..Default::default()
    };
    let imports = ObjectImport::parse_table(&mut r, offset, 1, ue4, ue5, true, &engine_57)
        .expect("5.7 filtered import table parses");
    assert!(imports[0].package_name.is_none());
    assert_eq!(
        r.pos(),
        table.len() as u64,
        "5.7 entry must not read PackageName"
    );
}

#[test]
fn soft_object_path_table_error_is_structured() {
    let mut data = build_minimal_package();
    put_i32(&mut data, 76, 1);
    put_i32(&mut data, 80, 999_999);

    let package = Package::parse(&data).unwrap();
    assert!(
        package
            .soft_object_path_error
            .as_deref()
            .unwrap()
            .contains("soft object path table seek failed")
    );

    let analysis = analyze_package(&package, &data, AssetView::References);
    let diagnostic = diagnostic_with_code(&analysis.diagnostics, "soft_object_path_table_error");
    assert_eq!(diagnostic.severity, DiagnosticSeverity::Warning);
    assert_eq!(diagnostic.path, "/summary/soft_object_paths");
    assert!(
        diagnostic
            .message
            .contains("soft object path table seek failed")
    );
}

// Every header table rejects a declared count that cannot fit in the remaining
// file before allocating for it. The soft-object-path table is no exception: a
// package must not be able to make the parser reserve for a count it cannot back.
#[test]
fn soft_object_path_count_beyond_the_file_is_rejected_before_reading() {
    // A FileVersionUE5 = 1018 entry is two FNames plus an FString length: 20 bytes.
    const ENTRY_BYTES: usize = 20;
    let mut builder = PackageBuilder::new(crate::version::ue5::AUTOMATIC_VERSION, (5, 7));
    builder.name("None"); // zero-filled entries must still reference a real FName
    let base = builder.build();
    // Point the table at the very end of the file so `remaining` is a known value.
    let table_offset = base.len();

    for (label, count, extra_bytes, should_fail) in [
        (
            "count needs one byte more than the file has",
            2,
            ENTRY_BYTES * 2 - 1,
            true,
        ),
        ("count fits exactly", 2, ENTRY_BYTES * 2, false),
    ] {
        let mut data = base.clone();
        data.resize(table_offset + extra_bytes, 0);
        put_i32(&mut data, 44, (table_offset + extra_bytes) as i32);
        put_i32(&mut data, 76, count);
        put_i32(&mut data, 80, table_offset as i32);

        let package = Package::parse(&data).unwrap();
        let error = package.soft_object_path_error.as_deref();
        if should_fail {
            let error = error.unwrap_or_else(|| panic!("{label}: expected a structured error"));
            assert!(
                error.contains("soft object path table count out of range"),
                "{label}: {error}"
            );
            assert!(
                package.soft_object_paths.is_empty(),
                "{label}: nothing should be decoded"
            );
        } else {
            assert!(error.is_none(), "{label}: {error:?}");
            assert_eq!(package.soft_object_paths.len(), count as usize, "{label}");
        }
    }
}

#[test]
fn invalid_soft_object_names_do_not_resolve_through_placeholders() {
    let mut builder = PackageBuilder::new(crate::version::ue5::AUTOMATIC_VERSION, (5, 7));
    builder.name("/Game/Target");
    builder.name("Target");
    let mut data = builder.build();
    let table = data.len();
    put_i32(&mut data, 76, 1);
    put_i32(&mut data, 80, table as i32);
    push_raw_name(&mut data, 0);
    push_raw_name(&mut data, 1);
    push_fstring(&mut data, "");
    let header_end = data.len() as i32;
    put_i32(&mut data, 44, header_end);
    for (offset, invalid) in [(0, 2), (4, -1), (8, 2), (12, -1)] {
        let mut broken = data.clone();
        put_i32(&mut broken, table + offset, invalid);
        let package = Package::parse(&broken).unwrap();
        assert!(package.soft_object_paths.is_empty());
        let analysis = analyze_package(&package, &broken, AssetView::References);
        assert_eq!(analysis.status, AnalysisStatus::Partial);
        let diagnostic =
            diagnostic_with_code(&analysis.diagnostics, "soft_object_path_table_error");
        assert!(diagnostic.message.contains("invalid FName"));
    }
}

#[test]
fn invalid_script_window_is_structured() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec!["Obj".to_string()],
        },
        imports: Vec::new(),
        exports: vec![test_export(0, 4, 0, 8)],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &[0; 4], AssetView::Properties);
    let diagnostic = diagnostic_with_code(&analysis.diagnostics, "serial_window_invalid");
    assert_eq!(diagnostic.severity, DiagnosticSeverity::Error);
    // Paths key on the package index, the same number `exports[].index` carries.
    assert_eq!(diagnostic.path, "/exports/1");
    assert_eq!(analysis.exports[0].index, 1);
    assert!(diagnostic.message.contains("outside serial size"));
    assert!(analysis.exports[0].properties.is_empty());
}

/// From `SCRIPT_SERIALIZATION_OFFSET` on, `UObject::SerializeScriptProperties` is
/// what records the export's script range, and a written block is never shorter
/// than its 8-byte `None` terminator. A zero range is therefore UE saying the
/// class never called `Super::Serialize` (`SavePackage2.cpp` asserts it, and
/// `LinkerLoad.cpp` uses it to skip tagged serialization for `URigHierarchy`).
/// Parsing such a payload as tags fabricated properties out of whatever bytes
/// happened to resolve to a name; the whole payload is class data instead.
#[test]
fn zero_script_window_means_the_class_wrote_no_tagged_block() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    // Bytes that would read as a plausible control byte and a tag if anyone
    // tried: a real URigHierarchy payload opens with its own version int.
    let mut data = Vec::new();
    push_i32(&mut data, 0x26);
    push_raw_name(&mut data, 1);
    push_raw_name(&mut data, 2);
    push_i32(&mut data, 0);
    push_i32(&mut data, 4);
    data.push(0);
    push_i32(&mut data, 42);
    push_raw_name(&mut data, 3);

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".to_string(),
                "Value".to_string(),
                "IntProperty".to_string(),
                "None".to_string(),
            ],
        },
        imports: Vec::new(),
        exports: vec![test_export(0, data.len() as i64, 0, 0)],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &data, AssetView::Full);
    assert_native_only_payload(&analysis, data.len() as u64);
}

/// Before `SCRIPT_SERIALIZATION_OFFSET` the export table cannot say whether a
/// tagged block exists, so the classes UE source shows never write one are known
/// by name. `URigHierarchy::Serialize` (ControlRig, 5.0–5.8) is `Save`/`Load` only.
#[test]
fn known_native_only_class_is_classified_without_a_script_range() {
    let base = Package::parse(&build_minimal_package_with_version(1007, 5, 1)).unwrap();
    let mut data = Vec::new();
    // Opens with what a legacy tag loop would accept as a name and a type.
    push_raw_name(&mut data, 3);
    push_raw_name(&mut data, 4);
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x40, 0xFF, 0xFF, 0xFF, 0xBF]);

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "/Script/ControlRig".to_string(),
                "RigHierarchy".to_string(),
                "Package".to_string(),
                "AimItem".to_string(),
                "DefaultGizmoLibrary".to_string(),
                "Class".to_string(),
            ],
        },
        imports: vec![
            test_import(2, 0, 0, 0),  // -1: Package /Script/ControlRig
            test_import(5, 1, -1, 0), // -2: Class RigHierarchy, outer -1
        ],
        exports: vec![ObjectExport {
            class_index: crate::object::PackageIndex(-2),
            ..test_export(0, data.len() as i64, 0, 0)
        }],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &data, AssetView::Full);
    assert_eq!(analysis.exports[0].class, "/Script/ControlRig.RigHierarchy");
    assert_native_only_payload(&analysis, data.len() as u64);
}

/// `UInterchangeBaseNode::Serialize` writes only its attribute storage and never
/// calls `Super::Serialize`, so every Interchange node class is native-only; below
/// `SCRIPT_SERIALIZATION_OFFSET` the class list is what says so.
#[test]
fn interchange_node_class_is_native_only_below_the_script_range() {
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 1)).unwrap();
    let mut data = Vec::new();
    // Opens with what a legacy tag loop would accept as a name and a type.
    push_raw_name(&mut data, 3);
    push_raw_name(&mut data, 4);
    data.extend_from_slice(&[0x00, 0x00, 0x00, 0x40, 0xFF, 0xFF, 0xFF, 0xBF]);

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "/Script/InterchangeFactoryNodes".to_string(),
                "InterchangeTexture2DFactoryNode".to_string(),
                "Package".to_string(),
                "AimItem".to_string(),
                "DefaultGizmoLibrary".to_string(),
                "Class".to_string(),
            ],
        },
        imports: vec![
            test_import(2, 0, 0, 0),  // -1: Package /Script/InterchangeFactoryNodes
            test_import(5, 1, -1, 0), // -2: Class InterchangeTexture2DFactoryNode, outer -1
        ],
        exports: vec![ObjectExport {
            class_index: crate::object::PackageIndex(-2),
            ..test_export(0, data.len() as i64, 0, 0)
        }],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &data, AssetView::Full);
    assert_eq!(
        analysis.exports[0].class,
        "/Script/InterchangeFactoryNodes.InterchangeTexture2DFactoryNode"
    );
    assert_native_only_payload(&analysis, data.len() as u64);
    assert!(
        !analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "export_payload_not_tagged")
    );
    assert_eq!(analysis.coverage.unattributed_tail_bytes, 0);
}

/// `UAssetImportData::Serialize` writes its source files as a JSON `FString`
/// *before* `Super::Serialize` (AssetImportData.cpp, UE5.0–5.8). Below
/// `SCRIPT_SERIALIZATION_OFFSET` nothing in the export table says where the
/// tagged block begins, so without decoding the string the tag loop started in
/// the middle of the JSON and every imported asset was `partial`; from 1010 the
/// string sat in `pre_script_region` as an opaque prefix. Both shapes now yield
/// the source files and a complete tagged block.
#[test]
fn asset_import_data_json_prefix_decodes_in_both_window_shapes() {
    const JSON: &str = r#"[{ "RelativeFilename" : "../../Src/Bot.fbx", "Timestamp" : "1700000000", "FileMD5" : "00112233445566778899aabbccddeeff", "DisplayLabelName" : "" }]"#;
    for file_version_ue5 in [1007, 1018] {
        let base = Package::parse(&build_minimal_editor_package_with_version(
            file_version_ue5,
            5,
            1,
        ))
        .unwrap();
        assert!(!base.summary.filter_editor_only());
        let mut data = Vec::new();
        push_fstring(&mut data, JSON);
        let tagged_start = data.len();
        if file_version_ue5
            >= crate::version::ue5::PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION
        {
            data.push(0); // object serialization control
        }
        if file_version_ue5 >= crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME {
            push_raw_name(&mut data, 3); // bDirty
            push_raw_name(&mut data, 4); // BoolProperty
            push_i32(&mut data, 0);
            push_i32(&mut data, 0);
            data.push(0x10); // BoolVal = true
        } else {
            push_legacy_tag_header(&mut data, 3, 4, 0);
            data.push(1); // BoolVal
            push_legacy_tag_tail(&mut data, file_version_ue5);
        }
        push_raw_name(&mut data, 5); // None
        let tagged_end = data.len();
        push_i32(&mut data, 0); // PossiblySerializeObjectGuid: absent

        let (script_start, script_end) =
            if file_version_ue5 >= crate::version::ue5::SCRIPT_SERIALIZATION_OFFSET {
                (tagged_start as i64, tagged_end as i64)
            } else {
                (0, 0)
            };
        let package = Package {
            summary: base.summary,
            names: NameMap {
                names: vec![
                    "/Script/Engine".to_string(),
                    "AssetImportData".to_string(),
                    "Package".to_string(),
                    "bDirty".to_string(),
                    "BoolProperty".to_string(),
                    "None".to_string(),
                    "Class".to_string(),
                ],
            },
            imports: vec![test_import(2, 0, 0, 0), test_import(6, 1, -1, 0)],
            exports: vec![ObjectExport {
                class_index: crate::object::PackageIndex(-2),
                ..test_export(1, data.len() as i64, script_start, script_end)
            }],
            soft_object_paths: Vec::new(),
            soft_object_path_error: None,
            soft_package_references: Vec::new(),
            soft_package_reference_error: None,
            package_metadata: None,
            package_metadata_error: None,
            dependency_flags: None,
            dependency_flags_error: None,
        };

        let analysis = analyze_package(&package, &data, AssetView::Full);
        let export = &analysis.exports[0];
        assert_eq!(
            export.class, "/Script/Engine.AssetImportData",
            "{file_version_ue5}"
        );
        assert_eq!(
            export.property_status,
            Some(PropertyDecodeStatus::Complete),
            "{file_version_ue5}: {:#?}",
            analysis.diagnostics
        );
        assert_eq!(export.properties.len(), 1, "{file_version_ue5}");
        let files = export
            .source_files
            .as_ref()
            .unwrap_or_else(|| panic!("{file_version_ue5}: no source files"));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].relative_filename, "../../Src/Bot.fbx");
        assert_eq!(files[0].timestamp, Some(1_700_000_000));
        assert!(
            analysis.diagnostics.is_empty(),
            "{:#?}",
            analysis.diagnostics
        );
        assert_eq!(
            analysis.status,
            AnalysisStatus::Complete,
            "{file_version_ue5}"
        );
        assert!(
            analysis
                .known_opaque
                .iter()
                .all(|region| region.kind != KnownOpaqueKind::PreScriptRegion),
            "{file_version_ue5}: {:#?}",
            analysis.known_opaque
        );
        assert_eq!(
            analysis.coverage.unclassified_bytes, 0,
            "{file_version_ue5}"
        );
        assert_eq!(analysis.coverage.opaque_bytes, 0, "{file_version_ue5}");
    }
}

/// `UMetaData::Serialize` writes its maps after `Super::Serialize`, i.e. after the
/// declared property range on 1010–1013 packages. Bounding the metadata decoder
/// by that range made it unreachable on exactly those packages, so every 5.4/5.5
/// Blueprint's tooltips and categories were filed as class payload.
#[test]
fn metadata_export_maps_are_read_past_the_declared_property_range() {
    let base = Package::parse(&build_minimal_package_with_version(1013, 5, 5)).unwrap();
    let mut data = Vec::new();
    data.push(0); // object serialization control
    push_raw_name(&mut data, 3); // None: empty tagged block
    let tagged_end = data.len();
    push_i32(&mut data, 0); // PossiblySerializeObjectGuid: absent
    push_i32(&mut data, 1); // object map count
    push_i32(&mut data, 2); // FWeakObjectPtr key = export 2
    push_i32(&mut data, 1); // value count
    let key_offset = data.len();
    push_raw_name(&mut data, 4); // "BlueprintType"
    push_fstring(&mut data, "true");
    push_i32(&mut data, 0); // root map count

    let mut package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "/Script/CoreUObject".to_string(),
                "MetaData".to_string(),
                "Package".to_string(),
                "None".to_string(),
                "BlueprintType".to_string(),
                "Class".to_string(),
                "PackageMetaData".to_string(),
            ],
        },
        imports: vec![test_import(2, 0, 0, 0), test_import(5, 1, -1, 0)],
        exports: vec![ObjectExport {
            class_index: crate::object::PackageIndex(-2),
            ..test_export(6, data.len() as i64, 0, tagged_end as i64)
        }],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };
    package
        .summary
        .custom_versions
        .push(crate::summary::CustomVersion {
            key: crate::version::FEditorObjectVersion::GUID,
            version: crate::version::FEditorObjectVersion::RootMetaDataSupport,
        });

    let analysis = analyze_package(&package, &data, AssetView::Full);
    let export = &analysis.exports[0];
    assert_eq!(export.class, "/Script/CoreUObject.MetaData");
    let metadata = export
        .metadata
        .as_ref()
        .unwrap_or_else(|| panic!("metadata not decoded: {:#?}", analysis.known_opaque));
    assert_eq!(
        metadata["object_metadata"][0]["values"]["BlueprintType"].as_str(),
        Some("true")
    );
    assert!(
        analysis.known_opaque.is_empty(),
        "{:#?}",
        analysis.known_opaque
    );
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.status, AnalysisStatus::Complete);

    put_i32(&mut data, key_offset + 4, -1);
    let broken = analyze_package(&package, &data, AssetView::Full);
    assert!(broken.exports[0].metadata.as_ref().unwrap().is_opaque());
    let diagnostic = diagnostic_with_code(&broken.diagnostics, "metadata_undecoded");
    assert!(diagnostic.message.contains("invalid FName"));
    assert_eq!(broken.status, AnalysisStatus::Partial);
}

/// From `METADATA_SERIALIZATION_OFFSET` there is no `MetaData` export at all: the
/// maps live at `Summary.MetaDataOffset` (`SavePackageUtilities.cpp::SaveMetaData`,
/// `FLinkerLoad::SerializeMetaData`), keyed by `FSoftObjectPath` through the
/// linker — an index into the header list when the package has one.
#[test]
fn package_metadata_table_is_read_from_the_summary_offset() {
    let mut data = build_minimal_editor_package_with_version(1017, 5, 6);
    let mut package = Package::parse(&data).unwrap();
    assert_eq!(package.summary.metadata_offset, 0);
    assert!(package.package_metadata.is_none());

    // Append the table and point the parsed summary at it. One object entry
    // keyed by an inline soft path (this package has no soft-object-path list),
    // one root entry.
    let table_offset = data.len() as i32;
    push_i32(&mut data, 1);
    push_i32(&mut data, 1);
    push_raw_name(&mut data, 0); // package name
    push_raw_name(&mut data, 1); // asset name
    push_fstring(&mut data, ""); // sub path
    push_i32(&mut data, 1);
    let object_key = data.len();
    push_raw_name(&mut data, 2); // "ToolTip"
    push_fstring(&mut data, "Spawns a coin");
    let root_key = data.len();
    push_raw_name(&mut data, 3); // "PackageLocalizationNamespace"
    push_fstring(&mut data, "Game");
    package.summary.metadata_offset = table_offset;
    package.names = NameMap {
        names: vec![
            "/Game/BP_Coin".into(),
            "BP_Coin_C".into(),
            "ToolTip".into(),
            "PackageLocalizationNamespace".into(),
        ],
    };

    let mut reader = Reader::new(&data);
    let (metadata, error) = crate::package::parse_package_metadata_table(&mut reader, &package);
    assert_eq!(error, None);
    let metadata = metadata.expect("table decoded");
    assert_eq!(
        metadata["object_metadata"][0]["object"]["asset_path"].as_str(),
        Some("/Game/BP_Coin.BP_Coin_C")
    );
    assert_eq!(
        metadata["object_metadata"][0]["values"]["ToolTip"].as_str(),
        Some("Spawns a coin")
    );
    assert_eq!(
        metadata["root_metadata"]["PackageLocalizationNamespace"].as_str(),
        Some("Game")
    );
    for offset in [object_key, root_key] {
        for (field, invalid) in [(offset, 4), (offset + 4, -1)] {
            let mut broken = data.clone();
            put_i32(&mut broken, field, invalid);
            let (metadata, error) =
                crate::package::parse_package_metadata_table(&mut Reader::new(&broken), &package);
            assert!(metadata.is_none());
            assert!(
                error
                    .unwrap()
                    .contains(&format!("offset {offset} has invalid FName"))
            );
        }
    }
}

fn assert_native_only_payload(analysis: &crate::AssetAnalysis, payload_len: u64) {
    assert_eq!(
        analysis.exports[0].property_status,
        Some(PropertyDecodeStatus::NativeOnly)
    );
    assert!(analysis.exports[0].properties.is_empty());
    // Not a tagged-property gap: no diagnostic, no tagged-property export counted,
    // and the payload is class data rather than an unattributed tail. The only
    // thing allowed to keep the asset from `complete` is a named compiled-payload
    // capability: a RigHierarchy payload *is* the `rig_hierarchy` gap.
    assert!(
        analysis.diagnostics.is_empty(),
        "{:#?}",
        analysis.diagnostics
    );
    let compiled_gaps: Vec<_> = analysis
        .capabilities
        .iter()
        .filter(|capability| capability.status != AnalysisStatus::Complete)
        .collect();
    assert!(
        compiled_gaps
            .iter()
            .all(|capability| capability.kind.is_compiled_payload()),
        "{compiled_gaps:#?}"
    );
    assert_eq!(
        analysis.status,
        if compiled_gaps.is_empty() {
            AnalysisStatus::Complete
        } else {
            AnalysisStatus::Partial
        }
    );
    assert_eq!(analysis.coverage.property_exports_total, 0);
    assert_eq!(analysis.coverage.property_exports_native_only, 1);
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.coverage.class_payload_bytes, payload_len);
    assert_eq!(analysis.coverage.unattributed_tail_bytes, 0);
    let region = analysis
        .known_opaque
        .iter()
        .find(|opaque| opaque.kind == KnownOpaqueKind::ClassPayload)
        .expect("class payload region");
    assert_eq!(region.path, "/exports/1/class_payload");
    assert_eq!(region.byte_range.as_ref().unwrap().size, payload_len);
    assert!(region.reason.contains("does not call UObject::Serialize"));
    assert!(
        analysis
            .known_opaque
            .iter()
            .all(|opaque| opaque.kind != KnownOpaqueKind::PostPropertyTail)
    );
}

/// A payload whose first bytes happen to resolve to a name is still not a tagged
/// block when the "type" they name is not a property class. Nothing decoded, so
/// the verdict is the window's, and the control byte read ahead of it was never a
/// control byte — reporting overridable serialization from it would be wrong.
#[test]
fn a_first_tag_with_a_non_property_type_is_a_non_tagged_payload() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let mut data = Vec::new();
    data.push(0x02); // would be EClassSerializationControlExtension::Overridable
    data.push(0x00); // would be EOverriddenPropertyOperation
    push_raw_name(&mut data, 1); // "AimItem" as the tag name
    push_raw_name(&mut data, 2); // "/ControlRig/Controls/DefaultGizmoLibrary" as its type
    push_i32(&mut data, 0);
    push_i32(&mut data, 0);
    data.extend_from_slice(&[0x00, 0xF0, 0x3F, 0x00, 0x00, 0x00]);

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".to_string(),
                "AimItem".to_string(),
                "/ControlRig/Controls/DefaultGizmoLibrary".to_string(),
            ],
        },
        imports: Vec::new(),
        exports: vec![test_export(0, data.len() as i64, 0, data.len() as i64)],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &data, AssetView::Full);
    assert_eq!(
        analysis.exports[0].property_status,
        Some(PropertyDecodeStatus::NonTaggedPayload)
    );
    assert!(analysis.exports[0].properties.is_empty());
    let codes: Vec<&str> = analysis
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert_eq!(
        codes,
        ["export_payload_not_tagged"],
        "{:#?}",
        analysis.diagnostics
    );
    let tail = analysis
        .known_opaque
        .iter()
        .find(|opaque| opaque.kind == KnownOpaqueKind::PostPropertyTail)
        .expect("unattributed payload");
    assert!(
        tail.reason
            .contains("does not open with a tagged-property block"),
        "{}",
        tail.reason
    );
    assert_eq!(analysis.coverage.unattributed_tail_bytes, data.len() as u64);
}

#[test]
fn pre_complete_typename_version_decodes_legacy_properties() {
    let mut base = Package::parse(&build_minimal_package()).unwrap();
    base.summary.file_version_ue5 = 1011;
    let mut data = Vec::new();
    data.push(0);
    push_legacy_tag_header(&mut data, 1, 2, 4);
    push_legacy_tag_tail(&mut data, 1011);
    push_i32(&mut data, 123);
    push_raw_name(&mut data, 3);

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".to_string(),
                "Value".to_string(),
                "IntProperty".to_string(),
                "None".to_string(),
            ],
        },
        imports: Vec::new(),
        exports: vec![test_export(0, data.len() as i64, 0, data.len() as i64)],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &data, AssetView::Properties);
    let properties = &analysis.exports[0].properties;
    assert_eq!(properties.len(), 1);
    assert_eq!(properties[0].name, "Value");
    assert_eq!(properties[0].type_name, "IntProperty");
    assert_eq!(properties[0].value.as_i64(), Some(123));
    assert!(
        analysis
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != "properties_unsupported_version")
    );
}

#[test]
fn post_property_tail_is_classified_with_its_byte_range() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let mut data = Vec::new();
    data.push(0);
    push_raw_name(&mut data, 1);
    push_raw_name(&mut data, 2);
    push_i32(&mut data, 0);
    push_i32(&mut data, 4);
    data.push(0);
    push_i32(&mut data, 123);
    push_raw_name(&mut data, 3);
    let tagged_end = data.len();
    data.extend_from_slice(&[1, 2, 3, 4]);

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".to_string(),
                "Value".to_string(),
                "IntProperty".to_string(),
                "None".to_string(),
            ],
        },
        imports: Vec::new(),
        exports: vec![test_export(0, data.len() as i64, 0, tagged_end as i64)],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &data, AssetView::Properties);
    let tail = analysis
        .known_opaque
        .iter()
        .find(|opaque| opaque.kind == KnownOpaqueKind::PostPropertyTail)
        .unwrap();
    let range = tail.byte_range.as_ref().unwrap();
    assert_eq!(range.size, 4);
    assert_eq!(range.preview, "01020304");
    assert!(
        analysis
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != "post_property_tail")
    );
}

// Bulk class data dwarfs everything else in a real project: on one corpus a
// single reason string covered 1.25 GB of skeletal-mesh render data alongside the
// handful of tails that actually point at a decoding gap. The two must be
// separable, and compiled bytecode must be named rather than anonymous.
#[test]
fn export_tails_separate_class_payloads_from_unattributed_bytes() {
    let single_export = |data: &[u8], tagged_end: usize| Package {
        summary: Package::parse(&build_minimal_package()).unwrap().summary,
        names: NameMap {
            names: vec![
                "Prop".to_string(),
                "None".to_string(),
                "IntProperty".to_string(),
            ],
        },
        imports: Vec::new(),
        exports: vec![test_export(0, data.len() as i64, 0, tagged_end as i64)],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };
    let tail_of = |analysis: &crate::AssetAnalysis| {
        analysis
            .known_opaque
            .iter()
            .find(|opaque| opaque.kind == KnownOpaqueKind::PostPropertyTail)
            .expect("tail region")
            .reason
            .clone()
    };

    // A property block that closes cleanly, then a tail: those bytes are whatever
    // the class's own Serialize override wrote.
    let mut closed = Vec::new();
    closed.push(0); // EClassSerializationControlExtension: no extensions
    push_raw_name(&mut closed, 1); // None terminator, so the block is empty
    let closed_tagged_end = closed.len();
    push_i32(&mut closed, 0); // PossiblySerializeObjectGuid: absent
    closed.extend_from_slice(&[1, 2, 3, 4]); // the class's own payload

    let analysis = analyze_package(
        &single_export(&closed, closed_tagged_end),
        &closed,
        AssetView::Full,
    );
    assert!(
        tail_of(&analysis).contains("class-owned serializer data"),
        "{}",
        tail_of(&analysis)
    );
    assert_eq!(analysis.coverage.class_payload_bytes, 4);
    assert_eq!(analysis.coverage.unattributed_tail_bytes, 0);

    // A block that never reached a terminator leaves the same bytes unattributed:
    // the decoder cannot say what they are, which is the case worth watching.
    let mut unresolved = Vec::new();
    unresolved.push(0);
    push_raw_name(&mut unresolved, 0); // "Prop"
    push_raw_name(&mut unresolved, 2); // IntProperty
    push_i32(&mut unresolved, 0); // no type parameters
    push_i32(&mut unresolved, 4); // size
    unresolved.push(0); // flags
    push_i32(&mut unresolved, 7);
    let decoded_end = unresolved.len();
    push_raw_name(&mut unresolved, 0); // a second tag, not the terminator
    unresolved.extend_from_slice(&[1, 2, 3, 4]); // truncated tag header

    let analysis = analyze_package(
        &single_export(&unresolved, unresolved.len()),
        &unresolved,
        AssetView::Full,
    );
    assert!(
        tail_of(&analysis).contains("did not close cleanly"),
        "{}",
        tail_of(&analysis)
    );
    assert_eq!(analysis.coverage.class_payload_bytes, 0);
    assert_eq!(
        analysis.coverage.unattributed_tail_bytes,
        (unresolved.len() - decoded_end) as u64
    );
}

#[test]
fn non_tagged_property_payload_is_reported_as_status() {
    // Below SCRIPT_SERIALIZATION_OFFSET nothing in the export table says whether a
    // tagged block exists, so the bytes decide.
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    let data = vec![0, 1, 2, 3, 4];
    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec!["Obj".to_string()],
        },
        imports: Vec::new(),
        exports: vec![test_export(0, data.len() as i64, 0, 0)],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &data, AssetView::Properties);
    assert_eq!(
        analysis.exports[0].property_status,
        Some(PropertyDecodeStatus::NonTaggedPayload)
    );
    assert!(analysis.exports[0].properties.is_empty());

    // This outcome counts against tagged-property coverage, so it has to say so.
    // A report that is `partial` with an empty `diagnostics` array tells a
    // consumer nothing about which export is missing or why.
    assert_eq!(analysis.status, AnalysisStatus::Partial);
    let diagnostic = diagnostic_with_code(&analysis.diagnostics, "export_payload_not_tagged");
    assert_eq!(diagnostic.path, "/exports/1/properties");
    assert_eq!(diagnostic.offset, Some(0));
    // The opaque region for the same bytes must point at the same export.
    assert_eq!(
        analysis.known_opaque[0].path,
        "/exports/1/post_property_tail"
    );
    assert_eq!(analysis.coverage.property_exports_total, 1);
    assert_eq!(analysis.coverage.property_exports_complete, 0);
    assert_eq!(analysis.coverage.property_exports_not_tagged, 1);
    assert_eq!(analysis.coverage.property_exports_failed, 0);

    // The capability names the gap; that string is the only place a consumer can
    // read what is missing, so it must survive into the report.
    let capability = analysis
        .capabilities
        .iter()
        .find(|capability| capability.kind == CapabilityKind::TaggedProperties)
        .expect("tagged property capability");
    assert_eq!(capability.status, AnalysisStatus::Partial);
    assert!(
        capability
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("not a tagged payload")),
        "{capability:#?}"
    );
}

#[test]
fn soft_package_references_are_parsed_and_filtered() {
    let mut data = build_minimal_package();
    let name_offset = data.len() as i32;
    push_fstring(&mut data, "/Game/Foo/SoftDep");
    push_u32(&mut data, 0);
    push_fstring(&mut data, "None");
    push_u32(&mut data, 0);
    let soft_offset = data.len() as i32;
    push_raw_name(&mut data, 0);
    push_raw_name(&mut data, 1);
    put_i32(&mut data, 68, 2);
    put_i32(&mut data, 72, name_offset);
    put_i32(&mut data, 132, 2);
    put_i32(&mut data, 136, soft_offset);
    let header_end = data.len() as i32;
    put_i32(&mut data, 44, header_end);

    let package = Package::parse(&data).expect("package with soft refs should parse");
    assert!(package.soft_package_reference_error.is_none());
    assert_eq!(
        package.soft_package_references,
        vec!["/Game/Foo/SoftDep", "None"]
    );

    let analysis = analyze_package(&package, &data, AssetView::References);
    assert_eq!(analysis.references.soft, vec!["/Game/Foo/SoftDep"]);
}

#[test]
fn soft_package_table_failure_is_not_silenced() {
    let mut data = build_minimal_package();
    put_i32(&mut data, 132, 1);
    put_i32(&mut data, 136, 999_999);

    let package = Package::parse(&data).expect("broken optional table keeps package inspectable");
    assert!(package.soft_package_reference_error.is_some());
    let analysis = analyze_package(&package, &data, AssetView::References);
    let diagnostic =
        diagnostic_with_code(&analysis.diagnostics, "soft_package_reference_table_error");
    assert_eq!(diagnostic.severity, DiagnosticSeverity::Warning);
    assert!(
        diagnostic
            .message
            .contains("soft package reference table seek failed")
    );
}

#[test]
fn invalid_soft_package_name_keeps_the_valid_prefix_and_reports_the_gap() {
    let mut builder = PackageBuilder::new(crate::version::ue5::AUTOMATIC_VERSION, (5, 7));
    builder.soft_package_references = vec!["/Game/Good".into(), "/Game/Target".into()];
    let bytes = builder.build();
    let second = Package::parse(&bytes)
        .unwrap()
        .summary
        .soft_package_references_offset as usize
        + 8;
    for (offset, invalid) in [(second, 2), (second, -1), (second + 4, -1)] {
        let mut broken = bytes.clone();
        put_i32(&mut broken, offset, invalid);
        let view = PackageView::parse(&broken).unwrap();
        for analysis in [
            view.analyze(AssetView::References),
            view.analyze_for_index(),
        ] {
            assert_eq!(analysis.references.soft, ["/Game/Good"]);
            assert_eq!(analysis.status, AnalysisStatus::Partial);
            assert!(
                analysis
                    .capabilities
                    .iter()
                    .any(
                        |capability| capability.kind == CapabilityKind::ReferenceTables
                            && capability.status == AnalysisStatus::Partial
                    )
            );
            let diagnostic =
                diagnostic_with_code(&analysis.diagnostics, "soft_package_reference_table_error");
            assert!(
                diagnostic
                    .message
                    .contains(&format!("offset {second} has invalid FName"))
            );
        }
    }
}
