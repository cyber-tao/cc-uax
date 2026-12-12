use super::typed::{
    array, collect_property_bag_gaps, integer, nested_property, object_ref_index,
    object_ref_indices, object_ref_path, property, string, text,
};
use crate::graph_models::{PcgEdge, PcgGraph, PcgNode, PcgPin, PinDirection};
use crate::model::{AssetExport, DecodedValue, KnownOpaque};
use std::collections::{BTreeMap, BTreeSet};

const PCG_GRAPH_CLASS: &str = "/Script/PCG.PCGGraph";
const PCG_NODE_CLASS: &str = "/Script/PCG.PCGNode";
const PCG_PIN_CLASS: &str = "/Script/PCG.PCGPin";
const PCG_EDGE_CLASS: &str = "/Script/PCG.PCGEdge";

#[derive(Default)]
pub(crate) struct PcgAdapterResult {
    pub(crate) graph_exports_total: usize,
    pub(crate) graphs: Vec<PcgGraph>,
    pub(crate) known_opaque: Vec<KnownOpaque>,
}

pub(crate) fn build_pcg_graphs(exports: &[AssetExport]) -> PcgAdapterResult {
    let graph_exports = exports
        .iter()
        .filter(|export| export.class == PCG_GRAPH_CLASS)
        .collect::<Vec<_>>();
    if graph_exports.is_empty() {
        return PcgAdapterResult::default();
    }
    let by_index = exports
        .iter()
        .map(|export| (export.index, export))
        .collect::<BTreeMap<_, _>>();
    let mut graphs = graph_exports
        .iter()
        .map(|export| build_graph(export, &by_index))
        .collect::<Vec<_>>();
    graphs.sort_by_key(|graph| graph.index);

    PcgAdapterResult {
        graph_exports_total: graph_exports.len(),
        graphs,
        known_opaque: collect_property_bag_gaps(exports),
    }
}

fn build_graph(graph: &AssetExport, by_index: &BTreeMap<i32, &AssetExport>) -> PcgGraph {
    let nodes_value = property(graph, "Nodes");
    let nodes_array_count = nodes_value.and_then(array).map_or(0, <[DecodedValue]>::len);
    let node_array_refs = nodes_value.map(object_ref_indices).unwrap_or_default();
    let input_node = property(graph, "InputNode").and_then(object_ref_index);
    let output_node = property(graph, "OutputNode").and_then(object_ref_index);
    let default_node_count = usize::from(input_node.is_some()) + usize::from(output_node.is_some());

    let mut node_refs = Vec::new();
    let mut seen_nodes = BTreeSet::new();
    for index in input_node
        .into_iter()
        .chain(node_array_refs.iter().copied())
        .chain(output_node)
    {
        if seen_nodes.insert(index) {
            node_refs.push(index);
        }
    }

    let expected_node_references = nodes_array_count + default_node_count;
    let mut unresolved_node_references = expected_node_references.saturating_sub(node_refs.len());
    let mut unresolved_pin_references = 0;
    let mut unresolved_edge_references = 0;
    let mut edge_refs = BTreeSet::new();
    let mut nodes = Vec::new();

    for node_index in node_refs {
        let Some(node_export) = by_index.get(&node_index).copied() else {
            unresolved_node_references += 1;
            continue;
        };
        let (node, missing_pins, node_edge_refs, missing_edges) = build_node(node_export, by_index);
        unresolved_pin_references += missing_pins;
        unresolved_edge_references += missing_edges;
        edge_refs.extend(node_edge_refs);
        nodes.push(node);
    }

    let pin_to_node = nodes
        .iter()
        .flat_map(|node| node.pins.iter().map(move |pin| (pin.index, node.index)))
        .collect::<BTreeMap<_, _>>();
    let mut edges = Vec::new();
    for edge_index in edge_refs {
        let Some(edge_export) = by_index.get(&edge_index).copied() else {
            unresolved_edge_references += 1;
            continue;
        };
        if edge_export.class != PCG_EDGE_CLASS {
            unresolved_edge_references += 1;
            continue;
        }
        let Some(source_pin_index) = property(edge_export, "InputPin").and_then(object_ref_index)
        else {
            unresolved_edge_references += 1;
            continue;
        };
        let Some(target_pin_index) = property(edge_export, "OutputPin").and_then(object_ref_index)
        else {
            unresolved_edge_references += 1;
            continue;
        };
        let (Some(source_node_index), Some(target_node_index)) = (
            pin_to_node.get(&source_pin_index).copied(),
            pin_to_node.get(&target_pin_index).copied(),
        ) else {
            unresolved_edge_references += 1;
            continue;
        };

        // UPCGEdge serializes the producer as InputPin and the consumer as OutputPin.
        // Preserve that engine-defined direction instead of inferring it from export order.
        edges.push(PcgEdge {
            index: edge_export.index,
            name: edge_export.name.clone(),
            source_node_index,
            source_pin_index,
            target_node_index,
            target_pin_index,
        });
    }
    edges.sort_by_key(|edge| edge.index);

    PcgGraph {
        index: graph.index,
        name: graph.name.clone(),
        full_name: graph.full_name.clone(),
        nodes_array_count,
        default_node_count,
        base_node_export_count: nodes
            .iter()
            .filter(|node| node.class == PCG_NODE_CLASS)
            .count(),
        nodes,
        edges,
        unresolved_node_references,
        unresolved_pin_references,
        unresolved_edge_references,
    }
}

fn build_node(
    node: &AssetExport,
    by_index: &BTreeMap<i32, &AssetExport>,
) -> (PcgNode, usize, BTreeSet<i32>, usize) {
    let input_value = property(node, "InputPins");
    let output_value = property(node, "OutputPins");
    let expected_pins = input_value.and_then(array).map_or(0, <[DecodedValue]>::len)
        + output_value
            .and_then(array)
            .map_or(0, <[DecodedValue]>::len);
    let input_refs = input_value.map(object_ref_indices).unwrap_or_default();
    let output_refs = output_value.map(object_ref_indices).unwrap_or_default();
    let resolved_ref_count = input_refs.len() + output_refs.len();
    let mut unresolved_pin_references = expected_pins.saturating_sub(resolved_ref_count);
    let mut unresolved_edge_references = 0;
    let mut edge_refs = BTreeSet::new();
    let mut pins = Vec::new();

    for (pin_index, direction) in input_refs
        .into_iter()
        .map(|index| (index, PinDirection::Input))
        .chain(
            output_refs
                .into_iter()
                .map(|index| (index, PinDirection::Output)),
        )
    {
        let Some(pin_export) = by_index.get(&pin_index).copied() else {
            unresolved_pin_references += 1;
            continue;
        };
        if pin_export.class != PCG_PIN_CLASS {
            unresolved_pin_references += 1;
            continue;
        }
        let (pin, pin_edges, missing_edges) = build_pin(pin_export, node.index, direction);
        edge_refs.extend(pin_edges);
        unresolved_edge_references += missing_edges;
        pins.push(pin);
    }

    // `SettingsInterface` from UE5.2; UE5.1 nodes point at `DefaultSettings`.
    let settings =
        property(node, "SettingsInterface").or_else(|| property(node, "DefaultSettings"));
    (
        PcgNode {
            index: node.index,
            name: node.name.clone(),
            full_name: node.full_name.clone(),
            class: node.class.clone(),
            position_x: property(node, "PositionX").and_then(integer),
            position_y: property(node, "PositionY").and_then(integer),
            settings_index: settings.and_then(object_ref_index),
            settings_path: settings.and_then(object_ref_path).map(str::to_owned),
            pins,
        },
        unresolved_pin_references,
        edge_refs,
        unresolved_edge_references,
    )
}

fn build_pin(
    pin: &AssetExport,
    owning_node_index: i32,
    direction: PinDirection,
) -> (PcgPin, Vec<i32>, usize) {
    let node_index = property(pin, "Node")
        .and_then(object_ref_index)
        .unwrap_or(owning_node_index);
    let edges_value = property(pin, "Edges");
    let expected_edges = edges_value.and_then(array).map_or(0, <[DecodedValue]>::len);
    let edge_indices = edges_value.map(object_ref_indices).unwrap_or_default();
    let missing_edges = expected_edges.saturating_sub(edge_indices.len());
    let pin_properties = property(pin, "Properties");
    let label = pin_properties
        .and_then(|value| nested_property(value, "Label"))
        .and_then(string)
        .map(str::to_owned);
    // An enum name through UE5.6, a struct (`FPCGDataTypeIdentifier`) from 5.7;
    // reading it as a string only dropped every 5.7+ pin's type.
    let allowed_types = pin_properties
        .and_then(|value| nested_property(value, "AllowedTypes"))
        .filter(|value| !matches!(value, DecodedValue::Null))
        .cloned();
    let status = pin_properties
        .and_then(|value| nested_property(value, "PinStatus"))
        .and_then(string)
        .map(str::to_owned);
    let tooltip = pin_properties
        .and_then(|value| nested_property(value, "Tooltip"))
        .and_then(text);

    (
        PcgPin {
            index: pin.index,
            name: pin.name.clone(),
            full_name: pin.full_name.clone(),
            node_index,
            direction,
            label,
            allowed_types,
            status,
            tooltip,
            edge_indices: edge_indices.clone(),
        },
        edge_indices,
        missing_edges,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ValueMap;
    use crate::model::{AssetProperty, OpaqueByteRange, OpaqueReason, OpaqueValue};

    #[test]
    fn graph_closure_keeps_subclass_nodes_and_engine_edge_direction() {
        let exports = vec![
            export(
                1,
                "Graph",
                PCG_GRAPH_CLASS,
                0,
                vec![
                    prop("Nodes", "ArrayProperty", refs(&[(4, "Graph.Custom")])),
                    prop("InputNode", "ObjectProperty", object_ref(2, "Graph.Input")),
                    prop(
                        "OutputNode",
                        "ObjectProperty",
                        object_ref(3, "Graph.Output"),
                    ),
                    prop(
                        "UserParameters",
                        "StructProperty(InstancedPropertyBag(/Script/CoreUObject))",
                        property_bag(8),
                    ),
                ],
            ),
            export(2, "Input", PCG_NODE_CLASS, 1, vec![]),
            export(
                3,
                "Output",
                PCG_NODE_CLASS,
                1,
                vec![prop(
                    "InputPins",
                    "ArrayProperty",
                    refs(&[(11, "Graph.Output.In")]),
                )],
            ),
            export(
                4,
                "Custom",
                "/Script/PCG.PCGSpawnActorNode",
                1,
                vec![prop(
                    "OutputPins",
                    "ArrayProperty",
                    refs(&[(10, "Graph.Custom.Out")]),
                )],
            ),
            export(
                10,
                "Out",
                PCG_PIN_CLASS,
                4,
                vec![
                    prop("Node", "ObjectProperty", object_ref(4, "Graph.Custom")),
                    prop("Edges", "ArrayProperty", refs(&[(12, "Graph.Edge")])),
                    prop(
                        "Properties",
                        "StructProperty(PCGPinProperties(/Script/PCG))",
                        struct_value(
                            "PCGPinProperties",
                            vec![prop("Label", "NameProperty", text_value("Out"))],
                        ),
                    ),
                ],
            ),
            export(
                11,
                "In",
                PCG_PIN_CLASS,
                3,
                vec![
                    prop("Node", "ObjectProperty", object_ref(3, "Graph.Output")),
                    prop("Edges", "ArrayProperty", refs(&[(12, "Graph.Edge")])),
                    prop(
                        "Properties",
                        "StructProperty(PCGPinProperties(/Script/PCG))",
                        struct_value(
                            "PCGPinProperties",
                            vec![prop("Label", "NameProperty", text_value("In"))],
                        ),
                    ),
                ],
            ),
            export(
                12,
                "Edge",
                PCG_EDGE_CLASS,
                10,
                vec![
                    prop(
                        "InputPin",
                        "ObjectProperty",
                        object_ref(10, "Graph.Custom.Out"),
                    ),
                    prop(
                        "OutputPin",
                        "ObjectProperty",
                        object_ref(11, "Graph.Output.In"),
                    ),
                ],
            ),
        ];

        let result = build_pcg_graphs(&exports);
        let graph = &result.graphs[0];
        assert_eq!(graph.nodes_array_count, 1);
        assert_eq!(graph.default_node_count, 2);
        assert_eq!(graph.nodes.len(), 3);
        assert_eq!(graph.base_node_export_count, 2);
        assert_eq!(graph.nodes.iter().flat_map(|node| &node.pins).count(), 2);
        assert_eq!(
            graph.edges,
            vec![PcgEdge {
                index: 12,
                name: "Edge".into(),
                source_node_index: 4,
                source_pin_index: 10,
                target_node_index: 3,
                target_pin_index: 11,
            }]
        );
        assert_eq!(result.known_opaque.len(), 1);
        assert_eq!(
            result.known_opaque[0].path,
            "/exports/1/properties/UserParameters/serialized_data"
        );
    }

    fn export(
        index: i32,
        name: &str,
        class: &str,
        outer_index: i32,
        properties: Vec<AssetProperty>,
    ) -> AssetExport {
        AssetExport {
            index,
            name: name.into(),
            class: class.into(),
            super_name: String::new(),
            template_name: String::new(),
            outer_index,
            outer_name: String::new(),
            full_name: format!("Graph.{name}"),
            is_asset: index == 1,
            serialization: None,
            object_guid: None,
            property_status: None,
            properties,
            source_files: None,
            metadata: None,
            redirector_destination: None,
            sparse_class_data: None,
            member: None,
            script: None,
        }
    }

    fn prop(name: &str, type_name: &str, value: DecodedValue) -> AssetProperty {
        AssetProperty {
            name: name.into(),
            type_name: type_name.into(),
            array_index: 0,
            value,
            guid: None,
        }
    }

    fn object_ref(index: i32, path: &str) -> DecodedValue {
        DecodedValue::Object(ValueMap::from_iter([
            ("index", DecodedValue::Integer(index.into())),
            ("ref", text_value(path)),
        ]))
    }

    fn refs(values: &[(i32, &str)]) -> DecodedValue {
        DecodedValue::Array(
            values
                .iter()
                .map(|(index, path)| object_ref(*index, path))
                .collect(),
        )
    }

    #[test]
    fn property_bag_gap_collapses_with_the_generic_value_walk() {
        let bag = prop(
            "UserParameters",
            "StructProperty(InstancedPropertyBag(/Script/CoreUObject))",
            property_bag(8),
        );
        let path = "/exports/1/properties/UserParameters";
        let mut walked = Vec::new();
        crate::analysis::opaque::collect_opaque_value(
            &bag.value,
            path,
            Some(&bag.type_name),
            crate::model::KnownOpaqueKind::PropertyValue,
            &mut walked,
        );
        let exports = vec![export(1, "Graph", PCG_GRAPH_CLASS, 0, vec![bag])];
        let mut merged = walked;
        merged.extend(build_pcg_graphs(&exports).known_opaque);
        assert_eq!(merged.len(), 2);

        crate::analysis::opaque::dedupe_known_opaque(&mut merged);

        assert_eq!(merged.len(), 1, "{merged:#?}");
        assert_eq!(merged[0].path, format!("{path}/serialized_data"));
    }

    fn struct_value(name: &str, properties: Vec<AssetProperty>) -> DecodedValue {
        DecodedValue::Object(ValueMap::from_iter([
            ("@struct", text_value(name)),
            (
                "properties",
                DecodedValue::Array(properties.into_iter().map(property_entry).collect()),
            ),
        ]))
    }

    fn property_entry(property: AssetProperty) -> DecodedValue {
        DecodedValue::Object(ValueMap::from_iter([
            ("name", text_value(&property.name)),
            ("type", text_value(&property.type_name)),
            ("value", property.value),
        ]))
    }

    fn property_bag(size: i64) -> DecodedValue {
        DecodedValue::Object(ValueMap::from_iter([
            ("has_data", DecodedValue::Bool(true)),
            (
                "serialized_data",
                DecodedValue::opaque(OpaqueValue {
                    reason: OpaqueReason::RegistryDependentPayload,
                    message: "test property bag".into(),
                    type_name: Some("InstancedPropertyBag".into()),
                    byte_range: OpaqueByteRange {
                        start: 0,
                        end: size as u64,
                        size: size as u64,
                        preview: String::new(),
                    },
                }),
            ),
        ]))
    }

    fn text_value(value: &str) -> DecodedValue {
        DecodedValue::String(value.into())
    }
}
