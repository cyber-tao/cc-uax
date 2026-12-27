//! Whole-package tests: bytes go through `PackageView::parse` — summary, name,
//! import and export tables, export windows — and out through `analyze`, so a
//! header-offset or table-width mistake shows up here rather than being hidden
//! by a hand-assembled `Package`.

use super::common::*;
use crate::model::{
    AnalysisStatus, AssetView, KnownOpaqueKind, OpaqueReason, PropertyDecodeStatus,
};
use crate::version::ue5;
use crate::{CapabilityKind, PackageView};

/// A payload of one legacy or complete-layout `IntProperty` and a `None`
/// terminator (with the control byte from 1011), then the object GUID flag.
fn int_property_payload(builder: &mut PackageBuilder, value: i32) -> (Vec<u8>, (u64, u64)) {
    let fv = builder.file_version_ue5;
    let name = builder.name("Value") as i32;
    let ty = builder.name("IntProperty") as i32;
    let none = builder.name("None") as i32;
    let mut data = Vec::new();
    if fv >= ue5::PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION {
        data.push(0);
    }
    if fv >= ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME {
        push_raw_name(&mut data, name);
        push_raw_name(&mut data, ty);
        push_i32(&mut data, 0);
        push_i32(&mut data, 4);
        data.push(0);
    } else {
        push_legacy_tag_header(&mut data, name, ty, 4);
        push_legacy_tag_tail(&mut data, fv);
    }
    push_i32(&mut data, value);
    push_raw_name(&mut data, none);
    let block = (0, data.len() as u64);
    push_i32(&mut data, 0); // PossiblySerializeObjectGuid: absent
    (data, block)
}

/// Every release's `FileVersionUE5` (per that release's ObjectVersion.h) plus
/// the gate thresholds that change a table or export-row layout, each at
/// threshold-1 and threshold.
fn versions_under_test() -> Vec<(i32, (u16, u16))> {
    let mut versions = vec![
        (1004, (5, 0)),
        (1008, (5, 1)),
        (1009, (5, 3)),
        (1012, (5, 4)),
        (1013, (5, 5)),
        (1017, (5, 6)),
        (1018, (5, 8)),
        (ue5::AUTOMATIC_VERSION, (5, 9)),
    ];
    for gate in [
        ue5::OPTIONAL_RESOURCES,
        ue5::ADD_SOFTOBJECTPATH_LIST,
        ue5::SCRIPT_SERIALIZATION_OFFSET,
        ue5::PROPERTY_TAG_EXTENSION_AND_OVERRIDABLE_SERIALIZATION,
        ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME,
        ue5::REMOVE_OBJECT_EXPORT_PACKAGE_GUID,
        ue5::METADATA_SERIALIZATION_OFFSET,
        ue5::VERSE_CELLS,
        ue5::TRACK_OBJECT_EXPORT_IS_INHERITED,
        ue5::PACKAGE_SAVED_HASH,
        ue5::IMPORT_TYPE_HIERARCHIES,
    ] {
        for version in [gate - 1, gate] {
            if (ue5::INITIAL_VERSION..=ue5::AUTOMATIC_VERSION).contains(&version) {
                versions.push((version, (5, 6)));
            }
        }
    }
    versions.sort_unstable();
    versions.dedup();
    versions
}

#[test]
fn a_tagged_export_round_trips_through_every_version_gate() {
    for (fv, engine) in versions_under_test() {
        let mut builder = PackageBuilder::new(fv, engine);
        let actor = builder.script_class("/Script/Engine", "Actor");
        let (payload, block) = int_property_payload(&mut builder, 42);
        let object_name = builder.name("Actor_0");
        builder.exports.push(ExportSpec {
            class_index: actor,
            outer_index: 0,
            object_name,
            payload,
            script_range: Some(block),
        });
        let bytes = if engine == (5, 9) {
            builder.legacy_file_version = -9;
            builder.build_with_offset_table()
        } else {
            builder.build()
        };

        let view = PackageView::parse(&bytes)
            .unwrap_or_else(|error| panic!("FileVersionUE5={fv}: {error}"));
        let analysis = view.analyze(AssetView::Full);
        assert_eq!(analysis.summary.file_version_ue5, fv);
        if engine == (5, 9) {
            assert_eq!(analysis.summary.legacy_file_version, -9);
            assert_eq!(
                analysis.summary.saved_by_release().unwrap().to_string(),
                "5.9"
            );
        }
        assert_eq!(analysis.exports.len(), 1, "{fv}");
        let export = &analysis.exports[0];
        assert_eq!(export.class, "/Script/Engine.Actor", "{fv}");
        assert_eq!(export.name, "Actor_0", "{fv}");
        assert_eq!(
            export.property_status,
            Some(PropertyDecodeStatus::Complete),
            "{fv}: {:#?}",
            analysis.diagnostics
        );
        assert_eq!(export.properties[0].value.as_i64(), Some(42), "{fv}");
        assert!(
            analysis.diagnostics.is_empty(),
            "{fv}: {:#?}",
            analysis.diagnostics
        );
        assert_eq!(analysis.coverage.unclassified_bytes, 0, "{fv}");
        assert!(
            analysis.known_opaque.is_empty(),
            "{fv}: {:#?}",
            analysis.known_opaque
        );
        assert_eq!(analysis.status, AnalysisStatus::Complete, "{fv}");
        // The import that names the class is a script reference the tables record.
        assert!(
            analysis
                .references
                .scripts
                .iter()
                .any(|reference| reference == "/Script/Engine"),
            "{fv}: {:?}",
            analysis.references
        );
    }
}

#[test]
fn invalid_tag_and_value_names_never_become_complete_properties() {
    for version in [ue5::DATA_RESOURCES, ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME] {
        for field in ["tag", "type", "value"] {
            for (bad_index, bad_number) in [(999, 0), (0, -1)] {
                let mut builder = PackageBuilder::new(version, (5, 3));
                let actor = builder.script_class("/Script/Engine", "Actor");
                let name = builder.name("Test") as i32;
                let ty = builder.name("NameProperty") as i32;
                let none = builder.name("None") as i32;
                let mut payload = Vec::new();
                let append = |bytes: &mut Vec<u8>, label: &str, index: i32| {
                    if field == label {
                        push_i32(bytes, bad_index);
                        push_i32(bytes, bad_number);
                    } else {
                        push_raw_name(bytes, index);
                    }
                };
                let modern = version >= ue5::PROPERTY_TAG_COMPLETE_TYPE_NAME;
                if modern {
                    payload.push(0);
                }
                append(&mut payload, "tag", name);
                append(&mut payload, "type", ty);
                if modern {
                    push_i32(&mut payload, 0);
                    push_i32(&mut payload, 8);
                    payload.push(0);
                } else {
                    push_i32(&mut payload, 8);
                    push_i32(&mut payload, 0);
                    push_legacy_tag_tail(&mut payload, version);
                }
                append(&mut payload, "value", name);
                push_raw_name(&mut payload, none);
                let end = payload.len() as u64;
                push_i32(&mut payload, 0);
                let object_name = builder.name("Actor_0");
                builder.exports.push(ExportSpec {
                    class_index: actor,
                    outer_index: 0,
                    object_name,
                    payload,
                    script_range: Some((0, end)),
                });
                let bytes = builder.build();
                let view = PackageView::parse(&bytes).unwrap();
                for report in [view.analyze(AssetView::Full), view.analyze_for_index()] {
                    assert_eq!(report.status, AnalysisStatus::Partial, "{version} {field}");
                    assert!(!report.diagnostics.is_empty());
                    assert_eq!(report.coverage.unclassified_bytes, 0);
                    assert!(
                        report.exports[0]
                            .properties
                            .iter()
                            .all(|p| p.value.as_opaque().is_some())
                    );
                }
            }
        }
    }
}

#[test]
fn tag_only_properties_reject_nonempty_values_and_keep_the_next_tag_aligned() {
    for (ty, flag) in [("BoolProperty", 0x10), ("IntProperty", 0x20)] {
        let mut builder = PackageBuilder::new(ue5::AUTOMATIC_VERSION, (5, 9));
        let actor = builder.script_class("/Script/Engine", "Actor");
        let object_name = builder.name("Actor_0");
        let mut payload = vec![0];
        push_raw_name(&mut payload, builder.name("Broken") as i32);
        push_raw_name(&mut payload, builder.name(ty) as i32);
        push_i32(&mut payload, 0);
        push_i32(&mut payload, 4);
        payload.push(flag);
        push_i32(&mut payload, 123);
        let (next, _) = int_property_payload(&mut builder, 42);
        payload.extend_from_slice(&next[1..]);
        let end = payload.len() as u64 - 4;
        builder.exports.push(ExportSpec {
            class_index: actor,
            outer_index: 0,
            object_name,
            payload,
            script_range: Some((0, end)),
        });
        let bytes = builder.build();
        let report = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
        assert_eq!(report.status, AnalysisStatus::Partial);
        let props = &report.exports[0].properties;
        assert_eq!(props[0].value.as_opaque().unwrap().byte_range.size, 4);
        assert_eq!(props[1].value, 42);
        assert_eq!(report.coverage.unclassified_bytes, 0);
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "property_value_fallback")
        );
    }
}

#[test]
fn declared_property_ranges_require_a_terminator_at_the_exact_end() {
    for (mut payload, expected_diagnostic) in [
        (vec![0; 9], None), // control byte and a complete None
        (vec![0; 10], Some("property_tag_terminator_missing")), // early None
        (vec![0], Some("property_tag_terminator_missing")),
        (vec![2], Some("property_override_byte_read_failed")),
    ] {
        let mut builder = PackageBuilder::new(ue5::AUTOMATIC_VERSION, (5, 7));
        builder.name("None");
        let object_name = builder.name("Default__Test");
        let end = payload.len() as u64;
        push_i32(&mut payload, 0); // must never supply a missing operation or terminator
        builder.exports.push(ExportSpec {
            class_index: 0,
            outer_index: 0,
            object_name,
            payload,
            script_range: Some((0, end)),
        });
        let bytes = builder.build();
        let view = PackageView::parse(&bytes).unwrap();
        for analysis in [
            view.analyze(AssetView::Properties),
            view.analyze_for_index(),
        ] {
            let failed = expected_diagnostic.is_some();
            let status = if failed {
                AnalysisStatus::Partial
            } else {
                AnalysisStatus::Complete
            };
            let property_status = if failed {
                PropertyDecodeStatus::FailedAfterEntries
            } else {
                PropertyDecodeStatus::Empty
            };
            assert_eq!(analysis.exports[0].property_status, Some(property_status));
            assert_eq!(
                analysis.coverage.property_exports_failed,
                usize::from(failed)
            );
            assert_eq!(
                analysis.coverage.property_exports_complete,
                usize::from(!failed)
            );
            assert_eq!(analysis.coverage.unclassified_bytes, 0);
            assert_eq!(analysis.status, status);
            assert!(
                analysis
                    .capabilities
                    .iter()
                    .any(
                        |capability| capability.kind == CapabilityKind::TaggedProperties
                            && capability.status == status
                    )
            );
            assert_eq!(
                analysis.diagnostics.first().map(|d| d.code.as_str()),
                expected_diagnostic
            );
        }
    }
}

#[test]
fn redirector_views_read_the_destination_only_when_requested() {
    for destination in [Some(-1), Some(0), None] {
        let mut builder = PackageBuilder::new(ue5::AUTOMATIC_VERSION, (5, 7));
        let class_index = builder.script_class("/Script/CoreUObject", "ObjectRedirector");
        let object_name = builder.name("Redirect");
        let (mut payload, block) = int_property_payload(&mut builder, 42);
        if let Some(index) = destination {
            push_i32(&mut payload, index);
        } else {
            payload.extend_from_slice(&[0; 3]);
        }
        builder.exports.push(ExportSpec {
            class_index,
            outer_index: 0,
            object_name,
            payload,
            script_range: Some(block),
        });
        let bytes = builder.build();
        let view = PackageView::parse(&bytes).unwrap();
        for kind in [
            AssetView::Logic,
            AssetView::Full,
            AssetView::Properties,
            AssetView::Summary,
            AssetView::References,
        ] {
            let analysis = view.analyze(kind);
            let capability = analysis
                .capabilities
                .iter()
                .find(|capability| capability.kind == CapabilityKind::RedirectorDestination);
            if matches!(kind, AssetView::Summary | AssetView::References) {
                assert!(capability.is_none());
                assert!(analysis.diagnostics.is_empty());
                assert_eq!(analysis.status, AnalysisStatus::Complete);
                continue;
            }
            let export = &analysis.exports[0];
            assert_eq!(export.properties.is_empty(), kind == AssetView::Logic);
            let status = if destination.is_some() {
                AnalysisStatus::Complete
            } else {
                AnalysisStatus::Partial
            };
            assert_eq!(analysis.status, status);
            assert_eq!(capability.unwrap().status, status);
            assert_eq!(analysis.coverage.unclassified_bytes, 0);
            match destination {
                Some(0) => assert!(export.redirector_destination.as_ref().unwrap().is_null()),
                Some(_) => assert_eq!(
                    export.redirector_destination.as_ref().unwrap()["ref"].as_str(),
                    Some("/Script/CoreUObject")
                ),
                None => {
                    assert!(export.redirector_destination.is_none());
                    assert!(
                        analysis
                            .diagnostics
                            .iter()
                            .any(|d| d.code == "redirector_destination_undecoded")
                    );
                }
            }
        }
    }
}

/// Complete-layout tag helpers (`FileVersionUE5` >= PROPERTY_TAG_COMPLETE_TYPE_NAME).
fn push_object_property(data: &mut Vec<u8>, name: i32, type_name: i32, target: i32) {
    push_raw_name(data, name);
    push_raw_name(data, type_name);
    push_i32(data, 0);
    push_i32(data, 4);
    data.push(0);
    push_i32(data, target);
}

fn push_object_array_property(
    data: &mut Vec<u8>,
    name: i32,
    array_type: i32,
    element_type: i32,
    targets: &[i32],
) {
    push_raw_name(data, name);
    push_raw_name(data, array_type);
    push_i32(data, 1); // one type parameter
    push_raw_name(data, element_type);
    push_i32(data, 0);
    push_i32(data, 4 + 4 * targets.len() as i32);
    data.push(0);
    push_i32(data, targets.len() as i32);
    for target in targets {
        push_i32(data, *target);
    }
}

fn push_name_property(data: &mut Vec<u8>, name: i32, type_name: i32, value: i32) {
    push_raw_name(data, name);
    push_raw_name(data, type_name);
    push_i32(data, 0);
    push_i32(data, 8);
    data.push(0);
    push_raw_name(data, value);
}

fn push_rigvm_model_export(
    builder: &mut PackageBuilder,
    class: &str,
    outer_index: i32,
    arrays: &[(&str, Vec<i32>)],
    object: Option<(&str, i32)>,
) {
    let class_index = builder.script_class("/Script/RigVMDeveloper", class);
    let object_name = builder.name(&format!("Object{}", builder.exports.len() + 1));
    let array_type = builder.name("ArrayProperty") as i32;
    let object_type = builder.name("ObjectProperty") as i32;
    let none = builder.name("None") as i32;
    let mut payload = vec![0];
    for (name, targets) in arrays {
        let property_name = builder.name(name) as i32;
        push_object_array_property(
            &mut payload,
            property_name,
            array_type,
            object_type,
            targets,
        );
    }
    if let Some((name, target)) = object {
        let property_name = builder.name(name) as i32;
        push_object_property(&mut payload, property_name, object_type, target);
    }
    push_raw_name(&mut payload, none);
    let end = payload.len() as u64;
    push_i32(&mut payload, 0);
    builder.exports.push(ExportSpec {
        class_index,
        outer_index,
        object_name,
        payload,
        script_range: Some((0, end)),
    });
}

fn rigvm_pin_dag(levels: i32, repeated_child: bool, second_graph: bool) -> Vec<u8> {
    let mut builder = PackageBuilder::new(1018, (5, 7));
    push_rigvm_model_export(&mut builder, "RigVMGraph", 0, &[("Nodes", vec![2])], None);
    push_rigvm_model_export(&mut builder, "RigVMNode", 1, &[("Pins", vec![3])], None);
    let width = if repeated_child { 1 } else { 2 };
    for level in 0..levels {
        for _ in 0..width {
            let children = if level + 1 < levels {
                let first = 3 + (level + 1) * width;
                vec![first, if repeated_child { first } else { first + 1 }]
            } else {
                Vec::new()
            };
            push_rigvm_model_export(&mut builder, "RigVMPin", 2, &[("SubPins", children)], None);
        }
    }
    if second_graph {
        push_rigvm_model_export(&mut builder, "RigVMGraph", 0, &[("Nodes", vec![2])], None);
    }
    builder.build()
}

#[test]
fn rigvm_repeated_pin_references_are_reported_without_rebuilding_subtrees() {
    let bytes = rigvm_pin_dag(12, true, false);
    for view in [AssetView::Logic, AssetView::Full] {
        let analysis = PackageView::parse(&bytes).unwrap().analyze(view);
        assert_eq!(analysis.coverage.rigvm_pins_decoded, 12);
        assert_eq!(analysis.rigvm_graphs[0].unresolved_pin_references, 11);
        assert_eq!(analysis.status, AnalysisStatus::Partial);
        assert!(
            analysis
                .diagnostics
                .iter()
                .any(|d| d.code == "rigvm_references_unresolved")
        );
    }
}

#[test]
fn rigvm_shared_pin_subtrees_use_one_budget_across_graphs() {
    let bytes = rigvm_pin_dag(18, false, true);
    let analysis = PackageView::parse(&bytes).unwrap().analyze_for_index();
    assert_eq!(
        analysis.coverage.rigvm_nodes_decoded + analysis.coverage.rigvm_pins_decoded,
        crate::limits::MAX_EXPANDED_NODES,
    );
    assert!(analysis.rigvm_graphs[1].nodes.is_empty());
    assert_eq!(analysis.status, AnalysisStatus::Partial);
    assert_eq!(
        analysis
            .diagnostics
            .iter()
            .filter(|d| d.code == "rigvm_expansion_limit")
            .count(),
        1
    );
    assert_eq!(analysis.coverage.unclassified_bytes, 0);
}

fn rigvm_injection_chain(count: i32) -> Vec<u8> {
    let mut builder = PackageBuilder::new(1018, (5, 7));
    push_rigvm_model_export(&mut builder, "RigVMGraph", 0, &[("Nodes", vec![2])], None);
    for index in 0..count {
        let node = 2 + index * 3;
        let pin = node + 1;
        let injection = node + 2;
        push_rigvm_model_export(&mut builder, "RigVMNode", 1, &[("Pins", vec![pin])], None);
        let injections = if index + 1 == count {
            Vec::new()
        } else {
            vec![injection]
        };
        push_rigvm_model_export(
            &mut builder,
            "RigVMPin",
            node,
            &[("InjectionInfos", injections)],
            None,
        );
        push_rigvm_model_export(
            &mut builder,
            "RigVMInjectionInfo",
            pin,
            &[],
            Some(("Node", if index + 1 == count { 0 } else { node + 3 })),
        );
    }
    builder.build()
}

#[test]
fn rigvm_injections_share_the_pin_hierarchy_depth_limit() {
    let normal = rigvm_injection_chain(3);
    let analysis = PackageView::parse(&normal)
        .unwrap()
        .analyze(AssetView::Logic);
    assert_eq!(
        analysis.status,
        AnalysisStatus::Complete,
        "{:#?}",
        analysis.diagnostics
    );
    assert_eq!(analysis.coverage.rigvm_nodes_decoded, 3);
    assert_eq!(analysis.coverage.rigvm_pins_decoded, 3);

    let deep = rigvm_injection_chain(140);
    let analysis = PackageView::parse(&deep).unwrap().analyze(AssetView::Logic);
    assert_eq!(analysis.status, AnalysisStatus::Partial);
    assert_eq!(analysis.coverage.rigvm_pins_decoded, 128);
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|d| d.code == "rigvm_pin_hierarchy_cycle")
    );
}

#[test]
fn nested_property_bags_keep_distinct_paths_and_ranges_in_every_graph_view() {
    let mut builder = PackageBuilder::new(ue5::AUTOMATIC_VERSION, (5, 7));
    let class_index = builder.script_class("/Script/PCG", "PCGGraph");
    let object_name = builder.name("Graph");
    let none = builder.name("None") as i32;
    let mut payload = vec![0];
    // Items: array of tagged structs. The bag inside each element has its
    // own declared length, even though its actual payload is undecodable.
    push_raw_name(&mut payload, builder.name("Items") as i32);
    for (name, parameters) in [("ArrayProperty", 1), ("StructProperty", 1), ("Item", 0)] {
        push_raw_name(&mut payload, builder.name(name) as i32);
        push_i32(&mut payload, parameters);
    }
    let size_offset = payload.len();
    push_i32(&mut payload, 0);
    payload.push(0);
    let start = payload.len();
    push_i32(&mut payload, 2);
    let mut offsets = Vec::new();
    for byte in [0xaa, 0xbb] {
        push_raw_name(&mut payload, builder.name("Bag") as i32);
        push_raw_name(&mut payload, builder.name("StructProperty") as i32);
        push_i32(&mut payload, 1);
        push_raw_name(&mut payload, builder.name("InstancedPropertyBag") as i32);
        push_i32(&mut payload, 0);
        push_i32(&mut payload, 13);
        payload.push(0x08); // native struct
        payload.push(0); // legacy version
        push_i32(&mut payload, 1); // bHasData
        offsets.push(payload.len());
        payload.extend_from_slice(&[byte; 8]);
        push_raw_name(&mut payload, none);
    }
    let size = payload.len() - start;
    put_i32(&mut payload, size_offset, size as i32);
    push_raw_name(&mut payload, none);
    let end = payload.len();
    push_i32(&mut payload, 0);
    let payload_size = payload.len();
    builder.exports.push(ExportSpec {
        class_index,
        outer_index: 0,
        object_name,
        payload,
        script_range: Some((0, end as u64)),
    });
    let bytes = builder.build();
    let view = PackageView::parse(&bytes).unwrap();
    for analysis in [
        view.analyze(AssetView::Full),
        view.analyze(AssetView::Logic),
        view.analyze_for_index(),
    ] {
        assert_eq!(
            analysis.known_opaque.len(),
            2,
            "{:?}",
            analysis.known_opaque
        );
        assert_eq!(analysis.coverage.opaque_value_bytes, 16);
        assert_eq!(analysis.coverage.unclassified_bytes, 0);
        for (index, offset) in offsets.iter().enumerate() {
            let region = &analysis.known_opaque[index];
            let range = region.byte_range.as_ref().unwrap();
            let start = (bytes.len() - payload_size + offset) as u64;
            assert_eq!(
                region.path,
                format!("/exports/1/properties/Items/{index}/Bag/serialized_data")
            );
            assert_eq!((range.start, range.end, range.size), (start, start + 8, 8));
        }
    }
}

/// The StateTree adapter is otherwise tested from hand-built `AssetExport`s.
/// Here the tree, its editor data and one state are real exports with real
/// tagged blocks, so object references resolve through the export table and the
/// adapter sees exactly what the decoder produces.
#[test]
fn a_state_tree_is_assembled_from_real_exports() {
    let mut builder = PackageBuilder::new(ue5::AUTOMATIC_VERSION, (5, 7));
    let tree_class = builder.script_class("/Script/StateTreeModule", "StateTree");
    let editor_data_class =
        builder.script_class("/Script/StateTreeEditorModule", "StateTreeEditorData");
    let state_class = builder.script_class("/Script/StateTreeEditorModule", "StateTreeState");
    let none = builder.name("None") as i32;
    let object_property = builder.name("ObjectProperty") as i32;
    let array_property = builder.name("ArrayProperty") as i32;
    let name_property = builder.name("NameProperty") as i32;
    let editor_data_field = builder.name("EditorData") as i32;
    let sub_trees_field = builder.name("SubTrees") as i32;
    let name_field = builder.name("Name") as i32;
    let root_label = builder.name("Root") as i32;

    // Export 1: the tree, pointing at export 2. Export 2: editor data whose
    // SubTrees names export 3. Export 3: the root state.
    let block = |body: &mut dyn FnMut(&mut Vec<u8>)| {
        let mut data = vec![0u8]; // object serialization control
        body(&mut data);
        push_raw_name(&mut data, none);
        let end = data.len() as u64;
        push_i32(&mut data, 0); // object guid absent
        (data, (0, end))
    };
    let (tree_payload, tree_block) =
        block(&mut |data| push_object_property(data, editor_data_field, object_property, 2));
    let (editor_payload, editor_block) = block(&mut |data| {
        push_object_array_property(data, sub_trees_field, array_property, object_property, &[3])
    });
    let (state_payload, state_block) =
        block(&mut |data| push_name_property(data, name_field, name_property, root_label));

    let tree_name = builder.name("ST_Test");
    let editor_name = builder.name("StateTreeEditorData_0");
    let state_name = builder.name("StateTreeState_0");
    builder.exports.push(ExportSpec {
        class_index: tree_class,
        outer_index: 0,
        object_name: tree_name,
        payload: tree_payload,
        script_range: Some(tree_block),
    });
    builder.exports.push(ExportSpec {
        class_index: editor_data_class,
        outer_index: 1,
        object_name: editor_name,
        payload: editor_payload,
        script_range: Some(editor_block),
    });
    builder.exports.push(ExportSpec {
        class_index: state_class,
        outer_index: 2,
        object_name: state_name,
        payload: state_payload,
        script_range: Some(state_block),
    });
    let bytes = builder.build();

    let analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:#?}",
        analysis.diagnostics
    );
    assert_eq!(
        analysis.state_tree_graphs.len(),
        1,
        "{:#?}",
        analysis.exports
    );
    let graph = &analysis.state_tree_graphs[0];
    assert_eq!(graph.editor_data_index, Some(2));
    assert_eq!(graph.root_state_indices, vec![3]);
    assert_eq!(graph.states.len(), 1);
    assert_eq!(graph.states[0].name, "Root");
    assert_eq!(graph.unresolved_state_references, 0);
    assert_eq!(analysis.coverage.state_tree_graphs_decoded, 1);
    assert_eq!(analysis.coverage.state_tree_states_decoded, 1);
    assert!(
        analysis
            .capabilities
            .iter()
            .any(
                |capability| capability.kind == CapabilityKind::StateTreeSemantics
                    && capability.status == AnalysisStatus::Complete
            ),
        "{:#?}",
        analysis.capabilities
    );
    assert_eq!(analysis.status, AnalysisStatus::Complete);
}

/// The three export shapes that are decided by the class rather than by the
/// bytes — a native-only payload, a URigVMLink, and an import-data prefix — go
/// through the real table readers on both sides of `SCRIPT_SERIALIZATION_OFFSET`.
#[test]
fn class_decided_export_shapes_survive_the_real_parse_path() {
    for fv in [ue5::SCRIPT_SERIALIZATION_OFFSET - 1, ue5::AUTOMATIC_VERSION] {
        let mut builder = PackageBuilder::new(fv, (5, 7));
        let hierarchy = builder.script_class("/Script/ControlRig", "RigHierarchy");
        let link = builder.script_class("/Script/RigVMDeveloper", "RigVMLink");
        let mut hierarchy_payload = Vec::new();
        push_i32(&mut hierarchy_payload, 0x26);
        hierarchy_payload.extend_from_slice(&[0xAB; 12]);
        let mut link_payload = Vec::new();
        push_fstring(&mut link_payload, "A.Out");
        push_fstring(&mut link_payload, "B.In");
        let hierarchy_name = builder.name("RigHierarchy_0");
        let link_name = builder.name("RigVMLink_0");
        builder.exports.push(ExportSpec {
            class_index: hierarchy,
            outer_index: 0,
            object_name: hierarchy_name,
            payload: hierarchy_payload.clone(),
            script_range: None,
        });
        builder.exports.push(ExportSpec {
            class_index: link,
            outer_index: 0,
            object_name: link_name,
            payload: link_payload,
            script_range: None,
        });
        let bytes = builder.build();

        let analysis = PackageView::parse(&bytes)
            .unwrap_or_else(|error| panic!("{fv}: {error}"))
            .analyze(AssetView::Full);
        assert!(
            analysis.diagnostics.is_empty(),
            "{fv}: {:#?}",
            analysis.diagnostics
        );
        assert_eq!(
            analysis.exports[0].property_status,
            Some(PropertyDecodeStatus::NativeOnly),
            "{fv}"
        );
        assert_eq!(analysis.exports[1].property_status, None, "{fv}");
        let class_payload = analysis
            .known_opaque
            .iter()
            .filter(|region| region.kind == KnownOpaqueKind::ClassPayload)
            .collect::<Vec<_>>();
        assert_eq!(class_payload.len(), 1, "{fv}: {:#?}", analysis.known_opaque);
        assert_eq!(
            class_payload[0].byte_range.as_ref().unwrap().size,
            hierarchy_payload.len() as u64
        );
        assert_eq!(
            analysis.coverage.class_payload_bytes,
            hierarchy_payload.len() as u64
        );
        assert_eq!(analysis.coverage.unattributed_tail_bytes, 0, "{fv}");
        assert_eq!(analysis.coverage.unclassified_bytes, 0, "{fv}");
        // The hierarchy payload is the rig_hierarchy gap and nothing else is.
        let gaps: Vec<_> = analysis
            .capabilities
            .iter()
            .filter(|capability| capability.status != AnalysisStatus::Complete)
            .map(|capability| capability.kind)
            .collect();
        assert_eq!(gaps, [CapabilityKind::RigHierarchy], "{fv}");
    }
}

// A legacy `TMap` tag names no key or value struct, and a Blueprint variable is
// declared by nothing but its own generated class. These build the class export
// and an instance of it as real exports of one package (`FileVersionUE5` 1009,
// where the tags are legacy), so the export order, the class walk and the tag
// loop are exercised together.

/// One `FField` of an engine 5.3 package: UE 4.25-5.7 write the flags word even
/// in a FilterEditorOnly package. Type name, field name, flags, then `FProperty`'s
/// fixed block.
fn push_reflected_field(data: &mut Vec<u8>, type_name: i32, name: i32, none: i32) {
    push_raw_name(data, type_name);
    push_raw_name(data, name);
    push_u32(data, 0); // field flags
    push_i32(data, 0); // bHasMetaData, a 32-bit legacy bool
    push_i32(data, 1); // ArrayDim
    push_i32(data, 8); // ElementSize
    push_u64(data, 0x0000_0004); // PropertyFlags
    push_u16(data, 0); // RepIndex
    push_raw_name(data, none); // RepNotifyFunc
    data.push(0); // BlueprintReplicationCondition
}

/// A package with `Default__BP_Test_C`, an instance whose `ColorMap` is a legacy
/// `MapProperty(NameProperty, StructProperty)` with one `FName -> FLinearColor`
/// entry, and `BP_Test_C`, the generated class that declares it. `class_first`
/// puts the class export before the instance; otherwise it comes after, which is
/// the order UE writes them in. `instance_uses_local_class` points the instance at
/// the class export, or at an imported class when the class lives elsewhere.
fn legacy_map_package(class_first: bool, instance_uses_local_class: bool) -> Vec<u8> {
    let mut builder = PackageBuilder::new(1009, (5, 3));
    builder.custom_versions = vec![
        (
            crate::version::FCoreObjectVersion::GUID,
            crate::version::FCoreObjectVersion::FProperties,
        ),
        (
            crate::version::FFrameworkObjectVersion::GUID,
            crate::version::FFrameworkObjectVersion::RemoveUField_Next,
        ),
    ];
    let generated_class = builder.script_class("/Script/Engine", "BlueprintGeneratedClass");
    let linear_color = builder.script_class("/Script/CoreUObject", "LinearColor");
    let color_map = builder.name("ColorMap") as i32;
    let map_property = builder.name("MapProperty") as i32;
    let name_property = builder.name("NameProperty") as i32;
    let struct_property = builder.name("StructProperty") as i32;
    let none = builder.name("None") as i32;
    let red = builder.name("Red") as i32;
    let class_name = builder.name("BP_Test_C");
    let instance_name = builder.name("Default__BP_Test_C");

    // The instance: one legacy map tag, then the object GUID flag.
    let mut map_payload = Vec::new();
    push_i32(&mut map_payload, 0); // NumToRemove
    push_i32(&mut map_payload, 1); // Num
    push_raw_name(&mut map_payload, red);
    for channel in [1.0f32, 0.5, 0.25, 1.0] {
        push_f32(&mut map_payload, channel);
    }
    let mut instance = Vec::new();
    push_legacy_tag_header(
        &mut instance,
        color_map,
        map_property,
        map_payload.len() as i32,
    );
    push_raw_name(&mut instance, name_property); // key type
    push_raw_name(&mut instance, struct_property); // value type, no struct name
    push_legacy_tag_tail(&mut instance, 1009);
    instance.extend_from_slice(&map_payload);
    push_raw_name(&mut instance, none);
    push_i32(&mut instance, 0); // PossiblySerializeObjectGuid: absent

    // The class: an empty tagged block, the GUID flag, then `UStruct` and `UClass`.
    let mut class = Vec::new();
    push_raw_name(&mut class, none);
    push_i32(&mut class, 0);
    push_i32(&mut class, 0); // SuperStruct
    push_i32(&mut class, 0); // Children count
    push_i32(&mut class, 1); // ChildProperties count
    push_reflected_field(&mut class, map_property, color_map, none);
    push_reflected_field(&mut class, name_property, color_map, none); // key
    push_reflected_field(&mut class, struct_property, color_map, none); // value
    push_i32(&mut class, linear_color); // the value struct
    push_i32(&mut class, 0); // BytecodeBufferSize
    push_i32(&mut class, 0); // SerializedScriptSize
    push_i32(&mut class, 0); // FuncMap count
    push_u32(&mut class, 0); // ClassFlags
    push_i32(&mut class, 0); // ClassWithin
    push_raw_name(&mut class, none); // ClassConfigName
    push_i32(&mut class, 0); // ClassGeneratedBy
    push_i32(&mut class, 0); // Interfaces count
    push_u32(&mut class, 0); // bDeprecatedForceScriptOrder
    push_raw_name(&mut class, none); // reserved name
    push_u32(&mut class, 0); // bCooked
    push_i32(&mut class, 0); // ClassDefaultObject

    // Export package indices are 1-based in table order.
    let (instance_index, class_index) = if class_first { (2, 1) } else { (1, 2) };
    let instance_class = if instance_uses_local_class {
        class_index
    } else {
        generated_class
    };
    let instance_spec = ExportSpec {
        class_index: instance_class,
        outer_index: 0,
        object_name: instance_name,
        payload: instance,
        script_range: None,
    };
    let class_spec = ExportSpec {
        class_index: generated_class,
        outer_index: 0,
        object_name: class_name,
        payload: class,
        script_range: None,
    };
    debug_assert_eq!(instance_index + class_index, 3);
    if class_first {
        builder.exports.push(class_spec);
        builder.exports.push(instance_spec);
    } else {
        builder.exports.push(instance_spec);
        builder.exports.push(class_spec);
    }
    builder.build()
}

#[test]
fn a_cdo_resolves_a_legacy_map_from_its_class_export_even_when_the_class_comes_later() {
    let bytes = legacy_map_package(false, true);

    let analysis = PackageView::parse(&bytes)
        .expect("the package parses")
        .analyze(AssetView::Full);

    // The instance is export 1 and stays first in the report although the class
    // export after it is decoded before it.
    assert_eq!(analysis.exports[0].index, 1);
    assert_eq!(analysis.exports[0].name, "Default__BP_Test_C");
    assert_eq!(analysis.exports[1].index, 2);
    let color_map = &analysis.exports[0].properties[0];
    assert_eq!(color_map.name, "ColorMap");
    assert!(
        !color_map.value.is_opaque(),
        "{:#?}\n{:#?}",
        color_map.value,
        analysis.diagnostics
    );
    assert_eq!(color_map.value[0]["key"].as_str(), Some("Red"));
    assert_eq!(
        color_map.type_name,
        "MapProperty(NameProperty,StructProperty(LinearColor))"
    );
    let color = &color_map.value[0]["value"];
    for (channel, expected) in [("r", 1.0), ("g", 0.5), ("b", 0.25), ("a", 1.0)] {
        assert_eq!(
            color[channel].as_f64(),
            Some(expected),
            "{channel}: {color:#?}"
        );
    }
    assert_eq!(
        analysis.exports[0].property_status,
        Some(PropertyDecodeStatus::Complete),
        "{:#?}",
        analysis.diagnostics
    );
    assert!(
        !analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "property_tag_missing_inner_struct_name"),
        "{:#?}",
        analysis.diagnostics
    );
    let tagged = analysis
        .capabilities
        .iter()
        .find(|capability| capability.kind == CapabilityKind::TaggedProperties)
        .expect("tagged properties are reported");
    assert_eq!(tagged.status, AnalysisStatus::Complete, "{tagged:#?}");

    // The class before the instance gives the same result.
    let class_first = PackageView::parse(&legacy_map_package(true, true))
        .expect("the package parses")
        .analyze(AssetView::Full);
    assert_eq!(class_first.exports[0].index, 1);
    assert_eq!(class_first.exports[1].name, "Default__BP_Test_C");
    assert!(!class_first.exports[1].properties[0].value.is_opaque());
}

#[test]
fn a_cdo_whose_class_is_imported_keeps_the_legacy_map_opaque() {
    let bytes = legacy_map_package(false, false);

    let analysis = PackageView::parse(&bytes)
        .expect("the package parses")
        .analyze(AssetView::Full);

    let opaque = analysis.exports[0].properties[0]
        .value
        .as_opaque()
        .expect("no class of this package declares the variable, so nothing is guessed");
    assert_eq!(opaque.reason, OpaqueReason::MissingInnerStructName);
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "property_tag_missing_inner_struct_name"),
        "{:#?}",
        analysis.diagnostics
    );
}
