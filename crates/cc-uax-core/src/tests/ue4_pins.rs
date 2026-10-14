//! EdGraph pins of UE4-format packages: pins stored as objects before
//! `FBlueprintsObjectVersion::EdGraphPinOptimized`, the two `FUserPinInfo`
//! layouts, and the inline pin name layout either side of `PinsStoreFName`.

use super::common::*;
use crate::graph_models::{LogicGraph, PinDirection};
use crate::model::{AnalysisStatus, AssetAnalysis, AssetView};
use crate::reader::Guid;
use crate::version::{FBlueprintsObjectVersion, FFrameworkObjectVersion, ue4};
use crate::{CapabilityKind, PackageView};

enum Extra<'a> {
    Plain,
    Struct(&'a str),
    ArrayOf(&'a str),
    Enum(&'a str),
    Bool(bool),
}

/// One legacy `FPropertyTag` (names by builder index), then its value.
fn tag(
    builder: &mut PackageBuilder,
    out: &mut Vec<u8>,
    ue4: i32,
    name: &str,
    type_name: &str,
    extra: Extra,
    value: &[u8],
) {
    let name = builder.name(name) as i32;
    let type_name = builder.name(type_name) as i32;
    push_raw_name(out, name);
    push_raw_name(out, type_name);
    push_i32(
        out,
        if matches!(extra, Extra::Bool(_)) {
            0
        } else {
            value.len() as i32
        },
    );
    push_i32(out, 0);
    match extra {
        Extra::Plain => {}
        Extra::Struct(struct_name) => {
            let struct_name = builder.name(struct_name) as i32;
            push_raw_name(out, struct_name);
            if ue4 >= ue4::VER_UE4_STRUCT_GUID_IN_PROPERTY_TAG {
                push_guid(out, 0, 0, 0, 0);
            }
        }
        Extra::ArrayOf(inner) | Extra::Enum(inner) => {
            let inner = builder.name(inner) as i32;
            push_raw_name(out, inner);
        }
        Extra::Bool(value) => out.push(u8::from(value)),
    }
    if ue4 >= ue4::VER_UE4_PROPERTY_GUID_IN_PROPERTY_TAG {
        out.push(0); // HasPropertyGuid
    }
    out.extend_from_slice(value);
}

fn end_block(builder: &mut PackageBuilder, out: &mut Vec<u8>) {
    let none = builder.name("None") as i32;
    push_raw_name(out, none);
    push_i32(out, 0); // UObject object-GUID flag
}

fn object_array(indices: &[i32]) -> Vec<u8> {
    let mut v = Vec::new();
    push_i32(&mut v, indices.len() as i32);
    for &index in indices {
        push_i32(&mut v, index);
    }
    v
}

/// A native `FEdGraphPinType` with FName categories (`PinsStoreFName`), a
/// container byte, a member reference and a const flag.
fn native_pin_type(builder: &mut PackageBuilder, category: &str) -> Vec<u8> {
    let category = builder.name(category) as i32;
    let none = builder.name("None") as i32;
    let mut v = Vec::new();
    push_raw_name(&mut v, category);
    push_raw_name(&mut v, none);
    push_i32(&mut v, 0);
    v.push(0);
    push_i32(&mut v, 0);
    push_i32(&mut v, 0);
    push_i32(&mut v, 0);
    push_raw_name(&mut v, none);
    push_guid(&mut v, 0, 0, 0, 0);
    push_i32(&mut v, 0);
    v
}

fn framework_versions(version: i32) -> Vec<(Guid, i32)> {
    vec![(FFrameworkObjectVersion::GUID, version)]
}

fn pin_object(
    builder: &mut PackageBuilder,
    ue4: i32,
    name: &str,
    output: bool,
    linked: &[i32],
    hidden: bool,
) -> Vec<u8> {
    let mut v = Vec::new();
    let mut name_value = Vec::new();
    push_fstring(&mut name_value, name);
    tag(
        builder,
        &mut v,
        ue4,
        "PinName",
        "StrProperty",
        Extra::Plain,
        &name_value,
    );
    let direction = builder.name(if output { "EGPD_Output" } else { "EGPD_Input" }) as i32;
    let mut direction_value = Vec::new();
    push_raw_name(&mut direction_value, direction);
    tag(
        builder,
        &mut v,
        ue4,
        "Direction",
        "ByteProperty",
        Extra::Enum("EEdGraphPinDirection"),
        &direction_value,
    );
    let pin_type = native_pin_type(builder, "int");
    tag(
        builder,
        &mut v,
        ue4,
        "PinType",
        "StructProperty",
        Extra::Struct("EdGraphPinType"),
        &pin_type,
    );
    if !linked.is_empty() {
        tag(
            builder,
            &mut v,
            ue4,
            "LinkedTo",
            "ArrayProperty",
            Extra::ArrayOf("ObjectProperty"),
            &object_array(linked),
        );
    }
    if hidden {
        tag(
            builder,
            &mut v,
            ue4,
            "bHidden",
            "BoolProperty",
            Extra::Bool(true),
            &[],
        );
    }
    end_block(builder, &mut v);
    v
}

fn node_with_pin_list(builder: &mut PackageBuilder, ue4: i32, pins: &[i32]) -> Vec<u8> {
    let mut v = Vec::new();
    tag(
        builder,
        &mut v,
        ue4,
        "Pins",
        "ArrayProperty",
        Extra::ArrayOf("ObjectProperty"),
        &object_array(pins),
    );
    end_block(builder, &mut v);
    v
}

struct Fixture {
    builder: PackageBuilder,
    graph_class: i32,
    node_class: i32,
    pin_class: i32,
}

fn fixture(ue4: i32, framework: i32) -> Fixture {
    let mut builder = PackageBuilder::new_ue4(-6, ue4, (4, 12));
    builder.custom_versions = framework_versions(framework);
    let graph_class = builder.script_class("/Script/Engine", "EdGraph");
    let node_class = builder.script_class("/Script/BlueprintGraph", "K2Node_CallFunction");
    let pin_class = builder.script_class("/Script/Engine", "EdGraphPin");
    Fixture {
        builder,
        graph_class,
        node_class,
        pin_class,
    }
}

fn push_export(builder: &mut PackageBuilder, class: i32, outer: i32, name: &str, payload: Vec<u8>) {
    let object_name = builder.name(name);
    builder.exports.push(ExportSpec {
        class_index: class,
        outer_index: outer,
        object_name,
        payload,
        script_range: None,
    });
}

fn analyse(builder: &PackageBuilder) -> AssetAnalysis {
    PackageView::parse(&builder.build())
        .unwrap()
        .analyze(AssetView::Logic)
}

fn graph(analysis: &AssetAnalysis) -> &LogicGraph {
    assert_eq!(analysis.graphs.len(), 1, "{:#?}", analysis.diagnostics);
    &analysis.graphs[0]
}

fn edgraph_status(analysis: &AssetAnalysis) -> AnalysisStatus {
    analysis
        .capabilities
        .iter()
        .find(|capability| capability.kind == CapabilityKind::EdGraphLogic)
        .expect("EdGraph capability")
        .status
}

/// A graph, two nodes and a pin object each; the two pins link to each other.
fn two_node_graph(ue4: i32, pin_b_export: i32) -> PackageBuilder {
    let Fixture {
        mut builder,
        graph_class,
        node_class,
        pin_class,
    } = fixture(ue4, FFrameworkObjectVersion::PinsStoreFName);
    let mut graph_payload = Vec::new();
    end_block(&mut builder, &mut graph_payload);
    push_export(&mut builder, graph_class, 0, "Graph", graph_payload);
    let node_a = node_with_pin_list(&mut builder, ue4, &[4]);
    push_export(&mut builder, node_class, 1, "NodeA", node_a);
    let node_b = node_with_pin_list(&mut builder, ue4, &[pin_b_export]);
    push_export(&mut builder, node_class, 1, "NodeB", node_b);
    let pin_a = pin_object(&mut builder, ue4, "Out", true, &[5], true);
    push_export(&mut builder, pin_class, 2, "PinA", pin_a);
    let pin_b = pin_object(&mut builder, ue4, "In", false, &[4], false);
    push_export(&mut builder, pin_class, 3, "PinB", pin_b);
    builder
}

#[test]
fn pins_stored_as_objects_become_a_graph_with_export_identified_pins() {
    let ue4 = ue4::VER_UE4_AUTOMATIC_VERSION - 18; // 504, a 4.12 package
    assert!(ue4 < 506);
    let builder = two_node_graph(ue4, 5);
    let analysis = analyse(&builder);
    let graph = graph(&analysis);

    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.unresolved_links, 0);
    let pin_a = &graph.nodes[0].pins[0];
    assert_eq!(pin_a.pin_id, "export:4");
    assert_eq!(pin_a.name, "Out");
    assert_eq!(pin_a.direction, PinDirection::Output);
    assert_eq!(pin_a.pin_type.category, "int");
    assert!(
        pin_a
            .editor_flags
            .as_ref()
            .is_some_and(|flags| flags.hidden)
    );
    let pin_b = &graph.nodes[1].pins[0];
    assert_eq!(pin_b.pin_id, "export:5");
    assert_eq!(pin_b.direction, PinDirection::Input);
    assert!(pin_b.editor_flags.is_none());

    assert_eq!(graph.edges.len(), 1);
    assert_eq!(graph.edges[0].from.pin_id, "export:4");
    assert_eq!(graph.edges[0].from.node_index, 2);
    assert_eq!(graph.edges[0].to.pin_id, "export:5");
    assert_eq!(graph.edges[0].to.node_index, 3);
    // Pin objects are ordinary exports, not nodes.
    assert_eq!(analysis.coverage.graph_nodes_decoded, 2);
    assert_eq!(analysis.coverage.pins_decoded, 2);
    assert_eq!(edgraph_status(&analysis), AnalysisStatus::Complete);
    assert!(
        analysis
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != "pin_parse_failed"),
        "{:#?}",
        analysis.diagnostics
    );
}

#[test]
fn a_pin_list_entry_that_is_not_a_pin_object_makes_the_node_incomplete() {
    let ue4 = ue4::VER_UE4_AUTOMATIC_VERSION - 18;
    // NodeB lists export 1 (the graph), which is not a pin object.
    let builder = two_node_graph(ue4, 1);
    let analysis = analyse(&builder);
    let graph = graph(&analysis);

    let diagnostic = analysis
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "deprecated_pin_unresolved")
        .unwrap_or_else(|| panic!("{:#?}", analysis.diagnostics));
    assert_eq!(diagnostic.path, "/exports/3/pins");
    assert_eq!(graph.nodes[0].pins.len(), 1, "the resolved pins are kept");
    assert!(graph.nodes[1].pins.is_empty());
    assert_ne!(edgraph_status(&analysis), AnalysisStatus::Complete);
    // NodeA's pin still links to export 5, a pin NodeB did not list.
    assert_eq!(analysis.coverage.graph_nodes_decoded, 1);
}

fn editable_node_package(ue4: i32) -> PackageBuilder {
    let Fixture {
        mut builder,
        graph_class,
        ..
    } = fixture(ue4, FFrameworkObjectVersion::PinsStoreFName);
    let entry_class = builder.script_class("/Script/BlueprintGraph", "K2Node_FunctionEntry");
    let mut graph_payload = Vec::new();
    end_block(&mut builder, &mut graph_payload);
    push_export(&mut builder, graph_class, 0, "Graph", graph_payload);

    let mut payload = Vec::new();
    end_block(&mut builder, &mut payload);
    let name = builder.name("Param") as i32;
    push_i32(&mut payload, 1); // FUserPinInfo count
    push_raw_name(&mut payload, name);
    if ue4 >= ue4::VER_UE4_SERIALIZE_PINTYPE_CONST {
        let pin_type = native_pin_type(&mut builder, "int");
        payload.extend_from_slice(&pin_type);
        payload.push(1); // DesiredPinDirection: output
    } else {
        push_i32(&mut payload, 1); // bIsArray
        push_i32(&mut payload, 0); // bIsReference
        push_fstring(&mut payload, "float");
        push_fstring(&mut payload, "");
        push_i32(&mut payload, 0); // sub-category object
    }
    push_fstring(&mut payload, "7"); // PinDefaultValue
    push_export(&mut builder, entry_class, 1, "Entry", payload);
    builder
}

#[test]
fn fuser_pin_info_follows_both_layouts_around_the_pin_type_const_version() {
    let at = ue4::VER_UE4_SERIALIZE_PINTYPE_CONST;
    let analysis = analyse(&editable_node_package(at));
    let node = &graph(&analysis).nodes[0];
    assert_eq!(
        node.user_defined_pins.len(),
        1,
        "{:#?}",
        analysis.diagnostics
    );
    let pin = &node.user_defined_pins[0];
    assert_eq!(pin.name, "Param");
    assert_eq!(pin.direction, PinDirection::Output);
    assert_eq!(pin.pin_type.category, "int");
    assert_eq!(pin.default_value.as_deref(), Some("7"));
    assert_eq!(edgraph_status(&analysis), AnalysisStatus::Complete);

    let analysis = analyse(&editable_node_package(at - 1));
    let node = &graph(&analysis).nodes[0];
    assert_eq!(
        node.user_defined_pins.len(),
        1,
        "{:#?}",
        analysis.diagnostics
    );
    let pin = &node.user_defined_pins[0];
    assert_eq!(pin.name, "Param");
    assert_eq!(pin.direction, PinDirection::Unknown(2));
    assert_eq!(pin.pin_type.category, "float");
    assert_eq!(
        pin.pin_type.container,
        crate::graph_models::PinContainer::Array
    );
    assert_eq!(pin.default_value.as_deref(), Some("7"));
    assert!(
        analysis
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != "framework_pin_version_missing"),
        "a UE4 package without FFrameworkObjectVersion is normal data"
    );
}

/// One inline pin (`SerializeAsOwningNode`) on a node of a package that records
/// `EdGraphPinOptimized`, with the pin name as an FName or an FString.
fn inline_pin_package(framework: i32) -> PackageBuilder {
    let Fixture {
        mut builder,
        graph_class,
        node_class,
        ..
    } = fixture(ue4::VER_UE4_AUTOMATIC_VERSION, framework);
    builder.custom_versions.push((
        FBlueprintsObjectVersion::GUID,
        FBlueprintsObjectVersion::EdGraphPinOptimized,
    ));
    let mut graph_payload = Vec::new();
    end_block(&mut builder, &mut graph_payload);
    push_export(&mut builder, graph_class, 0, "Graph", graph_payload);

    let none = builder.name("None") as i32;
    let category = builder.name("exec") as i32;
    let pin_name = builder.name("Then") as i32;
    let mut payload = Vec::new();
    push_raw_name(&mut payload, none);
    push_i32(&mut payload, 0); // object GUID flag
    push_i32(&mut payload, 1); // pin count
    push_i32(&mut payload, 0); // owning pin entry is not null
    push_i32(&mut payload, 2); // wrapper node
    push_guid(&mut payload, 0, 0, 0, 0);
    push_i32(&mut payload, 2); // owning node
    push_guid(&mut payload, 9, 8, 7, 6); // pin id
    if framework >= FFrameworkObjectVersion::PinsStoreFName {
        push_raw_name(&mut payload, pin_name);
    } else {
        push_fstring(&mut payload, "Then");
    }
    push_fstring(&mut payload, ""); // tooltip
    payload.push(1); // direction
    if framework >= FFrameworkObjectVersion::PinsStoreFName {
        push_raw_name(&mut payload, category);
        push_raw_name(&mut payload, none);
    } else {
        push_fstring(&mut payload, "exec");
        push_fstring(&mut payload, "");
    }
    push_i32(&mut payload, 0); // sub-category object
    payload.push(0); // container type
    push_i32(&mut payload, 0); // bIsReference
    push_i32(&mut payload, 0); // bIsWeakPointer
    push_i32(&mut payload, 0); // member parent
    push_raw_name(&mut payload, none);
    push_guid(&mut payload, 0, 0, 0, 0);
    push_i32(&mut payload, 0); // bIsConst
    push_fstring(&mut payload, ""); // default value
    push_fstring(&mut payload, ""); // autogenerated default value
    push_i32(&mut payload, 0); // default object
    push_u32(&mut payload, 0); // default text: flags
    payload.push(0); // Base history
    push_fstring(&mut payload, "");
    push_fstring(&mut payload, "");
    push_fstring(&mut payload, "");
    push_i32(&mut payload, 0); // LinkedTo
    push_i32(&mut payload, 0); // SubPins
    push_i32(&mut payload, 1); // ParentPin null
    push_i32(&mut payload, 1); // ReferencePassThroughConnection null
    push_export(&mut builder, node_class, 1, "Node", payload);
    builder
}

#[test]
fn inline_pin_names_are_fnames_only_from_pins_store_fname() {
    for framework in [
        FFrameworkObjectVersion::PinsStoreFName - 1,
        FFrameworkObjectVersion::PinsStoreFName,
    ] {
        let analysis = analyse(&inline_pin_package(framework));
        let graph = graph(&analysis);
        let pin = &graph.nodes[0].pins[0];
        assert_eq!(pin.name, "Then", "framework {framework}");
        assert_eq!(pin.pin_type.category, "exec", "framework {framework}");
        assert_eq!(pin.pin_id, "00000009000000080000000700000006");
        assert_eq!(
            edgraph_status(&analysis),
            AnalysisStatus::Complete,
            "{framework}: {:#?}",
            analysis.diagnostics
        );
    }
}
