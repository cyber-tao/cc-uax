//! UE4-format packages (`FileVersionUE5` = 0) go through the same pipeline as UE5
//! ones: bytes in `PackageView::parse`, tables and exports out of `analyze`.

use super::common::*;
use crate::model::{AnalysisStatus, AssetView, PropertyDecodeStatus};
use crate::reader::{Guid, Reader};
use crate::summary::PackageFileSummary;
use crate::version::ue4;
use crate::{PackageView, ReadExtent, package_read_extent};

const PKG_FILTER_EDITOR_ONLY: u32 = 0x8000_0000;
const PKG_COOKED: u32 = 0x0000_0200;
const TRAILING_BULK_BYTES: usize = 1024;

/// `/Script/Engine` and `/Game/Foo` as `Package` imports with one object import
/// under the second, which is not a package reference.
fn ue4_builder(legacy_file_version: i32, file_version_ue4: i32, soft: &[&str]) -> PackageBuilder {
    let mut builder = PackageBuilder::new_ue4(legacy_file_version, file_version_ue4, (4, 27));
    for name in [
        "/Script/CoreUObject",
        "Package",
        "/Script/Engine",
        "/Game/Foo",
        "Texture2D",
        "Foo",
    ] {
        builder.name(name);
    }
    for (class_package, class_name, outer_index, object_name) in
        [(0, 1, 0, 2), (0, 1, 0, 3), (2, 4, -2, 5)]
    {
        builder.imports.push(ImportSpec {
            class_package,
            class_name,
            outer_index,
            object_name,
        });
    }
    builder.custom_versions = vec![(Guid([1, 2, 3, 9]), 2), (Guid([1, 2, 3, 11]), 5)];
    builder.soft_package_references = soft.iter().map(|name| name.to_string()).collect();
    builder
}

fn summary_of(data: &[u8]) -> PackageFileSummary {
    PackageFileSummary::parse(&mut Reader::new(data)).unwrap()
}

#[test]
fn ue4_package_reference_tables_are_read_with_fname_soft_references() {
    let data = ue4_builder(-7, 522, &["/Game/Soft/Bar"]).build();

    let view = PackageView::parse(&data).unwrap();
    let analysis = view.analyze(AssetView::Full);

    assert_eq!(analysis.summary.file_version_ue4, 522);
    assert_eq!(analysis.summary.file_version_ue5, 0);
    let references = view.references();
    assert_eq!(references.assets, ["/Game/Foo"]);
    assert_eq!(references.scripts, ["/Script/Engine"]);
    assert_eq!(references.soft, ["/Game/Soft/Bar"]);
}

#[test]
fn old_ue4_packages_use_guid_custom_versions_and_fstring_soft_references() {
    // 459: no name hashes (< 504), FString soft references (< 514), and object paths
    // reduced to package names (< 484).
    let data = ue4_builder(
        -5,
        459,
        &["/Game/Soft/Bar.Bar", "Texture2D'/Game/Old/Tex.Tex'"],
    )
    .build();
    let view = PackageView::parse(&data).unwrap();
    assert_eq!(view.analyze(AssetView::Full).summary.file_version_ue4, 459);
    let references = view.references();
    assert_eq!(references.assets, ["/Game/Foo"]);
    assert_eq!(references.scripts, ["/Script/Engine"]);
    assert_eq!(references.soft, ["/Game/Old/Tex", "/Game/Soft/Bar"]);

    // From 484 the FString already holds only a package name.
    let data = ue4_builder(-5, 490, &["/Game/Soft/Pkg"]).build();
    let references = PackageView::parse(&data).unwrap().references();
    assert_eq!(references.soft, ["/Game/Soft/Pkg"]);
}

#[test]
fn enum_custom_versions_parse_and_invent_their_guid_from_the_tag() {
    let data = ue4_builder(-2, 522, &[]).build();
    assert!(PackageView::parse(&data).is_ok());

    let summary = summary_of(&data);
    assert_eq!(summary.custom_version(Guid([0, 0, 0, 9])), Some(2));
    assert_eq!(summary.custom_version(Guid([0, 0, 0, 11])), Some(5));
}

#[test]
fn guid_custom_versions_skip_their_friendly_names() {
    let data = ue4_builder(-4, 522, &[]).build();
    assert!(PackageView::parse(&data).is_ok());
    assert_eq!(
        summary_of(&data).custom_version(Guid([1, 2, 3, 11])),
        Some(5)
    );
}

#[test]
fn optimized_custom_versions_start_at_legacy_file_version_minus_six() {
    let data = ue4_builder(-6, 522, &[]).build();
    assert!(PackageView::parse(&data).is_ok());
    assert_eq!(
        summary_of(&data).custom_version(Guid([1, 2, 3, 9])),
        Some(2)
    );
}

#[test]
fn legacy_file_version_minus_one_records_no_custom_versions() {
    let data = ue4_builder(-1, 522, &["/Game/Soft/Bar"]).build();

    let view = PackageView::parse(&data).unwrap();

    assert!(summary_of(&data).custom_versions.is_empty());
    assert_eq!(view.references().assets, ["/Game/Foo"]);
}

#[test]
fn ue4_and_ue5_format_packages_are_both_accepted() {
    let ue5 = build_minimal_package();
    assert_eq!(
        PackageView::parse(&ue5)
            .unwrap()
            .analyze(AssetView::Full)
            .summary
            .file_version_ue5,
        1018
    );
    let ue4 = ue4_builder(-7, 522, &[]).build();
    assert!(PackageView::parse(&ue4).is_ok());
}

#[test]
fn the_oldest_loadable_version_is_the_first_accepted_one() {
    let accepted = ue4_builder(-7, ue4::VER_UE4_OLDEST_LOADABLE_PACKAGE, &[]).build();
    assert!(PackageView::parse(&accepted).is_ok());

    let data = ue4_builder(-7, ue4::VER_UE4_OLDEST_LOADABLE_PACKAGE - 1, &[]).build();
    let error = PackageView::parse(&data).err().expect("too old");
    assert!(error.is_out_of_scope(), "{error}");
    assert!(error.to_string().contains("213"), "{error}");
}

#[test]
fn file_versions_above_the_newest_known_are_out_of_scope() {
    let data = ue4_builder(-7, ue4::VER_UE4_AUTOMATIC_VERSION + 1, &[]).build();
    let error = PackageView::parse(&data).err().expect("too new");
    assert!(error.is_out_of_scope(), "{error}");
    assert!(error.to_string().contains("FileVersionUE4=523"), "{error}");

    let mut ue5 = PackageBuilder::new(1018, (5, 8));
    ue5.file_version_ue4 = ue4::VER_UE4_AUTOMATIC_VERSION + 1;
    let error = PackageView::parse(&ue5.build()).err().expect("too new");
    assert!(error.is_out_of_scope(), "{error}");
    assert!(error.to_string().contains("FileVersionUE4=523"), "{error}");
}

#[test]
fn cooked_ue4_packages_are_out_of_scope() {
    let mut builder = ue4_builder(-7, 522, &[]);
    builder.package_flags = PKG_FILTER_EDITOR_ONLY | PKG_COOKED;

    let error = PackageView::parse(&builder.build())
        .err()
        .expect("cooked package");

    assert!(error.is_out_of_scope(), "{error}");
    assert!(error.to_string().contains("PKG_Cooked"), "{error}");
}

#[test]
fn a_ue4_export_with_tagged_properties_is_analysed_completely() {
    let mut builder = ue4_builder(-7, 522, &[]);
    let class = builder.script_class("/Script/Engine", "Actor");
    let value = builder.name("Value") as i32;
    let int = builder.name("IntProperty") as i32;
    let none = builder.name("None") as i32;
    let object_name = builder.name("Actor_0");
    let mut payload = Vec::new();
    push_legacy_tag_header(&mut payload, value, int, 4);
    push_legacy_tag_tail(&mut payload, 0);
    push_i32(&mut payload, 42);
    push_raw_name(&mut payload, none);
    push_i32(&mut payload, 0); // PossiblySerializeObjectGuid: absent
    builder.exports.push(ExportSpec {
        class_index: class,
        outer_index: 0,
        object_name,
        payload,
        script_range: None,
    });

    let analysis = PackageView::parse(&builder.build())
        .unwrap()
        .analyze(AssetView::Full);

    assert_eq!(analysis.exports.len(), 1);
    let export = &analysis.exports[0];
    assert_eq!(export.class, "/Script/Engine.Actor");
    assert_eq!(
        export.property_status,
        Some(PropertyDecodeStatus::Complete),
        "{:#?}",
        analysis.diagnostics
    );
    assert_eq!(export.properties[0].value.as_i64(), Some(42));
    assert!(
        analysis.diagnostics.is_empty(),
        "{:#?}",
        analysis.diagnostics
    );
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.status, AnalysisStatus::Complete);
}

/// A UE4 package with one export, `TotalHeaderSize` declared, and a "bulk" tail
/// nothing reads. Returns the bytes, the header size and the end of the export.
fn package_with_bulk_tail() -> (Vec<u8>, u64, u64) {
    let mut builder = ue4_builder(-7, 522, &["/Game/Soft/Bar"]);
    let class = builder.script_class("/Script/Engine", "Thing");
    let object_name = builder.name("Obj");
    builder.exports.push(ExportSpec {
        class_index: class,
        outer_index: 0,
        object_name,
        payload: vec![0xAB; 24],
        script_range: None,
    });
    let mut data = builder.build_declaring_header_size();
    let header_end = u64::try_from(summary_of(&data).total_header_size).unwrap();
    let export_end = data.len() as u64;
    data.extend_from_slice(&[0xEE; TRAILING_BULK_BYTES]);
    (data, header_end, export_end)
}

#[test]
fn the_read_extent_is_the_header_plus_the_export_data() {
    let (data, header_end, export_end) = package_with_bulk_tail();
    let file_len = data.len() as u64;
    assert_eq!(export_end - header_end, 24);

    assert_eq!(
        package_read_extent(&data, file_len).unwrap(),
        ReadExtent::Prefix(export_end)
    );

    // A head that stops inside the header asks for the header, then answers.
    let summary_end = summary_of(&data).name_offset as usize;
    assert_eq!(
        package_read_extent(&data[..summary_end], file_len).unwrap(),
        ReadExtent::NeedHeader(header_end)
    );

    // The prefix is all the analysis needs.
    let from_prefix = PackageView::parse_prefix(&data[..export_end as usize], file_len).unwrap();
    assert_eq!(
        from_prefix.references(),
        PackageView::parse(&data).unwrap().references()
    );
}
