use super::common::*;
use crate::asset_registry::{DependencyFlags, read_dependency_flags};
use crate::name::NameMap;
use crate::object::{ObjectImport, PackageIndex};
use crate::reader::{RawName, Reader};
use crate::references::asset_references;
use crate::summary::PackageFileSummary;

const REGISTRY_OFFSET: usize = 16;
const DEPENDENCY_OFFSET: usize = 64;
const HEADER_SIZE: usize = 256;

/// A header-sized buffer whose registry block points at `DEPENDENCY_OFFSET`,
/// where `dependency_data` sits, plus the summary that describes it.
fn registry_package(dependency_data: &[u8]) -> (Vec<u8>, PackageFileSummary) {
    let mut bytes = vec![0u8; HEADER_SIZE];
    bytes[REGISTRY_OFFSET..REGISTRY_OFFSET + 8]
        .copy_from_slice(&(DEPENDENCY_OFFSET as i64).to_le_bytes());
    bytes[DEPENDENCY_OFFSET..DEPENDENCY_OFFSET + dependency_data.len()]
        .copy_from_slice(dependency_data);
    let mut summary =
        PackageFileSummary::parse(&mut Reader::new(&build_minimal_package())).unwrap();
    summary.asset_registry_data_offset = REGISTRY_OFFSET as i32;
    summary.total_header_size = HEADER_SIZE as i32;
    summary.name_count = 1;
    summary.file_version_ue4 = 522;
    summary.file_version_ue5 = 1012;
    summary.package_flags = 0;
    (bytes, summary)
}

fn bit_array(bits: &[bool]) -> Vec<u8> {
    let mut out = Vec::new();
    push_i32(&mut out, bits.len() as i32);
    for chunk in bits.chunks(32) {
        let word = chunk
            .iter()
            .enumerate()
            .fold(0u32, |word, (index, bit)| word | (u32::from(*bit) << index));
        push_u32(&mut out, word);
    }
    out
}

fn flags_data(imports: &[bool], soft: &[bool]) -> Vec<u8> {
    let mut data = bit_array(imports);
    data.extend(bit_array(soft));
    data
}

#[test]
fn bit_arrays_of_zero_and_more_than_32_bits_decode() {
    let imports: Vec<bool> = (0..33).map(|index| index == 0 || index == 32).collect();
    let (bytes, summary) = registry_package(&flags_data(&imports, &[]));

    let flags = read_dependency_flags(&bytes, &summary, 33, 0)
        .unwrap()
        .unwrap();

    assert_eq!(flags.import_used_in_game, imports);
    assert!(flags.soft_package_used_in_game.is_empty());
}

#[test]
fn packages_without_dependency_flags_read_none() {
    let (bytes, mut summary) = registry_package(&flags_data(&[true], &[]));
    assert!(
        read_dependency_flags(&bytes, &summary, 1, 0)
            .unwrap()
            .is_some()
    );

    summary.file_version_ue4 = 520;
    assert_eq!(read_dependency_flags(&bytes, &summary, 1, 0).unwrap(), None);
    summary.file_version_ue4 = 521;
    assert!(
        read_dependency_flags(&bytes, &summary, 1, 0)
            .unwrap()
            .is_some()
    );

    summary.package_flags = 0x8000_0000;
    assert_eq!(read_dependency_flags(&bytes, &summary, 1, 0).unwrap(), None);
    summary.package_flags = 0;

    summary.asset_registry_data_offset = 0;
    assert_eq!(read_dependency_flags(&bytes, &summary, 1, 0).unwrap(), None);
    summary.asset_registry_data_offset = REGISTRY_OFFSET as i32;

    let mut no_dependencies = bytes.clone();
    no_dependencies[REGISTRY_OFFSET..REGISTRY_OFFSET + 8].copy_from_slice(&(-1i64).to_le_bytes());
    assert_eq!(
        read_dependency_flags(&no_dependencies, &summary, 1, 0).unwrap(),
        None
    );
}

#[test]
fn a_bit_count_that_disagrees_with_the_tables_is_an_error() {
    let (bytes, summary) = registry_package(&flags_data(&[true, false], &[]));

    assert!(read_dependency_flags(&bytes, &summary, 3, 0).is_err());
    assert!(read_dependency_flags(&bytes, &summary, 2, 1).is_err());
}

#[test]
fn flags_that_run_past_the_header_are_an_error() {
    let (bytes, mut summary) = registry_package(&flags_data(&[true; 40], &[]));
    summary.total_header_size = (DEPENDENCY_OFFSET + 8) as i32;

    assert!(read_dependency_flags(&bytes, &summary, 40, 0).is_err());
}

#[test]
fn invalid_dependency_offsets_and_build_names_are_diagnostics_not_missing_flags() {
    use crate::version::ue5;
    let (bytes, summary) = registry_package(&flags_data(&[], &[]));
    for offset in [-2i64, 0, REGISTRY_OFFSET as i64] {
        let mut broken = bytes.clone();
        broken[REGISTRY_OFFSET..REGISTRY_OFFSET + 8].copy_from_slice(&offset.to_le_bytes());
        assert!(
            read_dependency_flags(&broken, &summary, 0, 0).is_err(),
            "{offset}"
        );
    }
    for (index, number) in [(0, -1), (-1, 0), (1, 0)] {
        let mut data = flags_data(&[], &[]);
        for word in [1, index, number, 3] {
            push_i32(&mut data, word);
        }
        let (bytes, mut summary) = registry_package(&data);
        summary.file_version_ue5 = ue5::ASSETREGISTRY_PACKAGEBUILDDEPENDENCIES - 1;
        assert!(read_dependency_flags(&bytes, &summary, 0, 0).is_ok());
        summary.file_version_ue5 += 1;
        let err = read_dependency_flags(&bytes, &summary, 0, 0).unwrap_err();
        assert!(err.to_string().contains("invalid FName"), "{err}");
    }
}

#[test]
fn bad_build_dependency_name_downgrades_package_tables_in_the_final_report() {
    use crate::{AnalysisStatus, AssetView, CapabilityKind, PackageView};
    let mut spec = SummarySpec::ue5(crate::version::ue5::AUTOMATIC_VERSION, (5, 9), -9);
    spec.package_flags = 0;
    let (mut bytes, at) = write_summary(&spec);
    let registry = bytes.len() as i32;
    put_i32(&mut bytes, at.asset_registry_offset, registry);
    push_i64(&mut bytes, i64::from(registry) + 12);
    push_i32(&mut bytes, 0); // asset registry entries
    bytes.extend(flags_data(&[], &[]));
    push_i32(&mut bytes, 1);
    push_raw_name(&mut bytes, 0); // name table is empty
    push_i32(&mut bytes, 3);
    let end = bytes.len() as i32;
    put_i32(&mut bytes, at.total_header_size, end);
    let view = PackageView::parse(&bytes).unwrap();
    for report in [
        view.analyze(AssetView::References),
        view.analyze_for_index(),
    ] {
        assert_eq!(report.status, AnalysisStatus::Partial);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "asset_registry_dependency_data_invalid"
                    && d.message.contains("invalid FName"))
        );
        assert!(report.capabilities.iter().any(
            |c| c.kind == CapabilityKind::PackageTables && c.status == AnalysisStatus::Partial
        ));
    }
}

#[test]
fn the_build_dependency_array_is_consumed_from_version_1013() {
    let mut data = flags_data(&[true], &[false]);
    push_i32(&mut data, 2);
    data.extend([0u8; 24]);
    let (bytes, mut summary) = registry_package(&data);
    summary.file_version_ue5 = 1013;
    assert!(
        read_dependency_flags(&bytes, &summary, 1, 1)
            .unwrap()
            .is_some()
    );

    // A count that does not fit in the header is rejected.
    let mut data = flags_data(&[true], &[false]);
    push_i32(&mut data, 1_000_000);
    let (bytes, mut summary) = registry_package(&data);
    summary.file_version_ue5 = 1013;
    assert!(read_dependency_flags(&bytes, &summary, 1, 1).is_err());
}

#[test]
fn an_unreadable_registry_block_is_reported_and_leaves_the_tables_partial() {
    use crate::analysis::analyze_package;
    use crate::model::{AssetView, CapabilityKind};
    let bytes = build_minimal_package();
    let mut package = crate::Package::parse(&bytes).unwrap();
    package.dependency_flags_error = Some("bad".to_string());

    let analysis = analyze_package(&package, &bytes, AssetView::Full);

    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "asset_registry_dependency_data_invalid")
    );
    let tables = analysis
        .capabilities
        .iter()
        .find(|capability| capability.kind == CapabilityKind::PackageTables)
        .unwrap();
    assert_eq!(tables.status, crate::model::AnalysisStatus::Partial);
}

fn raw_name(index: i32) -> RawName {
    RawName { index, number: 0 }
}

fn package_import(name: i32, outer: i32) -> ObjectImport {
    ObjectImport {
        class_package: raw_name(0),
        class_name: raw_name(if outer == 0 { 1 } else { 2 }),
        outer_index: PackageIndex(outer),
        object_name: raw_name(name),
        package_name: None,
    }
}

fn editor_only_of(
    imports: &[ObjectImport],
    soft: &[&str],
    flags: Option<&DependencyFlags>,
) -> Vec<String> {
    let names = NameMap {
        names: [
            "/Script/CoreUObject",
            "Package",
            "Texture2D",
            "/Game/A",
            "/Game/B",
            "Tex",
        ]
        .map(str::to_string)
        .to_vec(),
    };
    let soft: Vec<String> = soft.iter().map(|value| value.to_string()).collect();
    asset_references(&names, imports, &soft, flags).editor_only
}

fn flags(imports: &[bool], soft: &[bool]) -> DependencyFlags {
    DependencyFlags {
        import_used_in_game: imports.to_vec(),
        soft_package_used_in_game: soft.to_vec(),
    }
}

#[test]
fn a_package_is_editor_only_only_when_no_dependency_on_it_is_used_in_game() {
    let imports = [package_import(3, 0), package_import(4, 0)];

    assert_eq!(
        editor_only_of(&imports, &[], Some(&flags(&[true, false], &[]))),
        ["/Game/B"]
    );
    assert_eq!(
        editor_only_of(&imports, &[], Some(&flags(&[false, false], &[]))),
        ["/Game/A", "/Game/B"]
    );
    assert!(editor_only_of(&imports, &[], Some(&flags(&[true, true], &[]))).is_empty());
    assert!(editor_only_of(&imports, &[], None).is_empty());
}

#[test]
fn explicit_import_package_owns_its_descendants_even_without_a_package_row() {
    let names = NameMap {
        names: [
            "None",
            "Package",
            "Actor",
            "/Game/World",
            "/Game/External",
            "Actor1",
            "Component",
        ]
        .map(str::to_owned)
        .to_vec(),
    };
    let mut external = package_import(5, -1);
    external.package_name = Some(raw_name(4));
    let mut imports = vec![package_import(3, 0), external, package_import(6, -2)];
    imports[2].package_name = Some(raw_name(0)); // NAME_None falls back to the outer
    let refs = asset_references(
        &names,
        &imports,
        &[],
        Some(&flags(&[false, false, true], &[])),
    );
    assert_eq!(refs.assets, ["/Game/External", "/Game/World"]);
    assert_eq!(refs.editor_only, ["/Game/World"]);
    imports.push(package_import(4, 0));
    let refs = asset_references(
        &names,
        &imports,
        &[],
        Some(&flags(&[false, true, false, false], &[])),
    );
    assert_eq!(refs.editor_only, ["/Game/World"]);
    let refs = asset_references(&names, &imports, &[], None);
    assert_eq!(refs.assets, ["/Game/External", "/Game/World"]);
    assert!(refs.editor_only.is_empty());
}

#[test]
fn a_nested_import_counts_for_its_outermost_package() {
    // /Game/A, and Tex inside it.
    let imports = [package_import(3, 0), package_import(5, -1)];

    assert!(editor_only_of(&imports, &[], Some(&flags(&[false, true], &[]))).is_empty());
    assert_eq!(
        editor_only_of(&imports, &[], Some(&flags(&[false, false], &[]))),
        ["/Game/A"]
    );
}

#[test]
fn soft_package_references_use_their_own_bits() {
    assert_eq!(
        editor_only_of(&[], &["/Game/S"], Some(&flags(&[], &[false]))),
        ["/Game/S"]
    );
    assert!(editor_only_of(&[], &["/Game/S"], Some(&flags(&[], &[true]))).is_empty());
    // One game-used reference through either table keeps the package out.
    let imports = [package_import(3, 0)];
    assert!(editor_only_of(&imports, &["/Game/A"], Some(&flags(&[false], &[true]))).is_empty());
}

#[test]
fn dependency_flags_merge_package_spellings_before_classification() {
    let imports = [package_import(3, 0)];
    for (hard, soft) in [(true, false), (false, true), (true, true)] {
        assert!(editor_only_of(&imports, &["/game/a"], Some(&flags(&[hard], &[soft]))).is_empty());
    }
    assert_eq!(
        editor_only_of(&imports, &["/game/a"], Some(&flags(&[false], &[false]))),
        ["/Game/A"]
    );
}
