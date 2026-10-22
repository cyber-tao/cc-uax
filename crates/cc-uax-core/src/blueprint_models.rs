use crate::model::{AssetProperty, DecodedValue};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BlueprintSemantics {
    pub macros: Vec<BlueprintMacroInstance>,
    pub macro_bodies: Vec<BlueprintMacroBody>,
    pub timelines: Vec<BlueprintTimeline>,
    pub curves: Vec<BlueprintCurve>,
    pub animation_nodes: Vec<BlueprintAnimationNode>,
    pub variables: Vec<BlueprintVariable>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintEvidence {
    pub export_index: i32,
    pub property_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacroTargetResolution {
    LocalGraph,
    ExternalPackage,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintMacroInstance {
    pub node_index: i32,
    pub node_path: String,
    pub owner_graph: String,
    pub target_graph: Option<String>,
    pub target_blueprint: Option<String>,
    pub target_guid: Option<String>,
    pub resolution: MacroTargetResolution,
    pub wildcard_type: Option<DecodedValue>,
    pub evidence: BlueprintEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintMacroBody {
    pub graph_index: i32,
    pub graph_path: String,
    pub node_indices: Vec<i32>,
    pub called_graphs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintTimeline {
    pub template_index: i32,
    pub template_path: String,
    pub variable_name: Option<String>,
    pub node_indices: Vec<i32>,
    pub length: Option<f64>,
    pub settings: Vec<AssetProperty>,
    pub tracks: Vec<BlueprintTimelineTrack>,
    pub evidence: BlueprintEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintTimelineTrack {
    pub kind: String,
    pub name: Option<String>,
    pub property_name: Option<String>,
    pub curve_path: Option<String>,
    pub curve_index: Option<i32>,
    pub configuration: Vec<AssetProperty>,
    pub evidence: BlueprintEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintCurve {
    pub export_index: i32,
    pub object_path: String,
    pub class: String,
    pub channels: Vec<BlueprintCurveChannel>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintCurveChannel {
    pub name: String,
    pub array_index: i32,
    pub default_value: Option<DecodedValue>,
    pub pre_infinity: Option<DecodedValue>,
    pub post_infinity: Option<DecodedValue>,
    pub keys: Vec<DecodedValue>,
    pub evidence: BlueprintEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintAnimationNode {
    pub node_index: i32,
    pub node_path: String,
    pub class: String,
    pub role: String,
    pub owner_graph: String,
    pub bound_graph: Option<String>,
    pub state_machine_graph: Option<String>,
    pub incoming_nodes: Vec<i32>,
    pub outgoing_nodes: Vec<i32>,
    pub configuration: Vec<AssetProperty>,
    pub evidence: BlueprintEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueprintVariable {
    pub blueprint_index: i32,
    pub blueprint_path: String,
    pub name: Option<String>,
    pub pin_type: Option<DecodedValue>,
    pub declaration_default: Option<DecodedValue>,
    pub evidence: BlueprintEvidence,
}
