use super::common::*;
use crate::PackageView;
use crate::analysis::analyze_package;
use crate::model::{
    ASSET_ANALYSIS_SCHEMA_VERSION, AnalysisStatus, AssetAnalysis, AssetView, CapabilityKind,
    DecodedValue, KnownOpaqueKind, OpaqueReason, ParseCoverage, PropertyDecodeStatus,
};
use crate::name::NameMap;
use crate::object::{ObjectImport, PackageIndex};
use crate::package::Package;

#[test]
fn package_view_binds_analysis_to_its_original_bytes() {
    let bytes_a = build_minimal_package();
    let mut bytes_b = bytes_a.clone();
    bytes_b.extend_from_slice(&[1, 2, 3, 4]);

    let view_a = PackageView::parse(&bytes_a).expect("first package should parse");
    let view_b = PackageView::parse(&bytes_b).expect("second package should parse");
    let analysis_a = view_a.analyze(AssetView::Summary);
    let analysis_b = view_b.analyze(AssetView::Summary);

    assert_eq!(view_a.package_name(), "TestPkg");
    assert!(view_a.references().assets.is_empty());
    assert_eq!(analysis_a.coverage.bytes_total, bytes_a.len() as u64);
    assert_eq!(analysis_b.coverage.bytes_total, bytes_b.len() as u64);
    assert_eq!(analysis_a.schema_version, ASSET_ANALYSIS_SCHEMA_VERSION);
    assert_eq!(analysis_a.view, AssetView::Summary);
    assert_eq!(analysis_a.status, AnalysisStatus::Complete);
    assert!(analysis_a.exports.is_empty());
    assert!(analysis_a.references.assets.is_empty());
    assert_eq!(analysis_a.coverage.property_exports_total, 0);
    assert_eq!(analysis_a.coverage.graph_nodes_total, 0);

    let encoded = serde_json_crate::to_string(&analysis_a).unwrap();
    let decoded: AssetAnalysis = serde_json_crate::from_str(&encoded).unwrap();
    assert_eq!(decoded, analysis_a);
}

#[test]
fn classified_opaque_tail_is_recorded_without_forcing_partial() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let mut data = Vec::new();
    data.push(0); // object property serialization control
    push_raw_name(&mut data, 1); // Value
    push_raw_name(&mut data, 2); // IntProperty
    push_i32(&mut data, 0); // complete type-name parameter count
    push_i32(&mut data, 4); // value size
    data.push(0); // property tag flags
    push_i32(&mut data, 42);
    push_raw_name(&mut data, 3); // None
    let tagged_end = data.len();
    data.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".into(),
                "Value".into(),
                "IntProperty".into(),
                "None".into(),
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

    let summary_only = analyze_package(&package, &data, AssetView::Summary);
    assert_eq!(summary_only.status, AnalysisStatus::Complete);
    assert_eq!(summary_only.coverage.property_exports_total, 0);
    assert!(summary_only.known_opaque.is_empty());

    let analysis = analyze_package(&package, &data, AssetView::Full);
    assert!(analysis.diagnostics.is_empty());
    // A classified opaque tail is honest evidence, not a defect: the asset stays
    // complete while the bytes are recorded, and nothing is left unclassified.
    assert_eq!(analysis.status, AnalysisStatus::Complete);
    assert_eq!(analysis.coverage.property_exports_complete, 1);
    assert_eq!(analysis.coverage.known_opaque_regions, 1);
    assert_eq!(analysis.coverage.opaque_bytes, 4);
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.coverage.export_bytes_total, data.len() as u64);
    assert_eq!(
        analysis.known_opaque[0].kind,
        KnownOpaqueKind::PostPropertyTail
    );
    assert_eq!(
        analysis.known_opaque[0].byte_range.as_ref().unwrap().size,
        4
    );
    assert!(matches!(
        analysis.exports[0].properties[0].value,
        DecodedValue::Integer(42)
    ));
}

/// Diagnostics and opaque regions both name the export they belong to in their
/// `path`, and `exports[].index` is what a consumer joins them on. The decoders
/// once used the array position while the opaque collector used the package
/// index, so the same byte range pointed at two different exports; a two-export
/// package where the interesting one is second is the cheapest way to notice.
#[test]
fn every_export_path_resolves_to_the_export_it_describes() {
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    // Export 1: a clean legacy IntProperty block. Export 2: not a tagged block at
    // all, so it produces both a diagnostic and an opaque region.
    let mut data = Vec::new();
    push_legacy_tag_header(&mut data, 1, 2, 4);
    push_legacy_tag_tail(&mut data, 1009);
    push_i32(&mut data, 42);
    push_raw_name(&mut data, 3);
    let first_len = data.len() as i64;
    let second_start = data.len();
    data.extend_from_slice(&[0xF0, 0x0F, 0xAA, 0x55, 0x01]);

    let mut second = test_export(0, (data.len() - second_start) as i64, 0, 0);
    second.serial_offset = second_start as i64;
    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".into(),
                "Value".into(),
                "IntProperty".into(),
                "None".into(),
            ],
        },
        imports: Vec::new(),
        exports: vec![test_export(0, first_len, 0, 0), second],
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
    assert_eq!(analysis.exports[1].index, 2);
    let export_number = |path: &str| -> i32 {
        path.strip_prefix("/exports/")
            .and_then(|rest| rest.split('/').next())
            .and_then(|number| number.parse().ok())
            .unwrap_or_else(|| panic!("path {path} does not name an export"))
    };
    let diagnostic_exports: Vec<i32> = analysis
        .diagnostics
        .iter()
        .map(|diagnostic| export_number(&diagnostic.path))
        .collect();
    let opaque_exports: Vec<i32> = analysis
        .known_opaque
        .iter()
        .map(|region| export_number(&region.path))
        .collect();
    assert_eq!(diagnostic_exports, [2], "{:#?}", analysis.diagnostics);
    assert_eq!(opaque_exports, [2], "{:#?}", analysis.known_opaque);
    for number in diagnostic_exports.into_iter().chain(opaque_exports) {
        let export = analysis
            .exports
            .iter()
            .find(|export| export.index == number)
            .unwrap_or_else(|| panic!("no export with index {number}"));
        assert_eq!(
            export.property_status,
            Some(PropertyDecodeStatus::NonTaggedPayload)
        );
    }
}

/// A failure inside a nested tagged block (a struct value's own properties) used
/// to be embedded in the value and dropped from the report: the asset stayed
/// `complete` with an `@unparsed` payload nobody counted. The enclosing tag loop
/// now re-roots those diagnostics under the property that holds them, and an
/// opaque property value downgrades the tagged-property capability.
#[test]
fn nested_decode_failures_reach_the_report_and_its_status() {
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    // Inner block: `Inner` is a StructProperty naming a struct with no native
    // decoder, and its 4 payload bytes are not a tagged block either.
    let mut inner_block = Vec::new();
    push_legacy_tag_header(&mut inner_block, 4, 5, 4); // Inner: StructProperty, size 4
    push_raw_name(&mut inner_block, 6); // struct name NoSuchStruct
    push_guid(&mut inner_block, 0, 0, 0, 0); // struct guid
    push_legacy_tag_tail(&mut inner_block, 1009);
    inner_block.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    push_raw_name(&mut inner_block, 3); // None
    // Outer block: `Outer` is a StructProperty of `MyStruct` (tagged fallback).
    let mut data = Vec::new();
    push_legacy_tag_header(&mut data, 1, 5, inner_block.len() as i32);
    push_raw_name(&mut data, 2); // struct name MyStruct
    push_guid(&mut data, 0, 0, 0, 0);
    push_legacy_tag_tail(&mut data, 1009);
    data.extend_from_slice(&inner_block);
    push_raw_name(&mut data, 3); // None

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".into(),
                "Outer".into(),
                "MyStruct".into(),
                "None".into(),
                "Inner".into(),
                "StructProperty".into(),
                "NoSuchStruct".into(),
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
    // The outer struct decoded (its block closed), the inner value did not.
    assert_eq!(
        analysis.exports[0].property_status,
        Some(PropertyDecodeStatus::Complete)
    );
    let nested = analysis
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "property_value_fallback")
        .unwrap_or_else(|| panic!("nested fallback not reported: {:#?}", analysis.diagnostics));
    assert_eq!(nested.path, "/exports/1/properties/Outer/properties/Inner");
    assert_eq!(analysis.status, AnalysisStatus::Partial);
    let tagged = analysis
        .capabilities
        .iter()
        .find(|capability| capability.kind == CapabilityKind::TaggedProperties)
        .expect("tagged-property capability");
    assert_eq!(tagged.status, AnalysisStatus::Partial);
    assert!(
        tagged
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("1 property value(s) retained opaque")),
        "{tagged:#?}"
    );
    let region = analysis
        .known_opaque
        .iter()
        .find(|region| region.kind == KnownOpaqueKind::PropertyValue)
        .expect("opaque property value region");
    assert_eq!(region.path, "/exports/1/properties/Outer/Inner");
    // Nothing in the report is a ghost region manufactured from a diagnostic.
    assert_eq!(
        analysis.coverage.known_opaque_regions, 1,
        "{:#?}",
        analysis.known_opaque
    );
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
}

#[test]
fn opaque_elements_of_a_static_array_are_separate_regions() {
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    // `Arr` is a static array of two elements, each a struct with no native
    // decoder whose 4 payload bytes are not a tagged block.
    let mut data = Vec::new();
    for index in 0..2 {
        push_raw_name(&mut data, 1); // Arr
        push_raw_name(&mut data, 2); // StructProperty
        push_i32(&mut data, 4); // size
        push_i32(&mut data, index); // ArrayIndex
        push_raw_name(&mut data, 4); // struct name NoSuchStruct
        push_guid(&mut data, 0, 0, 0, 0);
        push_legacy_tag_tail(&mut data, 1009);
        data.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    }
    push_raw_name(&mut data, 3); // None
    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: ["Obj", "Arr", "StructProperty", "None", "NoSuchStruct"]
                .map(String::from)
                .to_vec(),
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

    let mut paths: Vec<&str> = analysis
        .known_opaque
        .iter()
        .filter(|region| region.kind == KnownOpaqueKind::PropertyValue)
        .map(|region| region.path.as_str())
        .collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        ["/exports/1/properties/Arr", "/exports/1/properties/Arr[1]"],
        "{:#?}",
        analysis.known_opaque
    );
    assert_eq!(analysis.coverage.known_opaque_regions, 2);
    assert_eq!(analysis.coverage.opaque_value_bytes, 8);
}
/// `URigVMLink::Serialize` writes two FStrings and never a tagged block. The link
/// decoder owns that export; the tagged-property decoder must not run on it
/// afterwards and report the FStrings as a payload that "does not start with a
/// tagged property block".
#[test]
fn rigvm_link_exports_are_not_run_through_the_tagged_property_decoder() {
    let base = Package::parse(&build_minimal_package_with_version(1007, 5, 1)).unwrap();
    let mut data = Vec::new();
    push_fstring(&mut data, "Source.ExecuteContext");
    push_fstring(&mut data, "Target.ExecuteContext");

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "/Script/RigVMDeveloper".into(),
                "RigVMLink".into(),
                "Package".into(),
                "Class".into(),
                "RigVMLink_0".into(),
            ],
        },
        imports: vec![test_import(2, 0, 0, 0), test_import(3, 1, -1, 0)],
        exports: vec![crate::object::ObjectExport {
            class_index: PackageIndex(-2),
            ..test_export(4, data.len() as i64, 0, 0)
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
        "/Script/RigVMDeveloper.RigVMLink"
    );
    assert!(
        analysis.diagnostics.is_empty(),
        "{:#?}",
        analysis.diagnostics
    );
    assert_eq!(analysis.exports[0].property_status, None);
    assert_eq!(analysis.coverage.property_exports_total, 0);
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert!(
        analysis.known_opaque.is_empty(),
        "{:#?}",
        analysis.known_opaque
    );
    assert_eq!(analysis.status, AnalysisStatus::Complete);
}

/// A `*Node` export owned by a `*Graph` export that no node rule claims is the
/// shape a missing entry in the node-class list takes. It must be reported, not
/// filed silently as class payload with the graph still `complete`.
#[test]
fn an_unrecognized_node_under_a_graph_is_reported() {
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    let mut data = Vec::new();
    push_raw_name(&mut data, 3); // graph export: empty tagged block
    let graph_len = data.len() as i64;
    let node_start = data.len();
    push_raw_name(&mut data, 3); // node export: empty tagged block
    data.extend_from_slice(&[0u8; 4]); // and whatever else it wrote

    let mut node = test_export(6, (data.len() - node_start) as i64, 0, 0);
    node.serial_offset = node_start as i64;
    node.class_index = PackageIndex(-3);
    node.outer_index = PackageIndex(1);
    let mut graph = test_export(5, graph_len, 0, 0);
    graph.class_index = PackageIndex(-2);
    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "/Script/SomePlugin".into(), // 0
                "SomeGraph".into(),          // 1
                "SomeNode".into(),           // 2
                "None".into(),               // 3
                "Class".into(),              // 4
                "Graph_0".into(),            // 5
                "Node_0".into(),             // 6
                "Package".into(),            // 7
            ],
        },
        imports: vec![
            test_import(7, 0, 0, 0),
            test_import(4, 1, -1, 0),
            test_import(4, 2, -1, 0),
        ],
        exports: vec![graph, node],
        soft_object_paths: Vec::new(),
        soft_object_path_error: None,
        soft_package_references: Vec::new(),
        soft_package_reference_error: None,
        package_metadata: None,
        package_metadata_error: None,
        dependency_flags: None,
        dependency_flags_error: None,
    };

    let analysis = analyze_package(&package, &data, AssetView::Logic);
    let diagnostic = analysis
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "graph_node_class_unrecognized")
        .unwrap_or_else(|| panic!("{:#?}", analysis.diagnostics));
    assert_eq!(diagnostic.path, "/exports/2/pins");
    assert_eq!(analysis.status, AnalysisStatus::Partial);
}

/// Byte conservation is computed from the spans each decoder actually claimed.
/// When the tag loop stops early and the pin decoder starts at the declared
/// property end, the bytes in between were consumed by nobody: they are reported
/// as a decoder gap and counted as unattributed, not silently as decoded.
#[test]
fn bytes_between_decoders_are_a_visible_gap_not_decoded_bytes() {
    use crate::object::{ObjectImport, PackageIndex};
    use crate::reader::RawName;

    let mut package = Package::parse(&build_minimal_package()).unwrap();
    package.summary.custom_versions = modern_custom_versions();
    package.names = NameMap {
        names: vec![
            "MyPin".into(),
            "exec".into(),
            "None".into(),
            "K2Node_CallFunction".into(),
            "Node".into(),
            "bEnabled".into(),
            "BoolProperty".into(),
        ],
    };
    package.imports = vec![ObjectImport {
        class_package: RawName {
            index: 3,
            number: 0,
        },
        class_name: RawName {
            index: 3,
            number: 0,
        },
        outer_index: PackageIndex(0),
        object_name: RawName {
            index: 3,
            number: 0,
        },
        package_name: None,
    }];
    let mut data = Vec::new();
    data.push(0); // object serialization control
    push_raw_name(&mut data, 5); // bEnabled
    push_raw_name(&mut data, 6); // BoolProperty
    push_i32(&mut data, 0); // no type parameters
    push_i32(&mut data, 0); // size
    data.push(0x10); // flags: BoolVal = true
    let loop_stops_at = data.len();
    push_raw_name(&mut data, 5); // a second tag whose type name cannot be read
    push_raw_name(&mut data, 99); // name index out of range
    data.extend_from_slice(&[0xCC; 6]); // bytes UE's declared range still covers
    let declared_property_end = data.len();
    push_i32(&mut data, 1); // UObject guid present
    push_guid(&mut data, 9, 8, 7, 6);
    push_i32(&mut data, 1); // pin count
    push_i32(&mut data, 0);
    push_i32(&mut data, 3);
    push_guid(&mut data, 1, 2, 3, 4);
    push_i32(&mut data, 3);
    push_guid(&mut data, 1, 2, 3, 4);
    push_raw_name(&mut data, 0);
    push_fstring(&mut data, "");
    data.push(1);
    push_minimal_pin_type(&mut data, 1, 2);
    push_fstring(&mut data, "");
    push_fstring(&mut data, "");
    push_i32(&mut data, 0);
    push_empty_ftext(&mut data);
    push_i32(&mut data, 0);
    push_i32(&mut data, 0);
    push_i32(&mut data, 1);
    push_i32(&mut data, 1);

    let mut export = test_export(4, data.len() as i64, 0, declared_property_end as i64);
    export.class_index = PackageIndex(-1);
    package.exports = vec![export];

    let analysis = analyze_package(&package, &data, AssetView::Full);
    assert_eq!(
        analysis.exports[0].property_status,
        Some(PropertyDecodeStatus::FailedAfterEntries)
    );
    assert_eq!(
        analysis.coverage.pins_decoded, 1,
        "{:#?}",
        analysis.diagnostics
    );
    let gap = analysis
        .known_opaque
        .iter()
        .find(|region| region.kind == KnownOpaqueKind::DecoderGap)
        .unwrap_or_else(|| panic!("no decoder gap: {:#?}", analysis.known_opaque));
    let range = gap.byte_range.as_ref().unwrap();
    assert_eq!(range.start, loop_stops_at as u64);
    assert_eq!(range.end, declared_property_end as u64);
    assert_eq!(
        analysis.coverage.unattributed_tail_bytes,
        (declared_property_end - loop_stops_at) as u64
    );
    assert_eq!(analysis.coverage.class_payload_bytes, 0);
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.status, AnalysisStatus::Partial);
}

#[test]
fn pre_and_post_script_regions_are_classified_with_zero_unclassified() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let mut data = Vec::new();
    data.extend_from_slice(&[0x11u8; 8]); // pre-script region (before the tagged block)
    let tagged_start = data.len();
    data.push(0); // object property serialization control
    push_raw_name(&mut data, 1); // Value
    push_raw_name(&mut data, 2); // IntProperty
    push_i32(&mut data, 0); // complete type-name parameter count
    push_i32(&mut data, 4); // value size
    data.push(0); // property tag flags
    push_i32(&mut data, 42);
    push_raw_name(&mut data, 3); // None
    let tagged_end = data.len();
    data.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]); // post-property tail

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".into(),
                "Value".into(),
                "IntProperty".into(),
                "None".into(),
            ],
        },
        imports: Vec::new(),
        exports: vec![test_export(
            0,
            data.len() as i64,
            tagged_start as i64,
            tagged_end as i64,
        )],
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
    assert!(analysis.diagnostics.is_empty());
    assert_eq!(analysis.status, AnalysisStatus::Complete);
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.coverage.export_bytes_total, data.len() as u64);
    assert_eq!(analysis.coverage.opaque_bytes, 12);
    assert_eq!(analysis.coverage.known_opaque_regions, 2);

    let pre = analysis
        .known_opaque
        .iter()
        .find(|region| region.kind == KnownOpaqueKind::PreScriptRegion)
        .expect("pre-script region is classified");
    let pre_range = pre.byte_range.as_ref().unwrap();
    assert_eq!(pre_range.start, 0);
    assert_eq!(pre_range.size, tagged_start as u64);

    let post = analysis
        .known_opaque
        .iter()
        .find(|region| region.kind == KnownOpaqueKind::PostPropertyTail)
        .expect("post-property tail is classified");
    let post_range = post.byte_range.as_ref().unwrap();
    assert_eq!(post_range.end, data.len() as u64);
    assert_eq!(post_range.size, 4);

    assert!(matches!(
        analysis.exports[0].properties[0].value,
        DecodedValue::Integer(42)
    ));
}

#[test]
fn non_tagged_payload_is_classified_as_one_opaque_region() {
    // Below SCRIPT_SERIALIZATION_OFFSET the export table cannot say whether a
    // tagged block exists, so the decoder has to find out from the bytes.
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    let data = vec![0, 1, 2, 3, 4]; // not a decodable tagged-property layout

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec!["Obj".into()],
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
    // A non-tagged payload decodes nothing; the whole window must surface as one
    // classified opaque region and the tagged-property capability is partial.
    assert_eq!(analysis.status, AnalysisStatus::Partial);
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.coverage.export_bytes_total, data.len() as u64);
    assert_eq!(analysis.coverage.known_opaque_regions, 1);
    assert_eq!(
        analysis.known_opaque[0].kind,
        KnownOpaqueKind::PostPropertyTail
    );
    let range = analysis.known_opaque[0].byte_range.as_ref().unwrap();
    assert_eq!(range.start, 0);
    assert_eq!(range.size, data.len() as u64);
}

#[test]
fn parse_coverage_add_assign_doubles_every_serialized_field() {
    // A full struct literal forces every field to be named here, and the
    // AddAssign impl destructures every field, so a new coverage field cannot be
    // added without updating both -- drift is a compile error, not a silent gap.
    let base = ParseCoverage {
        bytes_total: 1,
        export_bytes_total: 2,
        exports_total: 3,
        exports_analyzed: 4,
        property_exports_total: 5,
        property_exports_complete: 6,
        property_exports_not_tagged: 7,
        property_exports_failed: 8,
        property_exports_native_only: 49,
        properties_decoded: 9,
        graph_nodes_total: 10,
        graph_nodes_decoded: 11,
        pins_decoded: 12,
        graph_edges_decoded: 13,
        rigvm_graphs_total: 14,
        rigvm_graphs_decoded: 15,
        rigvm_nodes_total: 16,
        rigvm_nodes_decoded: 17,
        rigvm_pins_total: 18,
        rigvm_pins_decoded: 19,
        rigvm_links_total: 20,
        rigvm_links_decoded: 21,
        pcg_graphs_total: 22,
        pcg_graphs_decoded: 23,
        pcg_nodes_total: 24,
        pcg_nodes_decoded: 25,
        pcg_pins_total: 26,
        pcg_pins_decoded: 27,
        pcg_edges_total: 28,
        pcg_edges_decoded: 29,
        state_tree_graphs_total: 30,
        state_tree_graphs_decoded: 31,
        state_tree_states_total: 32,
        state_tree_states_decoded: 33,
        state_tree_tasks_decoded: 34,
        state_tree_conditions_decoded: 35,
        state_tree_transitions_decoded: 36,
        script_structs_total: 37,
        script_structs_decoded: 38,
        script_properties_decoded: 39,
        script_bytecode_bytes: 40,
        script_expressions_decoded: 41,
        known_opaque_regions: 42,
        opaque_bytes: 43,
        opaque_value_bytes: 50,
        class_payload_bytes: 44,
        unattributed_tail_bytes: 45,
        unclassified_bytes: 46,
        diagnostic_errors: 47,
        diagnostic_warnings: 48,
    };

    let mut doubled = base.clone();
    doubled += &base;

    let base_map = serde_json_crate::to_value(&base).unwrap();
    let doubled_map = serde_json_crate::to_value(&doubled).unwrap();
    let base_obj = base_map.as_object().unwrap();
    let doubled_obj = doubled_map.as_object().unwrap();
    assert_eq!(
        base_obj.len(),
        50,
        "every coverage field must be non-zero here"
    );
    for (key, value) in base_obj {
        let single = value.as_u64().unwrap();
        let summed = doubled_obj
            .get(key)
            .and_then(serde_json_crate::Value::as_u64)
            .unwrap_or_else(|| panic!("field {key} was dropped by AddAssign"));
        assert_eq!(summed, single * 2, "field {key} was not summed");
    }
}

#[test]
fn object_guid_after_tagged_properties_is_decoded() {
    let base = Package::parse(&build_minimal_package()).unwrap();

    // Case 1: PossiblySerializeObjectGuid flag set, followed by a real FGuid.
    let mut data = Vec::new();
    data.push(0); // object property serialization control
    push_raw_name(&mut data, 1); // Value
    push_raw_name(&mut data, 2); // IntProperty
    push_i32(&mut data, 0);
    push_i32(&mut data, 4);
    data.push(0);
    push_i32(&mut data, 42);
    push_raw_name(&mut data, 3); // None
    let tagged_end = data.len();
    push_i32(&mut data, 1); // bSerializeGuid = true
    data.extend_from_slice(&[0x01, 0, 0, 0, 0x02, 0, 0, 0, 0x03, 0, 0, 0, 0x04, 0, 0, 0]); // 16-byte FGuid

    let names = || NameMap {
        names: vec![
            "Obj".into(),
            "Value".into(),
            "IntProperty".into(),
            "None".into(),
        ],
    };
    let package = Package {
        summary: base.summary.clone(),
        names: names(),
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
    let analysis = analyze_package(&package, &data, AssetView::Full);
    assert_eq!(analysis.status, AnalysisStatus::Complete);
    assert!(analysis.exports[0].object_guid.is_some());
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert!(analysis.known_opaque.is_empty());

    // Case 2: the flag is clear, so no GUID is recorded and only the flag byte is
    // consumed; the trailing bytes remain a classified opaque tail.
    let mut data = Vec::new();
    data.push(0);
    push_raw_name(&mut data, 1);
    push_raw_name(&mut data, 2);
    push_i32(&mut data, 0);
    push_i32(&mut data, 4);
    data.push(0);
    push_i32(&mut data, 42);
    push_raw_name(&mut data, 3);
    let tagged_end = data.len();
    push_i32(&mut data, 0); // bSerializeGuid = false
    data.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]); // bulk tail

    let package = Package {
        summary: base.summary,
        names: names(),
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
    let analysis = analyze_package(&package, &data, AssetView::Full);
    assert!(analysis.exports[0].object_guid.is_none());
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.coverage.known_opaque_regions, 1);
    assert_eq!(
        analysis.known_opaque[0].byte_range.as_ref().unwrap().size,
        4
    );
}

/// Builds an export payload of one IntProperty plus a `None` terminator, then
/// whatever `tail` the caller wants after the tagged-property block. Returns the
/// bytes and the offset where the property block ends.
/// The object serialization-control byte exists only from
/// `PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION`, and the tag layout is
/// legacy below `PROPERTY_TAG_COMPLETE_TYPE_NAME`.
fn export_with_property_tail_at(file_version_ue5: i32, tail: &[u8]) -> (Vec<u8>, usize) {
    let mut data = Vec::new();
    if file_version_ue5 >= crate::version::ue5::PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION
    {
        data.push(0); // object property serialization control
    }
    if file_version_ue5 >= crate::version::ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME {
        push_raw_name(&mut data, 1); // Value
        push_raw_name(&mut data, 2); // IntProperty
        push_i32(&mut data, 0);
        push_i32(&mut data, 4);
        data.push(0);
    } else {
        push_legacy_tag_header(&mut data, 1, 2, 4);
        push_legacy_tag_tail(&mut data, file_version_ue5);
    }
    push_i32(&mut data, 42);
    push_raw_name(&mut data, 3); // None
    let tagged_end = data.len();
    data.extend_from_slice(tail);
    (data, tagged_end)
}

fn guid_tail_names() -> NameMap {
    NameMap {
        names: vec![
            "Obj".into(),
            "Value".into(),
            "IntProperty".into(),
            "None".into(),
        ],
    }
}

/// `UObject::Serialize` writes `PossiblySerializeObjectGuid` right after
/// `SerializeScriptProperties` returns (Obj.cpp), *before* any subclass override
/// appends its own data. So a real GUID need not land on the export end, and the
/// flag must be read whether or not UE declared an explicit property range —
/// packages before `SCRIPT_SERIALIZATION_OFFSET` have none, and there
/// `property_end` is just `serial_end` and carries no information about where the
/// property block closed.
#[test]
fn object_guid_is_read_after_the_property_block_in_both_window_shapes() {
    let mut tail = Vec::new();
    push_i32(&mut tail, 1); // bSerializeObjectGuid = true
    tail.extend_from_slice(&[0x01, 0, 0, 0, 0x02, 0, 0, 0, 0x03, 0, 0, 0, 0x04, 0, 0, 0]);
    tail.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]); // subclass Serialize payload

    for (label, file_version_ue5) in [
        (
            "declared property range",
            crate::version::ue5::AUTOMATIC_VERSION,
        ),
        (
            "no declared property range",
            crate::version::ue5::SCRIPT_SERIALIZATION_OFFSET - 1,
        ),
    ] {
        let base =
            Package::parse(&build_minimal_package_with_version(file_version_ue5, 5, 3)).unwrap();
        let (data, tagged_end) = export_with_property_tail_at(file_version_ue5, &tail);
        let script_end = if file_version_ue5 >= crate::version::ue5::SCRIPT_SERIALIZATION_OFFSET {
            tagged_end as i64
        } else {
            0
        };
        let package = Package {
            summary: base.summary.clone(),
            names: guid_tail_names(),
            imports: Vec::new(),
            exports: vec![test_export(0, data.len() as i64, 0, script_end)],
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
            analysis.exports[0].object_guid.as_deref(),
            Some("00000001000000020000000300000004"),
            "{label}"
        );
        assert_eq!(analysis.coverage.unclassified_bytes, 0, "{label}");
        // Only the 4 bytes after the GUID stay opaque.
        assert_eq!(analysis.coverage.known_opaque_regions, 1, "{label}");
        assert_eq!(
            analysis.known_opaque[0].byte_range.as_ref().unwrap().size,
            4,
            "{label}"
        );
    }
}

/// `TryEnterField` emits `FArchive::SerializeBool`, which writes exactly 0 or 1.
/// Any other leading value means the property block did not end where the decoder
/// thinks it did, so the tail must stay classified opaque instead of being
/// consumed as a presence flag.
#[test]
fn a_tail_whose_flag_is_not_a_serialized_bool_stays_opaque() {
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    let mut tail = Vec::new();
    push_i32(&mut tail, 0x4433_2211); // not 0 or 1
    tail.extend_from_slice(&[0x55, 0x66, 0x77, 0x88]);
    let (data, _) = export_with_property_tail_at(1009, &tail);

    let package = Package {
        summary: base.summary,
        names: guid_tail_names(),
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
    assert!(analysis.exports[0].object_guid.is_none());
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    // The whole 8-byte tail stays one classified opaque region.
    assert_eq!(analysis.coverage.known_opaque_regions, 1);
    assert_eq!(
        analysis.known_opaque[0].byte_range.as_ref().unwrap().size,
        8
    );
}

/// A cleared flag consumes only its four bytes; whatever a subclass `Serialize`
/// wrote after it stays classified opaque.
#[test]
fn a_cleared_guid_flag_is_consumed_without_a_declared_property_range() {
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    let mut tail = Vec::new();
    push_i32(&mut tail, 0); // bSerializeObjectGuid = false
    tail.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    let (data, _) = export_with_property_tail_at(1009, &tail);

    let package = Package {
        summary: base.summary,
        names: guid_tail_names(),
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
    assert!(analysis.exports[0].object_guid.is_none());
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.coverage.known_opaque_regions, 1);
    assert_eq!(
        analysis.known_opaque[0].byte_range.as_ref().unwrap().size,
        4
    );
}

/// A four-byte cleared flag that fills the tail exactly leaves no opaque region:
/// this is the common case that used to be reported as a false 4-byte opaque tail
/// on every plain UObject export.
#[test]
fn a_cleared_guid_flag_that_ends_the_export_leaves_no_opaque_tail() {
    let base = Package::parse(&build_minimal_package_with_version(1009, 5, 3)).unwrap();
    let mut tail = Vec::new();
    push_i32(&mut tail, 0);
    let (data, _) = export_with_property_tail_at(1009, &tail);

    let package = Package {
        summary: base.summary,
        names: guid_tail_names(),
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
    assert_eq!(analysis.status, AnalysisStatus::Complete);
    assert!(analysis.exports[0].object_guid.is_none());
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
    assert_eq!(analysis.coverage.known_opaque_regions, 0);
    assert!(analysis.known_opaque.is_empty());
}

#[test]
fn overridable_serialization_is_declared_unsupported() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let mut data = Vec::new();
    data.push(0x02); // EClassSerializationControlExtension: OverridableSerialization
    data.push(0x00); // EOverriddenPropertyOperation
    push_raw_name(&mut data, 1); // Value
    push_raw_name(&mut data, 2); // IntProperty
    push_i32(&mut data, 0);
    push_i32(&mut data, 4);
    data.push(0);
    push_i32(&mut data, 42);
    push_raw_name(&mut data, 3); // None

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".into(),
                "Value".into(),
                "IntProperty".into(),
                "None".into(),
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
    // The control byte's overridable bit downgrades tagged properties instead of
    // decoding the unsupported container layout as if it were normal.
    assert_eq!(analysis.status, AnalysisStatus::Partial);
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "overridable_serialization_unsupported")
    );
    let tagged = analysis
        .capabilities
        .iter()
        .find(|c| c.kind == CapabilityKind::TaggedProperties)
        .expect("tagged-property capability is present");
    assert_eq!(tagged.status, AnalysisStatus::Partial);
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
}

#[test]
fn future_file_version_is_reported_as_unsupported() {
    let mut package = Package::parse(&build_minimal_package()).unwrap();
    package.summary.file_version_ue5 = crate::version::ue5::IMPORT_TYPE_HIERARCHIES + 1;
    let analysis = analyze_package(&package, &build_minimal_package(), AssetView::Summary);
    assert_eq!(analysis.status, AnalysisStatus::Unsupported);
}

#[test]
fn every_supported_file_version_analyses_as_complete() {
    for (fv, major, minor) in [
        (1000, 5, 0),
        (1004, 5, 0),
        (1008, 5, 1),
        (1009, 5, 3),
        (1012, 5, 4),
        (1017, 5, 6),
        (1018, 5, 8),
    ] {
        let bytes = build_minimal_package_with_version(fv, major, minor);
        let package = Package::parse(&bytes).unwrap();
        let analysis = analyze_package(&package, &bytes, AssetView::Summary);
        assert_eq!(analysis.status, AnalysisStatus::Complete, "{fv}");
        assert!(analysis.diagnostics.is_empty(), "{fv}");
    }
}
#[test]
fn references_view_includes_typed_imports_without_decoding_exports() {
    let mut package = Package::parse(&build_minimal_package()).unwrap();
    package.names = NameMap {
        names: vec![
            "/Script/CoreUObject".into(),
            "Package".into(),
            "/Game/Foo".into(),
        ],
    };
    package.imports = vec![ObjectImport {
        class_package: raw_name(0),
        class_name: raw_name(1),
        outer_index: PackageIndex(0),
        object_name: raw_name(2),
        package_name: None,
    }];
    let bytes = build_minimal_package();

    let summary = analyze_package(&package, &bytes, AssetView::Summary);
    assert!(summary.imports.is_empty());
    assert!(summary.references.assets.is_empty());

    let references = analyze_package(&package, &bytes, AssetView::References);
    assert_eq!(references.coverage.exports_analyzed, 0);
    assert_eq!(references.references.assets, vec!["/Game/Foo"]);
    assert_eq!(references.imports.len(), 1);
    assert_eq!(references.imports[0].index, -1);
    assert_eq!(references.imports[0].class, "Package");
    assert_eq!(references.imports[0].name, "/Game/Foo");
}

fn raw_name(index: i32) -> crate::reader::RawName {
    crate::reader::RawName { index, number: 0 }
}

#[test]
fn rigvm_edgraph_mirrors_are_excluded_from_edgraph_coverage_when_model_exists() {
    use crate::object::{ObjectImport, PackageIndex};

    let header = build_minimal_package();
    let mut package = Package::parse(&header).unwrap();
    package.names = NameMap {
        names: vec![
            "MyPin".into(),
            "exec".into(),
            "None".into(),
            "RigVMGraph".into(),
            "RigVMEdGraphNode".into(),
            "/Script/RigVMDeveloper".into(),
            "/Script/RigVMEditor".into(),
            "Model".into(),
            "Mirror".into(),
        ],
    };
    package.imports = vec![
        ObjectImport {
            class_package: raw_name(5),
            class_name: raw_name(5),
            outer_index: PackageIndex(0),
            object_name: raw_name(5),
            package_name: None,
        },
        ObjectImport {
            class_package: raw_name(5),
            class_name: raw_name(3),
            outer_index: PackageIndex(-1),
            object_name: raw_name(3),
            package_name: None,
        },
        ObjectImport {
            class_package: raw_name(6),
            class_name: raw_name(6),
            outer_index: PackageIndex(0),
            object_name: raw_name(6),
            package_name: None,
        },
        ObjectImport {
            class_package: raw_name(6),
            class_name: raw_name(4),
            outer_index: PackageIndex(-3),
            object_name: raw_name(4),
            package_name: None,
        },
    ];

    let mut data = Vec::new();
    data.push(0); // object control
    push_raw_name(&mut data, 2); // None
    let property_end = data.len();
    push_i32(&mut data, 0);
    push_i32(&mut data, 1);
    push_i32(&mut data, 0);
    push_i32(&mut data, 3);
    push_guid(&mut data, 1, 2, 3, 4);
    push_i32(&mut data, 3);
    push_guid(&mut data, 1, 2, 3, 4);
    push_raw_name(&mut data, 0);
    push_fstring(&mut data, "");
    data.push(1);
    push_raw_name(&mut data, 1);
    push_raw_name(&mut data, 2);
    push_i32(&mut data, 0);
    data.push(0);
    push_i32(&mut data, 0);
    push_i32(&mut data, 0);
    push_i32(&mut data, 0);
    push_raw_name(&mut data, 2);
    push_guid(&mut data, 0, 0, 0, 0);
    push_i32(&mut data, 0);
    push_fstring(&mut data, "");
    push_fstring(&mut data, "");
    push_i32(&mut data, 0);
    push_empty_ftext(&mut data);
    push_i32(&mut data, 0);
    push_i32(&mut data, 0);
    push_i32(&mut data, 1);
    push_i32(&mut data, 1);

    let mut model = test_export(7, 0, 0, 0);
    model.class_index = PackageIndex(-2);
    let mut mirror = test_export(8, data.len() as i64, 0, property_end as i64);
    mirror.class_index = PackageIndex(-4);
    package.exports = vec![model, mirror];

    let analysis = analyze_package(&package, &data, AssetView::Logic);
    assert_eq!(
        analysis.coverage.graph_nodes_total, 0,
        "RigVMEdGraphNode must not count toward EdGraph coverage when a RigVM model exists"
    );
    assert_eq!(analysis.coverage.pins_decoded, 0);
    assert!(analysis.graphs.is_empty());
}

/// A property whose value falls back is one value-level opaque region covering
/// exactly the value window. Its bytes sit inside the property's own span, so
/// they are totalled in `opaque_value_bytes` and never in `opaque_bytes`, which
/// only counts the regions that partition export bytes.
#[test]
fn a_fallback_property_value_is_a_value_level_region_over_its_window() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let mut data = Vec::new();
    data.push(0); // object property serialization control
    push_raw_name(&mut data, 1); // Nums
    push_raw_name(&mut data, 2); // ArrayProperty
    push_i32(&mut data, 1); // one type parameter
    push_raw_name(&mut data, 3); // IntProperty
    push_i32(&mut data, 0);
    push_i32(&mut data, 4); // value is only the array count
    data.push(0); // property tag flags
    let value_start = data.len() as u64;
    push_i32(&mut data, 1_000_001); // count no window can satisfy
    push_raw_name(&mut data, 4); // None
    let tagged_end = data.len();

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".into(),
                "Nums".into(),
                "ArrayProperty".into(),
                "IntProperty".into(),
                "None".into(),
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

    let analysis = analyze_package(&package, &data, AssetView::Full);

    let regions: Vec<_> = analysis
        .known_opaque
        .iter()
        .filter(|region| region.kind == KnownOpaqueKind::PropertyValue)
        .collect();
    assert_eq!(regions.len(), 1, "{:#?}", analysis.known_opaque);
    let region = regions[0];
    assert_eq!(region.path, "/exports/1/properties/Nums");
    assert_eq!(
        region.reason,
        OpaqueReason::UndecodedValue.description(),
        "the reason must be the fixed sentence, not per-value text"
    );
    let range = region
        .byte_range
        .as_ref()
        .expect("value regions have a range");
    assert_eq!(
        (range.start, range.end, range.size),
        (value_start, value_start + 4, 4)
    );
    assert_eq!(range.preview, "41420f00");

    assert_eq!(analysis.coverage.opaque_value_bytes, 4);
    assert_eq!(analysis.coverage.opaque_bytes, 0);
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
}

/// A property bag that stays opaque is reported once, at its `serialized_data`
/// node: the adapter's PropertyBag gap and the generic value walk must agree on
/// that path or the dedupe leaves the same bytes counted twice.
#[test]
fn a_property_bag_fallback_is_one_region_at_serialized_data() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let mut data = Vec::new();
    data.push(0); // object property serialization control
    push_raw_name(&mut data, 1); // Bag
    push_raw_name(&mut data, 2); // StructProperty
    push_i32(&mut data, 1); // one type parameter
    push_raw_name(&mut data, 3); // InstancedPropertyBag
    push_i32(&mut data, 0);
    push_i32(&mut data, 9); // legacy version byte + bHasData + 4 undecodable bytes
    data.push(0x08); // HasBinaryOrNativeSerialize
    data.push(0); // obsolete inline EVersion (custom version absent)
    push_i32(&mut data, 1); // bHasData
    data.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    push_raw_name(&mut data, 4); // None
    let tagged_end = data.len();

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".into(),
                "Bag".into(),
                "StructProperty".into(),
                "InstancedPropertyBag".into(),
                "None".into(),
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

    let analysis = analyze_package(&package, &data, AssetView::Full);

    let regions: Vec<_> = analysis
        .known_opaque
        .iter()
        .filter(|region| region.kind == KnownOpaqueKind::PropertyValue)
        .collect();
    assert_eq!(regions.len(), 1, "{:#?}", analysis.known_opaque);
    assert_eq!(regions[0].path, "/exports/1/properties/Bag/serialized_data");
    assert_eq!(
        regions[0].type_name.as_deref(),
        Some("InstancedPropertyBag")
    );
    assert_eq!(
        regions[0].reason,
        OpaqueReason::RegistryDependentPayload.description()
    );
    assert_eq!(regions[0].byte_range.as_ref().unwrap().size, 4);
    assert_eq!(analysis.coverage.opaque_value_bytes, 4);
}

/// A value that stops short of its declared window keeps its decoded evidence,
/// but the capability that asked for complete properties cannot call itself
/// complete while bytes of the window went unread.
#[test]
fn an_incomplete_property_value_downgrades_the_tagged_properties_capability() {
    let base = Package::parse(&build_minimal_package()).unwrap();
    let mut data = Vec::new();
    data.push(0); // object property serialization control
    push_raw_name(&mut data, 1); // Value
    push_raw_name(&mut data, 2); // IntProperty
    push_i32(&mut data, 0);
    push_i32(&mut data, 8); // declared size: twice what an int32 reads
    data.push(0);
    push_i32(&mut data, 42);
    push_i32(&mut data, 0);
    push_raw_name(&mut data, 3); // None
    let tagged_end = data.len();

    let package = Package {
        summary: base.summary,
        names: NameMap {
            names: vec![
                "Obj".into(),
                "Value".into(),
                "IntProperty".into(),
                "None".into(),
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

    let analysis = analyze_package(&package, &data, AssetView::Full);

    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "property_value_incomplete"),
        "{:#?}",
        analysis.diagnostics
    );
    let tagged = analysis
        .capabilities
        .iter()
        .find(|capability| capability.kind == CapabilityKind::TaggedProperties)
        .expect("tagged-property capability");
    assert_eq!(tagged.status, AnalysisStatus::Partial);
    assert!(
        tagged
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("1 property value(s) left bytes undecoded")),
        "{tagged:#?}"
    );
    assert_eq!(analysis.status, AnalysisStatus::Partial);
}
