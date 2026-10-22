use cc_uax_core::{BlueprintMacroBody, BlueprintSemantics};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacroClosure {
    pub complete: bool,
    pub graphs: BTreeMap<String, BlueprintMacroBody>,
    pub unresolved_targets: Vec<String>,
    pub cycles: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dependency_issues: BTreeMap<String, String>,
}

fn absolute(package: &str, path: &str) -> String {
    if path.starts_with('/') {
        path.replace(':', ".")
    } else {
        format!("{package}.{}", path.replace(':', "."))
    }
}

/// Resolves only explicitly supplied saved graph catalogs; missing packages are
/// evidence gaps, never a reason to start an engine or guess a macro body.
pub fn resolve_macro_closure(
    package: &str,
    roots: &BlueprintSemantics,
    catalogs: &BTreeMap<String, BlueprintSemantics>,
) -> MacroClosure {
    let mut bodies = BTreeMap::new();
    for (source, semantics) in catalogs
        .iter()
        .map(|(p, s)| (p.as_str(), s))
        .chain(std::iter::once((package, roots)))
    {
        for body in &semantics.macro_bodies {
            bodies.insert(absolute(source, &body.graph_path), (source, body));
        }
    }
    let mut pending: Vec<_> = roots
        .macros
        .iter()
        .filter_map(|m| m.target_graph.as_ref())
        .map(|p| (absolute(package, p), false))
        .collect();
    let mut active = Vec::new();
    let mut visited = BTreeSet::new();
    let mut graphs = BTreeMap::new();
    let mut missing = BTreeSet::new();
    let mut cycles = BTreeSet::new();
    for m in &roots.macros {
        if m.target_graph.is_none() {
            missing.insert(format!(
                "{}:unresolved_macro_target",
                absolute(package, &m.node_path)
            ));
        }
    }
    while let Some((path, leaving)) = pending.pop() {
        if leaving {
            active.pop();
            continue;
        }
        if let Some(position) = active.iter().position(|p| p == &path) {
            let mut cycle = active[position..].to_vec();
            cycle.push(path);
            cycles.insert(cycle);
            continue;
        }
        if !visited.insert(path.clone()) {
            continue;
        }
        let Some((source, body)) = bodies.get(&path) else {
            missing.insert(path);
            continue;
        };
        let semantics = if *source == package {
            Some(roots)
        } else {
            catalogs.get(*source)
        };
        if let Some(semantics) = semantics {
            for call in &semantics.macros {
                if call.target_graph.is_none() && body.node_indices.contains(&call.node_index) {
                    missing.insert(format!(
                        "{}:unresolved_macro_target",
                        absolute(source, &call.node_path)
                    ));
                }
            }
        }
        graphs.insert(path.clone(), (*body).clone());
        active.push(path.clone());
        pending.push((path, true));
        for target in body.called_graphs.iter().rev() {
            pending.push((absolute(source, target), false));
        }
    }
    MacroClosure {
        complete: missing.is_empty() && cycles.is_empty(),
        graphs,
        unresolved_targets: missing.into_iter().collect(),
        cycles: cycles.into_iter().collect(),
        dependency_issues: BTreeMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_uax_core::{BlueprintEvidence, BlueprintMacroInstance, MacroTargetResolution};

    fn call(target: &str) -> BlueprintMacroInstance {
        BlueprintMacroInstance {
            node_index: 1,
            node_path: "BP.Call".to_owned(),
            owner_graph: "BP.Graph".to_owned(),
            target_graph: Some(target.to_owned()),
            target_blueprint: None,
            target_guid: None,
            resolution: MacroTargetResolution::ExternalPackage,
            wildcard_type: None,
            evidence: BlueprintEvidence {
                export_index: 1,
                property_path: "MacroGraphReference".to_owned(),
            },
        }
    }
    fn body(path: &str, targets: &[&str]) -> BlueprintMacroBody {
        BlueprintMacroBody {
            graph_index: 1,
            graph_path: path.to_owned(),
            node_indices: vec![2],
            called_graphs: targets.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
    #[test]
    fn cross_package_closure_keeps_unused_catalog_graphs_out() {
        let roots = BlueprintSemantics {
            macros: vec![call("/Engine/M.M.First")],
            ..Default::default()
        };
        let catalogs = BTreeMap::from([(
            "/Engine/M".to_owned(),
            BlueprintSemantics {
                macro_bodies: vec![
                    body("M.First", &["M.Second"]),
                    body("M.Second", &[]),
                    body("M.Unused", &[]),
                ],
                ..Default::default()
            },
        )]);
        let result = resolve_macro_closure("/Game/BP", &roots, &catalogs);
        assert!(result.complete);
        assert_eq!(result.graphs.len(), 2);
        assert!(!result.graphs.contains_key("/Engine/M.M.Unused"));
    }
    #[test]
    fn cycles_and_unavailable_dependencies_are_explicit() {
        let roots = BlueprintSemantics {
            macros: vec![call("BP.A"), call("/Unknown/M.M.X")],
            macro_bodies: vec![body("BP.A", &["BP.B"]), body("BP.B", &["BP.A"])],
            ..Default::default()
        };
        let result = resolve_macro_closure("/Game/BP", &roots, &BTreeMap::new());
        assert!(!result.complete);
        assert_eq!(result.cycles.len(), 1);
        assert_eq!(result.unresolved_targets, ["/Unknown/M.M.X"]);
        assert_eq!(result.graphs.len(), 2);
    }

    #[test]
    fn unresolved_calls_in_a_selected_external_body_make_the_closure_incomplete() {
        let roots = BlueprintSemantics {
            macros: vec![call("/Engine/M.M.First")],
            ..Default::default()
        };
        let mut unresolved = call("unused");
        unresolved.node_index = 2;
        unresolved.node_path = "M.First.MissingCall".into();
        unresolved.target_graph = None;
        unresolved.resolution = MacroTargetResolution::Unresolved;
        let catalogs = BTreeMap::from([(
            "/Engine/M".into(),
            BlueprintSemantics {
                macros: vec![unresolved],
                macro_bodies: vec![body("M.First", &[])],
                ..Default::default()
            },
        )]);
        let result = resolve_macro_closure("/Game/BP", &roots, &catalogs);
        assert!(!result.complete);
        assert_eq!(result.graphs.len(), 1);
        assert_eq!(
            result.unresolved_targets,
            ["/Engine/M.M.First.MissingCall:unresolved_macro_target"]
        );
    }

    #[test]
    fn unresolved_calls_in_unused_external_bodies_do_not_taint_the_selected_closure() {
        let roots = BlueprintSemantics {
            macros: vec![call("/Engine/M.M.First")],
            ..Default::default()
        };
        let mut unresolved = call("unused");
        unresolved.node_index = 3;
        unresolved.node_path = "M.Unused.MissingCall".into();
        unresolved.target_graph = None;
        unresolved.resolution = MacroTargetResolution::Unresolved;
        let mut unused = body("M.Unused", &[]);
        unused.node_indices = vec![3];
        let catalogs = BTreeMap::from([(
            "/Engine/M".into(),
            BlueprintSemantics {
                macros: vec![unresolved],
                macro_bodies: vec![body("M.First", &[]), unused],
                ..Default::default()
            },
        )]);
        let result = resolve_macro_closure("/Game/BP", &roots, &catalogs);
        assert!(result.complete);
        assert_eq!(result.graphs.len(), 1);
        assert!(result.unresolved_targets.is_empty());
    }
}
