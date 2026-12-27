use super::typed::{
    array, boolean, collect_property_bag_gaps, float, nested_properties, nested_property, object,
    object_ref_index, object_ref_indices, object_ref_path, property, resolved_object_refs,
    saved_object_index, string,
};
use crate::diagnostic::{Diagnostic, DiagnosticCode};
use crate::graph_models::{
    StateTreeCondition, StateTreeGraph, StateTreeState, StateTreeStateLink, StateTreeTask,
    StateTreeTransition,
};
use crate::model::{AssetExport, AssetProperty, DecodedValue, KnownOpaque, PropertyDecodeStatus};
use std::collections::{BTreeMap, BTreeSet};

const STATE_TREE_CLASS: &str = "/Script/StateTreeModule.StateTree";
const STATE_TREE_EDITOR_DATA_CLASS: &str = "/Script/StateTreeEditorModule.StateTreeEditorData";
const STATE_TREE_STATE_CLASS: &str = "/Script/StateTreeEditorModule.StateTreeState";

#[derive(Default)]
pub(crate) struct StateTreeAdapterResult {
    pub(crate) graph_exports_total: usize,
    pub(crate) graphs_decoded: usize,
    pub(crate) state_exports_total: usize,
    pub(crate) states_incomplete: usize,
    pub(crate) graphs: Vec<StateTreeGraph>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    /// PropertyBag payloads that stayed opaque. StateTree carries its parameters
    /// and node bindings in bags, so these are missing semantics and must block
    /// the capability the same way PCG's do.
    pub(crate) known_opaque: Vec<KnownOpaque>,
}

pub(crate) fn build_state_tree_graphs(exports: &[AssetExport]) -> StateTreeAdapterResult {
    let graph_exports = exports
        .iter()
        .filter(|export| export.class == STATE_TREE_CLASS)
        .collect::<Vec<_>>();
    let state_exports_total = exports
        .iter()
        .filter(|export| export.class == STATE_TREE_STATE_CLASS)
        .count();
    let states_incomplete = exports
        .iter()
        .filter(|export| {
            export.class == STATE_TREE_STATE_CLASS
                && matches!(
                    export.property_status,
                    Some(
                        PropertyDecodeStatus::NonTaggedPayload
                            | PropertyDecodeStatus::FailedAfterEntries
                    )
                )
        })
        .count();
    // A package can contain detached states even when it has no tree export.
    if graph_exports.is_empty() {
        return StateTreeAdapterResult {
            state_exports_total,
            states_incomplete,
            ..Default::default()
        };
    }
    let by_index = exports
        .iter()
        .map(|export| (export.index, export))
        .collect::<BTreeMap<_, _>>();
    let mut graphs_decoded = 0;
    let mut diagnostics = Vec::new();
    let mut graphs = graph_exports
        .iter()
        .map(|graph| {
            // Keep the saved index even if it names the wrong class or tree.
            // Only a verified editor object can own the states counted below.
            let editor_data_index = property(graph, "EditorData").and_then(saved_object_index);
            let editor_data = editor_data_index
                .filter(|index| *index > 0)
                .and_then(|index| by_index.get(&index).copied())
                .filter(|export| {
                    export.class == STATE_TREE_EDITOR_DATA_CLASS
                        && is_descendant_of(export, graph.index, &by_index)
                });
            if editor_data.is_some() {
                graphs_decoded += 1;
            } else {
                diagnostics.push(Diagnostic::warning(
                    DiagnosticCode::StateTreeEditorDataUnresolved,
                    format!("/exports/{}/properties/EditorData", graph.index),
                    "StateTree EditorData does not identify a saved StateTreeEditorData export owned by this tree",
                ));
            }
            build_graph(graph, editor_data_index, editor_data, exports, &by_index)
        })
        .collect::<Vec<_>>();
    graphs.sort_by_key(|graph| graph.index);

    StateTreeAdapterResult {
        graph_exports_total: graph_exports.len(),
        graphs_decoded,
        state_exports_total,
        states_incomplete,
        graphs,
        diagnostics,
        known_opaque: collect_property_bag_gaps(exports),
    }
}

fn build_graph(
    graph: &AssetExport,
    editor_data_index: Option<i32>,
    editor_data: Option<&AssetExport>,
    exports: &[AssetExport],
    by_index: &BTreeMap<i32, &AssetExport>,
) -> StateTreeGraph {
    let mut unresolved_state_references = usize::from(editor_data.is_none());

    let roots_value = editor_data.and_then(|export| property(export, "SubTrees"));
    let (root_state_indices, dropped_roots) = roots_value
        .map(resolved_object_refs)
        .unwrap_or_else(|| (Vec::new(), 0));
    unresolved_state_references += dropped_roots;

    // Tree-wide logic lives on the editor data, not on any state: without these a
    // report described a StateTree as having no global behaviour at all.
    let evaluators = editor_data
        .and_then(|export| property(export, "Evaluators"))
        .map(build_node_list)
        .unwrap_or_default();
    let global_tasks = editor_data
        .and_then(|export| property(export, "GlobalTasks"))
        .map(build_node_list)
        .unwrap_or_default();
    // UE5.6 moved the bag to `RootParameterPropertyBag`; 5.1–5.5 keep it inside
    // `RootParameters` (`FStateTreeStateParameters::Parameters`). Reading only the
    // new name reported every older tree as having no parameters.
    let root_parameters = editor_data
        .and_then(|export| {
            property(export, "RootParameterPropertyBag").or_else(|| {
                property(export, "RootParameters")
                    .and_then(|parameters| nested_property(parameters, "Parameters"))
            })
        })
        .map(nested_properties)
        .unwrap_or_default();

    let mut states = editor_data.map_or_else(Vec::new, |editor| {
        exports
            .iter()
            .filter(|export| {
                export.class == STATE_TREE_STATE_CLASS
                    && is_descendant_of(export, editor.index, by_index)
            })
            .map(build_state)
            .collect::<Vec<_>>()
    });
    states.sort_by_key(|state| state.index);
    let state_indices = states
        .iter()
        .map(|state| state.index)
        .collect::<BTreeSet<_>>();
    for root in &root_state_indices {
        if !state_indices.contains(root) {
            unresolved_state_references += 1;
        }
    }
    for state in &states {
        if state
            .parent_index
            .is_some_and(|index| !state_indices.contains(&index))
        {
            unresolved_state_references += 1;
        }
        unresolved_state_references += state
            .child_indices
            .iter()
            .filter(|index| !state_indices.contains(index))
            .count();
        unresolved_state_references += state.dropped_child_references;
    }

    StateTreeGraph {
        index: graph.index,
        name: graph.name.clone(),
        full_name: graph.full_name.clone(),
        editor_data_index,
        root_state_indices,
        evaluators,
        global_tasks,
        root_parameters,
        states,
        unresolved_state_references,
    }
}

fn build_node_list(value: &DecodedValue) -> Vec<StateTreeTask> {
    array(value).into_iter().flatten().map(build_task).collect()
}

fn is_descendant_of(
    export: &AssetExport,
    ancestor_index: i32,
    by_index: &BTreeMap<i32, &AssetExport>,
) -> bool {
    let mut current = export.outer_index;
    let mut visited = BTreeSet::new();
    while current > 0 && visited.insert(current) {
        if current == ancestor_index {
            return true;
        }
        current = by_index
            .get(&current)
            .map_or(0, |export| export.outer_index);
    }
    false
}

fn build_state(state: &AssetExport) -> StateTreeState {
    StateTreeState {
        index: state.index,
        export_name: state.name.clone(),
        name: property(state, "Name")
            .and_then(string)
            .unwrap_or(&state.name)
            .to_owned(),
        full_name: state.full_name.clone(),
        id: property(state, "ID").and_then(string).map(str::to_owned),
        parent_index: property(state, "Parent").and_then(object_ref_index),
        child_indices: property(state, "Children")
            .map(object_ref_indices)
            .unwrap_or_default(),
        dropped_child_references: property(state, "Children")
            .map_or(0, |value| resolved_object_refs(value).1),
        state_type: property(state, "Type").and_then(string).map(str::to_owned),
        selection_behavior: property(state, "SelectionBehavior")
            .and_then(string)
            .map(str::to_owned),
        enabled: property(state, "bEnabled").and_then(boolean),
        linked_subtree: property(state, "LinkedSubtree").map(build_state_link),
        linked_asset: non_null(property(state, "LinkedAsset")),
        // UE5.0 evaluators live on the state; from 5.1 they are on the editor data.
        evaluators: property(state, "Evaluators")
            .map(build_node_list)
            .unwrap_or_default(),
        tasks: property(state, "Tasks")
            .and_then(array)
            .into_iter()
            .flatten()
            .map(build_task)
            .collect(),
        // A state configured with the single-task layout leaves `Tasks` empty, so
        // reading only `Tasks` reported a state that does nothing.
        single_task: property(state, "SingleTask")
            .filter(|value| nested_property(value, "Node").is_some())
            .map(build_task),
        enter_conditions: property(state, "EnterConditions")
            .and_then(array)
            .into_iter()
            .flatten()
            .map(build_condition)
            .collect(),
        considerations: property(state, "Considerations")
            .and_then(array)
            .into_iter()
            .flatten()
            .map(build_condition)
            .collect(),
        transitions: property(state, "Transitions")
            .and_then(array)
            .into_iter()
            .flatten()
            .map(build_transition)
            .collect(),
    }
}

fn build_task(value: &DecodedValue) -> StateTreeTask {
    let inst = build_node_instance(value, "bTaskEnabled");
    StateTreeTask {
        id: inst.id,
        name: inst.name,
        type_name: inst.type_name,
        instance_type_name: inst.instance_type_name,
        instance_object: inst.instance_object,
        enabled: inst.enabled,
        node_properties: inst.node_properties,
        instance_properties: inst.instance_properties,
    }
}

fn build_condition(value: &DecodedValue) -> StateTreeCondition {
    let inst = build_node_instance(value, "bConditionEnabled");
    StateTreeCondition {
        id: inst.id,
        name: inst.name,
        type_name: inst.type_name,
        instance_type_name: inst.instance_type_name,
        instance_object: inst.instance_object,
        enabled: inst.enabled,
        node_properties: inst.node_properties,
        instance_properties: inst.instance_properties,
    }
}

struct NodeInstance {
    id: Option<String>,
    name: Option<String>,
    type_name: Option<String>,
    instance_type_name: Option<String>,
    instance_object: Option<DecodedValue>,
    enabled: Option<bool>,
    node_properties: Vec<AssetProperty>,
    instance_properties: Vec<AssetProperty>,
}

fn build_node_instance(value: &DecodedValue, primary_enabled_field: &str) -> NodeInstance {
    let node = nested_property(value, "Node");
    let instance = nested_property(value, "Instance");
    let node_properties = node.map(nested_properties).unwrap_or_default();
    let instance_properties = instance.map(nested_properties).unwrap_or_default();
    let enabled = asset_property(&node_properties, primary_enabled_field)
        .or_else(|| asset_property(&node_properties, "bEnabled"))
        .and_then(boolean);
    NodeInstance {
        id: nested_property(value, "ID")
            .and_then(string)
            .map(str::to_owned),
        name: asset_property(&node_properties, "Name")
            .and_then(string)
            .map(str::to_owned),
        type_name: node.and_then(instanced_struct_type),
        instance_type_name: instance.and_then(instanced_struct_type),
        instance_object: non_null(nested_property(value, "InstanceObject")),
        enabled,
        node_properties,
        instance_properties,
    }
}

/// `FStateTreeStateLink`. The kind field was `Type` through UE5.2 and is
/// `LinkType` from 5.3 (StateTreeTypes.h).
fn build_state_link(value: &DecodedValue) -> StateTreeStateLink {
    StateTreeStateLink {
        name: nested_property(value, "Name")
            .and_then(string)
            .map(str::to_owned),
        id: nested_property(value, "ID")
            .and_then(string)
            .map(str::to_owned),
        link_type: nested_property(value, "LinkType")
            .or_else(|| nested_property(value, "Type"))
            .and_then(string)
            .map(str::to_owned),
    }
}

fn build_transition(value: &DecodedValue) -> StateTreeTransition {
    let properties = nested_properties(value);
    let state_link = asset_property(&properties, "State").map(build_state_link);
    StateTreeTransition {
        id: asset_property(&properties, "ID")
            .and_then(string)
            .map(str::to_owned),
        // `Trigger` from UE5.1; UE5.0 spelled it `Event` (EStateTreeTransitionEvent).
        trigger: asset_property(&properties, "Trigger")
            .or_else(|| asset_property(&properties, "Event"))
            .and_then(string)
            .map(str::to_owned),
        priority: asset_property(&properties, "Priority")
            .and_then(string)
            .map(str::to_owned),
        target_name: state_link.as_ref().and_then(|link| link.name.clone()),
        target_id: state_link.as_ref().and_then(|link| link.id.clone()),
        link_type: state_link.as_ref().and_then(|link| link.link_type.clone()),
        enabled: asset_property(&properties, "bTransitionEnabled").and_then(boolean),
        // `DelayDuration` from UE5.3; `GateDelay` before.
        delay_seconds: asset_property(&properties, "DelayDuration")
            .or_else(|| asset_property(&properties, "GateDelay"))
            .and_then(float),
        delay_random_variance: asset_property(&properties, "DelayRandomVariance").and_then(float),
        conditions: asset_property(&properties, "Conditions")
            .and_then(array)
            .into_iter()
            .flatten()
            .map(build_condition)
            .collect(),
        properties,
    }
}

fn asset_property<'a>(properties: &'a [AssetProperty], name: &str) -> Option<&'a DecodedValue> {
    properties
        .iter()
        .find(|property| property.name == name)
        .map(|property| &property.value)
}

fn instanced_struct_type(value: &DecodedValue) -> Option<String> {
    object(value)
        .and_then(|value| value.get("script_struct"))
        .and_then(object_ref_path)
        .map(str::to_owned)
}

fn non_null(value: Option<&DecodedValue>) -> Option<DecodedValue> {
    value
        .filter(|value| !matches!(value, DecodedValue::Null))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ValueMap;

    #[test]
    fn only_resolved_editor_data_owned_by_the_tree_contributes_states_and_coverage() {
        for invalid in [-1, 2, 5, 99] {
            // Import, wrong class, another tree's editor, missing export.
            let exports = vec![
                export(
                    1,
                    "Broken",
                    STATE_TREE_CLASS,
                    0,
                    vec![prop("EditorData", object_ref(invalid, "Broken.EditorData"))],
                ),
                export(2, "WrongClass", "/Script/Engine.Actor", 1, vec![]),
                export(3, "WrongState", STATE_TREE_STATE_CLASS, 2, vec![]),
                export(
                    4,
                    "Valid",
                    STATE_TREE_CLASS,
                    0,
                    vec![prop("EditorData", object_ref(5, "Valid.EditorData"))],
                ),
                export(5, "EditorData", STATE_TREE_EDITOR_DATA_CLASS, 4, vec![]),
                export(6, "RightState", STATE_TREE_STATE_CLASS, 5, vec![]),
            ];
            let result = build_state_tree_graphs(&exports);
            let coverage = crate::analysis::coverage::compute_state_tree_coverage(&result);
            assert_eq!(result.graphs[0].editor_data_index, Some(invalid));
            assert!(result.graphs[0].states.is_empty());
            assert_eq!(result.graphs[0].unresolved_state_references, 1);
            assert_eq!(result.diagnostics.len(), 1);
            assert_eq!(
                result.diagnostics[0].path,
                "/exports/1/properties/EditorData"
            );
            assert_eq!(result.graphs[1].states[0].index, 6);
            assert_eq!(coverage.graphs_decoded, 1);
            assert_eq!(coverage.states_decoded, 1);
            assert!(coverage.is_partial(&result));
        }
    }

    #[test]
    fn editor_hierarchy_builds_tasks_conditions_and_transitions() {
        let task = editor_node(
            "/Script/StateTreeModule.StateTreeDelayTask",
            "Task",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "bTaskEnabled",
        );
        let enter_condition = editor_node(
            "/Script/StateTreeModule.StateTreeCompareBoolCondition",
            "Enter",
            "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
            "bConditionEnabled",
        );
        let transition_condition = editor_node(
            "/Script/StateTreeModule.StateTreeCompareBoolCondition",
            "Transition",
            "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
            "bConditionEnabled",
        );
        let transition = struct_value(
            "StateTreeTransition",
            vec![
                prop("ID", text_value("DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD")),
                prop("Trigger", text_value("EStateTreeTransitionTrigger::OnTick")),
                prop(
                    "Priority",
                    text_value("EStateTreeTransitionPriority::Normal"),
                ),
                prop(
                    "State",
                    struct_value(
                        "StateTreeStateLink",
                        vec![
                            prop("Name", text_value("Root")),
                            prop("ID", text_value("EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE")),
                            prop(
                                "LinkType",
                                text_value("EStateTreeTransitionType::GotoState"),
                            ),
                        ],
                    ),
                ),
                prop("bTransitionEnabled", DecodedValue::Bool(true)),
                prop("DelayDuration", DecodedValue::Float(0.25)),
                prop(
                    "Conditions",
                    DecodedValue::Array(vec![transition_condition]),
                ),
            ],
        );
        let exports = vec![
            export(
                1,
                "Tree",
                STATE_TREE_CLASS,
                0,
                vec![prop("EditorData", object_ref(2, "Tree.EditorData"))],
            ),
            export(
                2,
                "EditorData",
                STATE_TREE_EDITOR_DATA_CLASS,
                1,
                vec![prop("SubTrees", refs(&[(3, "Tree.EditorData.Root")]))],
            ),
            export(
                3,
                "State_0",
                STATE_TREE_STATE_CLASS,
                2,
                vec![
                    prop("Name", text_value("Root")),
                    prop("Children", refs(&[(4, "Tree.EditorData.Root.Child")])),
                    prop("Tasks", DecodedValue::Array(vec![task])),
                ],
            ),
            export(
                4,
                "State_1",
                STATE_TREE_STATE_CLASS,
                3,
                vec![
                    prop("Name", text_value("Child")),
                    prop("Parent", object_ref(3, "Tree.EditorData.Root")),
                    prop(
                        "EnterConditions",
                        DecodedValue::Array(vec![enter_condition]),
                    ),
                    prop("Transitions", DecodedValue::Array(vec![transition])),
                ],
            ),
        ];

        let result = build_state_tree_graphs(&exports);
        let graph = &result.graphs[0];
        assert_eq!(graph.root_state_indices, vec![3]);
        assert_eq!(graph.states.len(), 2);
        assert_eq!(graph.unresolved_state_references, 0);
        assert_eq!(
            graph
                .states
                .iter()
                .map(|state| state.tasks.len())
                .sum::<usize>(),
            1
        );
        assert_eq!(
            graph
                .states
                .iter()
                .map(|state| state.enter_conditions.len())
                .sum::<usize>(),
            1
        );
        let transition = &graph.states[1].transitions[0];
        assert_eq!(transition.target_name.as_deref(), Some("Root"));
        assert_eq!(transition.conditions.len(), 1);
        assert_eq!(transition.delay_seconds, Some(0.25));
    }

    // UStateTreeEditorData carries the tree-wide Evaluators and GlobalTasks and
    // UStateTreeState carries SingleTask and Considerations. Reading only `Tasks`,
    // `EnterConditions` and `Transitions` described a tree with global logic and a
    // single-task state as doing nothing at all.
    #[test]
    fn tree_wide_and_single_task_logic_is_decoded() {
        let node = |name: &str| {
            editor_node(
                "/Script/StateTreeModule.StateTreeDelayTask",
                name,
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "bTaskEnabled",
            )
        };
        let exports = vec![
            export(
                1,
                "Tree",
                STATE_TREE_CLASS,
                0,
                vec![prop("EditorData", object_ref(2, "Tree.EditorData"))],
            ),
            export(
                2,
                "EditorData",
                STATE_TREE_EDITOR_DATA_CLASS,
                1,
                vec![
                    prop("SubTrees", refs(&[(3, "Tree.EditorData.Root")])),
                    prop("Evaluators", DecodedValue::Array(vec![node("Eval")])),
                    prop("GlobalTasks", DecodedValue::Array(vec![node("Global")])),
                ],
            ),
            export(
                3,
                "State_0",
                STATE_TREE_STATE_CLASS,
                2,
                vec![
                    prop("Name", text_value("Root")),
                    prop("SingleTask", node("Only")),
                    prop(
                        "Considerations",
                        DecodedValue::Array(vec![editor_node(
                            "/Script/StateTreeModule.StateTreeConsideration",
                            "Utility",
                            "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
                            "bConditionEnabled",
                        )]),
                    ),
                ],
            ),
        ];

        let result = build_state_tree_graphs(&exports);
        let graph = &result.graphs[0];
        assert_eq!(graph.evaluators.len(), 1);
        assert_eq!(graph.evaluators[0].name.as_deref(), Some("Eval"));
        assert_eq!(graph.global_tasks.len(), 1);
        assert_eq!(graph.global_tasks[0].name.as_deref(), Some("Global"));

        let state = &graph.states[0];
        assert!(state.tasks.is_empty());
        assert_eq!(
            state
                .single_task
                .as_ref()
                .and_then(|task| task.name.clone()),
            Some("Only".to_string())
        );
        assert_eq!(state.considerations.len(), 1);
        assert_eq!(graph.unresolved_state_references, 0);
    }

    // The field names drifted across releases (StateTreeEditorData.h,
    // StateTreeState.h, StateTreeTypes.h on each branch): UE5.0 keeps evaluators on
    // the state and spells a transition's trigger `Event` and its delay
    // `GateDelay`; the state link's kind is `Type` through 5.2 and `LinkType` from
    // 5.3; the root parameters are `RootParameters.Parameters` from 5.1 to 5.5 and
    // `RootParameterPropertyBag` from 5.6; `LinkedSubtree` (5.1) and `LinkedAsset`
    // (5.5) name what a linked state runs. Reading only the newest spelling
    // reported every older tree as having no parameters, no evaluators, untimed
    // transitions and linked states with no target.
    #[test]
    fn older_release_layouts_are_read_through_their_own_field_names() {
        let task = editor_node(
            "/Script/StateTreeModule.StateTreeDelayTask",
            "Eval50",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "bTaskEnabled",
        );
        let transition_50 = struct_value(
            "StateTreeTransition",
            vec![
                prop(
                    "Event",
                    text_value("EStateTreeTransitionEvent::OnCompleted"),
                ),
                prop(
                    "State",
                    struct_value(
                        "StateTreeStateLink",
                        vec![
                            prop("Name", text_value("Root")),
                            prop("Type", text_value("EStateTreeTransitionType::GotoState")),
                        ],
                    ),
                ),
                prop("GateDelay", DecodedValue::Float(1.5)),
            ],
        );
        let exports = vec![
            export(
                1,
                "Tree",
                STATE_TREE_CLASS,
                0,
                vec![prop("EditorData", object_ref(2, "Tree.EditorData"))],
            ),
            export(
                2,
                "EditorData",
                STATE_TREE_EDITOR_DATA_CLASS,
                1,
                vec![
                    prop("SubTrees", refs(&[(3, "Tree.EditorData.Root")])),
                    // 5.1–5.5 shape: the bag nested inside FStateTreeStateParameters.
                    prop(
                        "RootParameters",
                        struct_value(
                            "StateTreeStateParameters",
                            vec![prop(
                                "Parameters",
                                struct_value(
                                    "InstancedPropertyBag",
                                    vec![prop("Speed", DecodedValue::Float(3.0))],
                                ),
                            )],
                        ),
                    ),
                ],
            ),
            export(
                3,
                "State_0",
                STATE_TREE_STATE_CLASS,
                2,
                vec![
                    prop("Name", text_value("Root")),
                    prop("Evaluators", DecodedValue::Array(vec![task])),
                    prop("Transitions", DecodedValue::Array(vec![transition_50])),
                    prop(
                        "LinkedSubtree",
                        struct_value(
                            "StateTreeStateLink",
                            vec![
                                prop("Name", text_value("Sub")),
                                prop("ID", text_value("FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF")),
                                prop(
                                    "LinkType",
                                    text_value("EStateTreeTransitionType::GotoState"),
                                ),
                            ],
                        ),
                    ),
                    prop("LinkedAsset", object_ref(-1, "/Game/ST_Other.ST_Other")),
                ],
            ),
        ];

        let result = build_state_tree_graphs(&exports);
        let graph = &result.graphs[0];
        assert_eq!(graph.root_parameters.len(), 1);
        assert_eq!(graph.root_parameters[0].name, "Speed");
        let state = &graph.states[0];
        assert_eq!(state.evaluators.len(), 1);
        assert_eq!(state.evaluators[0].name.as_deref(), Some("Eval50"));
        let transition = &state.transitions[0];
        assert_eq!(
            transition.trigger.as_deref(),
            Some("EStateTreeTransitionEvent::OnCompleted")
        );
        assert_eq!(transition.delay_seconds, Some(1.5));
        assert_eq!(
            transition.link_type.as_deref(),
            Some("EStateTreeTransitionType::GotoState")
        );
        let linked = state.linked_subtree.as_ref().expect("linked subtree");
        assert_eq!(linked.name.as_deref(), Some("Sub"));
        assert!(state.linked_asset.is_some());
        assert_eq!(graph.unresolved_state_references, 0);
    }

    // A `Children` entry that resolves to nothing is lost evidence, not a shorter
    // list: dropping it silently let a truncated array report zero unresolved
    // references, which RigVM already counted correctly.
    #[test]
    fn unresolvable_child_references_are_counted() {
        let exports = vec![
            export(
                1,
                "Tree",
                STATE_TREE_CLASS,
                0,
                vec![prop("EditorData", object_ref(2, "Tree.EditorData"))],
            ),
            export(
                2,
                "EditorData",
                STATE_TREE_EDITOR_DATA_CLASS,
                1,
                vec![prop("SubTrees", refs(&[(3, "Tree.EditorData.Root")]))],
            ),
            export(
                3,
                "State_0",
                STATE_TREE_STATE_CLASS,
                2,
                vec![
                    prop("Name", text_value("Root")),
                    // Two entries, only one of which is a usable export index.
                    prop(
                        "Children",
                        DecodedValue::Array(vec![
                            object_ref(4, "Tree.EditorData.Root.Child"),
                            DecodedValue::Null,
                        ]),
                    ),
                ],
            ),
            export(
                4,
                "State_1",
                STATE_TREE_STATE_CLASS,
                3,
                vec![prop("Name", text_value("Child"))],
            ),
        ];

        let result = build_state_tree_graphs(&exports);
        let graph = &result.graphs[0];
        assert_eq!(graph.states[0].child_indices, vec![4]);
        assert_eq!(graph.states[0].dropped_child_references, 1);
        assert_eq!(graph.unresolved_state_references, 1);
    }

    #[test]
    fn truncated_state_property_block_is_counted_as_incomplete() {
        let mut complete_state = export(
            3,
            "State_0",
            STATE_TREE_STATE_CLASS,
            2,
            vec![prop("Name", text_value("Root"))],
        );
        complete_state.property_status = Some(PropertyDecodeStatus::Complete);
        let mut truncated_state = export(
            4,
            "State_1",
            STATE_TREE_STATE_CLASS,
            2,
            vec![prop("Name", text_value("Child"))],
        );
        truncated_state.property_status = Some(PropertyDecodeStatus::FailedAfterEntries);
        let exports = vec![
            export(
                1,
                "Tree",
                STATE_TREE_CLASS,
                0,
                vec![prop("EditorData", object_ref(2, "Tree.EditorData"))],
            ),
            export(
                2,
                "EditorData",
                STATE_TREE_EDITOR_DATA_CLASS,
                1,
                vec![prop("SubTrees", refs(&[(3, "Tree.EditorData.Root")]))],
            ),
            complete_state,
            truncated_state,
        ];

        let result = build_state_tree_graphs(&exports);
        assert_eq!(result.state_exports_total, 2);
        assert_eq!(result.states_incomplete, 1);
    }

    fn editor_node(type_name: &str, name: &str, id: &str, enabled_name: &str) -> DecodedValue {
        struct_value(
            "StateTreeEditorNode",
            vec![
                prop(
                    "Node",
                    DecodedValue::Object(ValueMap::from_iter([
                        ("script_struct", object_ref(-1, type_name)),
                        (
                            "properties",
                            DecodedValue::Array(vec![
                                property_entry(prop("Name", text_value(name))),
                                property_entry(prop(enabled_name, DecodedValue::Bool(true))),
                            ]),
                        ),
                        ("serial_size", DecodedValue::Integer(1)),
                    ])),
                ),
                prop(
                    "Instance",
                    DecodedValue::Object(ValueMap::from_iter([
                        (
                            "script_struct",
                            object_ref(-2, &format!("{type_name}InstanceData")),
                        ),
                        ("properties", DecodedValue::Array(Vec::new())),
                        ("serial_size", DecodedValue::Integer(1)),
                    ])),
                ),
                prop("InstanceObject", DecodedValue::Null),
                prop("ID", text_value(id)),
            ],
        )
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
            full_name: format!("Tree.{name}"),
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

    fn prop(name: &str, value: DecodedValue) -> AssetProperty {
        AssetProperty {
            name: name.into(),
            type_name: String::new(),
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

    fn text_value(value: &str) -> DecodedValue {
        DecodedValue::String(value.into())
    }
}
