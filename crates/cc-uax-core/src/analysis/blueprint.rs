use super::typed::{
    array, float, nested_properties, nested_property, object_ref_index, object_ref_path, property,
    string,
};
use crate::blueprint_models::*;
use crate::decode::is_anim_graph_node_class;
use crate::graph_models::LogicGraph;
use crate::model::{AssetExport, AssetProperty};
use std::collections::{BTreeSet, HashMap};

const MACRO_CLASS: &str = "/Script/BlueprintGraph.K2Node_MacroInstance";
const TIMELINE_NODE_CLASS: &str = "/Script/BlueprintGraph.K2Node_Timeline";
const TIMELINE_CLASS: &str = "/Script/Engine.TimelineTemplate";

fn evidence(export: &AssetExport, path: impl Into<String>) -> BlueprintEvidence {
    BlueprintEvidence {
        export_index: export.index,
        property_path: path.into(),
    }
}

fn reference(export: &AssetExport, name: &str) -> Option<String> {
    property(export, name)
        .and_then(object_ref_path)
        .map(str::to_owned)
}

fn saved_configuration(export: &AssetExport) -> Vec<AssetProperty> {
    export
        .properties
        .iter()
        .filter(|p| {
            !matches!(
                p.name.as_str(),
                "NodePosX"
                    | "NodePosY"
                    | "NodeGuid"
                    | "NodeComment"
                    | "NodeWidth"
                    | "NodeHeight"
                    | "bCommentBubbleVisible"
                    | "bCommentBubblePinned"
                    | "bHasCompilerMessage"
                    | "ErrorType"
                    | "ErrorMsg"
            )
        })
        .cloned()
        .collect()
}

pub(super) fn build_blueprint_semantics(
    exports: &[AssetExport],
    graphs: &[LogicGraph],
) -> Option<BlueprintSemantics> {
    let mut result = BlueprintSemantics::default();
    let local_graphs: HashMap<_, _> = graphs.iter().map(|graph| (graph.index, graph)).collect();
    let mut macro_targets = BTreeSet::new();
    for export in exports {
        if export.class == MACRO_CLASS {
            let value = property(export, "MacroGraphReference");
            let target = value.and_then(|v| nested_property(v, "MacroGraph"));
            let index = target.and_then(object_ref_index);
            if let Some(index) = index {
                macro_targets.insert(index);
            }
            let path = target.and_then(object_ref_path).map(str::to_owned);
            let resolution = if index.is_some_and(|index| local_graphs.contains_key(&index)) {
                MacroTargetResolution::LocalGraph
            } else if path.as_ref().is_some_and(|path| path.starts_with('/')) {
                MacroTargetResolution::ExternalPackage
            } else {
                MacroTargetResolution::Unresolved
            };
            result.macros.push(BlueprintMacroInstance {
                node_index: export.index,
                node_path: export.full_name.clone(),
                owner_graph: export.outer_name.clone(),
                target_graph: path,
                target_blueprint: value
                    .and_then(|v| nested_property(v, "GraphBlueprint"))
                    .and_then(object_ref_path)
                    .map(str::to_owned),
                target_guid: value
                    .and_then(|v| nested_property(v, "GraphGuid"))
                    .and_then(string)
                    .map(str::to_owned),
                resolution,
                wildcard_type: property(export, "ResolvedWildcardType").cloned(),
                evidence: evidence(export, "MacroGraphReference"),
            });
        }
        if let Some(declarations) = property(export, "NewVariables").and_then(array) {
            for (index, declaration) in declarations.iter().enumerate() {
                result.variables.push(BlueprintVariable {
                    blueprint_index: export.index,
                    blueprint_path: export.full_name.clone(),
                    name: nested_property(declaration, "VarName")
                        .and_then(string)
                        .map(str::to_owned),
                    pin_type: nested_property(declaration, "VarType").cloned(),
                    declaration_default: nested_property(declaration, "DefaultValue").cloned(),
                    evidence: evidence(export, format!("NewVariables[{index}]")),
                });
            }
        }
        if let Some(declared_graphs) = property(export, "MacroGraphs").and_then(array) {
            macro_targets.extend(declared_graphs.iter().filter_map(object_ref_index));
        }
        if export.class == TIMELINE_CLASS {
            result.timelines.push(timeline(export, exports));
        }
        if matches!(
            export.class.as_str(),
            "/Script/Engine.CurveFloat"
                | "/Script/Engine.CurveVector"
                | "/Script/Engine.CurveLinearColor"
        ) {
            result.curves.push(curve(export));
        }
        if is_anim_graph_node_class(&export.class) {
            result.animation_nodes.push(animation_node(export, graphs));
        }
    }
    for index in macro_targets {
        if let Some(graph) = local_graphs.get(&index) {
            let nodes: BTreeSet<_> = graph.nodes.iter().map(|node| node.index).collect();
            let calls = result
                .macros
                .iter()
                .filter(|m| nodes.contains(&m.node_index))
                .filter_map(|m| m.target_graph.clone())
                .collect::<BTreeSet<_>>();
            result.macro_bodies.push(BlueprintMacroBody {
                graph_index: index,
                graph_path: graph.full_name.clone(),
                node_indices: nodes.into_iter().collect(),
                called_graphs: calls.into_iter().collect(),
            });
        }
    }
    (!result.macros.is_empty()
        || !result.macro_bodies.is_empty()
        || !result.timelines.is_empty()
        || !result.curves.is_empty()
        || !result.animation_nodes.is_empty()
        || !result.variables.is_empty())
    .then_some(result)
}

fn timeline(export: &AssetExport, exports: &[AssetExport]) -> BlueprintTimeline {
    let variable_name = property(export, "VariableName")
        .and_then(string)
        .map(str::to_owned);
    let mut tracks = Vec::new();
    for (field, kind, curve_field) in [
        ("EventTracks", "event", "CurveKeys"),
        ("FloatTracks", "float", "CurveFloat"),
        ("VectorTracks", "vector", "CurveVector"),
        ("LinearColorTracks", "linear_color", "CurveLinearColor"),
    ] {
        for (index, value) in property(export, field)
            .and_then(array)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let curve = nested_property(value, curve_field);
            tracks.push(BlueprintTimelineTrack {
                kind: kind.to_owned(),
                name: nested_property(value, "TrackName")
                    .and_then(string)
                    .map(str::to_owned),
                property_name: nested_property(value, "PropertyName")
                    .and_then(string)
                    .map(str::to_owned),
                curve_path: curve.and_then(object_ref_path).map(str::to_owned),
                curve_index: curve.and_then(object_ref_index),
                configuration: nested_properties(value),
                evidence: evidence(export, format!("{field}[{index}]")),
            });
        }
    }
    let node_indices = exports
        .iter()
        .filter(|node| {
            node.class == TIMELINE_NODE_CLASS
                && timeline_template_for_node(node, exports) == Some(export.index)
        })
        .map(|node| node.index)
        .collect();
    BlueprintTimeline {
        template_index: export.index,
        template_path: export.full_name.clone(),
        variable_name,
        node_indices,
        length: property(export, "TimelineLength").and_then(float),
        settings: export
            .properties
            .iter()
            .filter(|p| {
                !matches!(
                    p.name.as_str(),
                    "EventTracks" | "FloatTracks" | "VectorTracks" | "LinearColorTracks"
                )
            })
            .cloned()
            .collect(),
        tracks,
        evidence: evidence(export, "properties"),
    }
}

fn timeline_template_for_node(node: &AssetExport, exports: &[AssetExport]) -> Option<i32> {
    // UBlueprint resolves through Timelines and template names. TimelineGuid is
    // copy/paste metadata and may be stale in a saved package.
    let name = property(node, "TimelineName").and_then(string)?;
    let template_name = format!("{name}_Template");
    let mut current = node.outer_index;
    let mut visited = BTreeSet::new();
    while visited.insert(current) {
        let owner = exports.iter().find(|export| export.index == current)?;
        if owner.class.ends_with("Blueprint") {
            let templates = property(owner, "Timelines").and_then(array)?;
            return templates
                .iter()
                .filter_map(object_ref_index)
                .find(|index| {
                    exports.iter().any(|template| {
                        template.index == *index
                            && template.class == TIMELINE_CLASS
                            && template.name.eq_ignore_ascii_case(&template_name)
                    })
                })
                .or_else(|| {
                    templates.iter().filter_map(object_ref_index).find(|index| {
                        exports.iter().any(|template| {
                            template.index == *index
                                && template.class == TIMELINE_CLASS
                                && template.name.eq_ignore_ascii_case(name)
                        })
                    })
                });
        }
        current = owner.outer_index;
    }
    None
}

fn curve(export: &AssetExport) -> BlueprintCurve {
    let channels = export
        .properties
        .iter()
        .filter(|p| matches!(p.name.as_str(), "FloatCurve" | "FloatCurves"))
        .map(|p| BlueprintCurveChannel {
            name: p.name.clone(),
            array_index: p.array_index,
            default_value: nested_property(&p.value, "DefaultValue").cloned(),
            pre_infinity: nested_property(&p.value, "PreInfinityExtrap").cloned(),
            post_infinity: nested_property(&p.value, "PostInfinityExtrap").cloned(),
            keys: nested_property(&p.value, "Keys")
                .and_then(array)
                .unwrap_or_default()
                .to_vec(),
            evidence: evidence(export, format!("{}[{}]", p.name, p.array_index)),
        })
        .collect();
    BlueprintCurve {
        export_index: export.index,
        object_path: export.full_name.clone(),
        class: export.class.clone(),
        channels,
    }
}

fn animation_node(export: &AssetExport, graphs: &[LogicGraph]) -> BlueprintAnimationNode {
    let role = match export.class.rsplit('.').next().unwrap_or_default() {
        "AnimGraphNode_StateMachine" => "state_machine",
        "AnimStateNode" => "state",
        "AnimStateTransitionNode" => "transition",
        "AnimStateEntryNode" => "entry",
        "AnimStateConduitNode" => "conduit",
        "AnimStateAliasNode" => "alias",
        _ => "animation",
    };
    let mut incoming = BTreeSet::new();
    let mut outgoing = BTreeSet::new();
    for graph in graphs {
        for edge in &graph.edges {
            if edge.to.node_index == export.index {
                incoming.insert(edge.from.node_index);
            }
            if edge.from.node_index == export.index {
                outgoing.insert(edge.to.node_index);
            }
        }
    }
    BlueprintAnimationNode {
        node_index: export.index,
        node_path: export.full_name.clone(),
        class: export.class.clone(),
        role: role.to_owned(),
        owner_graph: export.outer_name.clone(),
        bound_graph: reference(export, "BoundGraph"),
        state_machine_graph: reference(export, "EditorStateMachineGraph"),
        incoming_nodes: incoming.into_iter().collect(),
        outgoing_nodes: outgoing.into_iter().collect(),
        configuration: saved_configuration(export),
        evidence: evidence(export, "properties"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph_models::{EdgeKind, GraphEdge, GraphEndpoint};
    use crate::model::DecodedValue;
    use crate::structured_value::json;

    fn export(index: i32, class: &str, properties: Vec<AssetProperty>) -> AssetExport {
        AssetExport {
            index,
            name: format!("Object{index}"),
            class: class.to_owned(),
            super_name: String::new(),
            template_name: String::new(),
            outer_index: 0,
            outer_name: "BP_C".to_owned(),
            full_name: format!("BP.Object{index}"),
            is_asset: false,
            serialization: None,
            object_guid: None,
            property_status: None,
            properties,
            source_files: None,
            metadata: None,
            member: None,
            script: None,
            redirector_destination: None,
            sparse_class_data: None,
        }
    }

    fn prop(name: &str, value: DecodedValue) -> AssetProperty {
        AssetProperty {
            name: name.to_owned(),
            type_name: String::new(),
            array_index: 0,
            value,
            guid: None,
        }
    }

    fn graph(index: i32) -> LogicGraph {
        LogicGraph {
            index,
            name: "Shared".to_owned(),
            full_name: format!("BP.Graph{index}"),
            nodes: Vec::new(),
            edges: Vec::new(),
            excluded_cross_graph_links: 0,
            unresolved_links: 0,
        }
    }

    #[test]
    fn macro_targets_keep_local_and_external_identity() {
        let local = export(
            2,
            MACRO_CLASS,
            vec![prop(
                "MacroGraphReference",
                json!({"properties":[
            {"name":"MacroGraph","value":{"index":8,"ref":"BP.Graph8"}},
            {"name":"GraphGuid","value":"1234"}]}),
            )],
        );
        let external = export(
            3,
            MACRO_CLASS,
            vec![prop(
                "MacroGraphReference",
                json!({"properties":[
            {"name":"MacroGraph","value":{"index":-2,"ref":"/Engine/StandardMacros.StandardMacros.ForEach"}}]}),
            )],
        );
        let result = build_blueprint_semantics(&[local, external], &[graph(8)]).unwrap();
        assert_eq!(
            result.macros[0].resolution,
            MacroTargetResolution::LocalGraph
        );
        assert_eq!(
            result.macros[1].resolution,
            MacroTargetResolution::ExternalPackage
        );
        assert_eq!(result.macro_bodies[0].graph_index, 8);
        assert_eq!(result.macros[0].target_guid.as_deref(), Some("1234"));
    }

    #[test]
    fn timelines_use_owner_declarations_and_names_despite_stale_copy_guids() {
        let mut template = export(
            1,
            TIMELINE_CLASS,
            vec![
                prop("VariableName", json!("Move")),
                prop("TimelineGuid", json!("a")),
                prop(
                    "FloatTracks",
                    json!([{"properties":[
                {"name":"TrackName","value":"Speed"},{"name":"CurveFloat","value":{"index":5,"ref":"BP_C.Curve"}}]}]),
                ),
            ],
        );
        template.name = "Move_Template".to_owned();
        let mut node = export(
            2,
            TIMELINE_NODE_CLASS,
            vec![
                prop("TimelineName", json!("Move")),
                prop("TimelineGuid", json!("stale_copy_guid")),
            ],
        );
        node.outer_index = 4;
        let mut unrelated = export(
            3,
            TIMELINE_NODE_CLASS,
            vec![
                prop("TimelineName", json!("Move")),
                prop("TimelineGuid", json!("a")),
            ],
        );
        unrelated.outer_index = 5;
        let blueprint = export(
            4,
            "/Script/Engine.Blueprint",
            vec![prop(
                "Timelines",
                json!([{"index":1,"ref":"BP_C.Move_Template"}]),
            )],
        );
        let other_blueprint = export(
            5,
            "/Script/Engine.Blueprint",
            vec![prop("Timelines", json!([]))],
        );
        let result = build_blueprint_semantics(
            &[
                template.clone(),
                node.clone(),
                unrelated,
                blueprint.clone(),
                other_blueprint,
            ],
            &[],
        )
        .unwrap();
        let timeline = &result.timelines[0];
        assert_eq!(timeline.node_indices, [2]);
        assert_eq!(timeline.length, None);
        assert_eq!(timeline.tracks[0].curve_index, Some(5));
        assert_eq!(timeline.tracks[0].name.as_deref(), Some("Speed"));
        assert!(!timeline.settings.iter().any(|p| p.name == "bAutoPlay"));
        template.name = "Move".to_owned();
        let legacy = build_blueprint_semantics(&[template, node, blueprint], &[]).unwrap();
        assert_eq!(legacy.timelines[0].node_indices, [2]);
    }

    #[test]
    fn curve_channels_keep_static_array_indices_and_tangents() {
        let mut channel = prop(
            "FloatCurves",
            json!({"properties":[{"name":"Keys","value":[{"time":0.0,"value":1.0,"leave_tangent":2.5}]}]}),
        );
        channel.array_index = 2;
        let curve = export(4, "/Script/Engine.CurveVector", vec![channel]);
        let result = build_blueprint_semantics(&[curve], &[]).unwrap();
        assert_eq!(result.curves[0].channels[0].array_index, 2);
        assert_eq!(
            result.curves[0].channels[0].keys[0]["leave_tangent"].as_f64(),
            Some(2.5)
        );
        assert_eq!(result.curves[0].channels[0].default_value, None);
    }

    #[test]
    fn animation_links_use_export_indices_not_shared_graph_names() {
        let node = export(
            4,
            "/Script/AnimGraph.AnimStateTransitionNode",
            vec![
                prop("BoundGraph", json!({"index":9,"ref":"BP.Transition"})),
                prop("CrossfadeDuration", json!(0.25)),
            ],
        );
        let mut a = graph(7);
        let mut b = graph(8);
        a.edges.push(GraphEdge {
            kind: EdgeKind::Data,
            from: GraphEndpoint {
                node_index: 3,
                pin_id: "out".to_owned(),
            },
            to: GraphEndpoint {
                node_index: 4,
                pin_id: "in".to_owned(),
            },
        });
        b.edges.push(GraphEdge {
            kind: EdgeKind::Data,
            from: GraphEndpoint {
                node_index: 10,
                pin_id: "out".to_owned(),
            },
            to: GraphEndpoint {
                node_index: 11,
                pin_id: "in".to_owned(),
            },
        });
        let result = build_blueprint_semantics(&[node], &[a, b]).unwrap();
        assert_eq!(result.animation_nodes[0].incoming_nodes, [3]);
        assert_eq!(result.animation_nodes[0].role, "transition");
        assert_eq!(
            result.animation_nodes[0].bound_graph.as_deref(),
            Some("BP.Transition")
        );
    }

    #[test]
    fn plugin_module_animation_nodes_are_listed_but_graphs_are_not() {
        let result = build_blueprint_semantics(
            &[
                export(
                    1,
                    "/Script/ControlRigDeveloper.AnimGraphNode_ControlRig",
                    vec![],
                ),
                export(2, "/Script/IKRigDeveloper.AnimGraphNode_IKRig", vec![]),
                export(3, "/Script/AnimGraph.AnimationStateMachineGraph", vec![]),
            ],
            &[],
        )
        .unwrap();
        let listed: Vec<_> = result
            .animation_nodes
            .iter()
            .map(|node| (node.node_index, node.role.as_str()))
            .collect();
        assert_eq!(listed, [(1, "animation"), (2, "animation")]);
    }

    #[test]
    fn variable_declarations_do_not_invent_cdo_defaults() {
        let blueprint = export(
            1,
            "/Script/Engine.Blueprint",
            vec![prop(
                "NewVariables",
                json!([
            {"properties":[{"name":"VarName","value":"Speed"}]}]),
            )],
        );
        let result = build_blueprint_semantics(&[blueprint], &[]).unwrap();
        assert_eq!(result.variables[0].name.as_deref(), Some("Speed"));
        assert_eq!(result.variables[0].declaration_default, None);
    }
}
