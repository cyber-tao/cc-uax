use crate::isolation::catch_decoder_panic;
use crate::package_file::read_package_file;
use crate::{AssetRecord, ProjectIndex};
use cc_uax_core::{
    AssetAnalysis, AssetView, BlueprintMacroBody, BlueprintSemantics, PackageView,
    package_path_from_object_path,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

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

impl ProjectIndex {
    /// Macro closures of the focused Blueprints. Dependency packages are looked up
    /// case-insensitively, like UE package names, and loaded from disk through the
    /// indexed record; a dependency that cannot be loaded is recorded as an issue on
    /// every closure that needs it.
    pub fn focused_macro_closures(
        &self,
        focused: &BTreeMap<String, AssetAnalysis>,
    ) -> BTreeMap<String, MacroClosure> {
        self.focused_macro_closures_with(focused, load_macro_dependency)
    }

    pub(crate) fn focused_macro_closures_with(
        &self,
        focused: &BTreeMap<String, AssetAnalysis>,
        load: impl Fn(&AssetRecord) -> Result<BlueprintSemantics, String>,
    ) -> BTreeMap<String, MacroClosure> {
        let records: HashMap<String, &AssetRecord> = self
            .assets
            .iter()
            .rev()
            .map(|(package, record)| (package.to_ascii_lowercase(), record))
            .collect();
        let mut issues: HashMap<String, String> = HashMap::new();
        let mut catalogs: BTreeMap<_, _> = focused
            .iter()
            .filter_map(|(p, a)| {
                a.blueprint_semantics
                    .as_ref()
                    .map(|s| (p.clone(), s.clone()))
            })
            .collect();
        let mut catalog_keys: HashMap<_, _> = catalogs
            .keys()
            .map(|package| (package.to_ascii_lowercase(), package.clone()))
            .collect();
        let mut loaded: BTreeSet<_> = focused.keys().map(|p| p.to_ascii_lowercase()).collect();
        let mut visited = BTreeSet::new();
        let mut queue: Vec<_> = catalogs
            .iter()
            .flat_map(|(package, semantics)| {
                semantics.macros.iter().filter_map(|instance| {
                    instance
                        .target_graph
                        .as_deref()
                        .map(|graph| absolute(package, graph))
                })
            })
            .collect();
        while let Some(graph) = queue.pop() {
            if !visited.insert(graph.to_ascii_lowercase()) {
                continue;
            }
            let Some(package) = package_path_from_object_path(&graph) else {
                continue;
            };
            let key = package.to_ascii_lowercase();
            if loaded.insert(key.clone()) {
                let Some(record) = records.get(&key) else {
                    issues.insert(
                        key,
                        "Macro dependency is not indexed in the supplied mounts".to_owned(),
                    );
                    continue;
                };
                match load(record) {
                    Ok(semantic) => {
                        catalog_keys.insert(key.clone(), record.package_path.clone());
                        catalogs.insert(record.package_path.clone(), semantic);
                    }
                    Err(error) => {
                        issues.insert(key, error);
                        continue;
                    }
                }
            }
            if let Some(source) = catalog_keys.get(&key)
                && let Some(semantic) = catalogs.get(source)
                && let Some(body) = semantic
                    .macro_bodies
                    .iter()
                    .find(|body| absolute(source, &body.graph_path).eq_ignore_ascii_case(&graph))
            {
                queue.extend(
                    body.called_graphs
                        .iter()
                        .map(|target| absolute(source, target)),
                );
            }
        }
        focused
            .iter()
            .filter_map(|(package, analysis)| {
                let semantic = analysis.blueprint_semantics.as_ref()?;
                (!semantic.macros.is_empty()).then(|| {
                    let mut closure = resolve_macro_closure(package, semantic, &catalogs);
                    for target in &closure.unresolved_targets {
                        if let Some(dependency) = package_path_from_object_path(target)
                            && let Some(issue) = issues.get(&dependency.to_ascii_lowercase())
                        {
                            closure.dependency_issues.insert(dependency, issue.clone());
                        }
                    }
                    (package.clone(), closure)
                })
            })
            .collect()
    }
}

fn load_macro_dependency(record: &AssetRecord) -> Result<BlueprintSemantics, String> {
    let bytes = read_package_file(&record.file_path)
        .map_err(|e| format!("Failed to read macro dependency: {e}"))?;
    let view = PackageView::parse_prefix(&bytes.bytes, bytes.file_len)
        .map_err(|e| format!("Failed to parse macro dependency: {e}"))?;
    catch_decoder_panic(|| view.analyze(AssetView::Logic))
        .map_err(|e| format!("Failed to analyze macro dependency: {e}"))?
        .blueprint_semantics
        .ok_or_else(|| "Dependency has no saved Blueprint semantic catalog".to_owned())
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
            bodies.insert(
                absolute(source, &body.graph_path).to_ascii_lowercase(),
                (source, body),
            );
        }
    }
    let mut pending: Vec<_> = roots
        .macros
        .iter()
        .filter_map(|m| m.target_graph.as_ref())
        .map(|p| (absolute(package, p), false))
        .collect();
    let mut active: Vec<String> = Vec::new();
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
        if let Some(position) = active.iter().position(|p| p.eq_ignore_ascii_case(&path)) {
            let mut cycle = active[position..].to_vec();
            cycle.push(path);
            cycles.insert(cycle);
            continue;
        }
        if !visited.insert(path.to_ascii_lowercase()) {
            continue;
        }
        let Some((source, body)) = bodies.get(&path.to_ascii_lowercase()) else {
            missing.insert(path);
            continue;
        };
        let semantics = if source.eq_ignore_ascii_case(package) {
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
    fn graph_paths_match_case_insensitively_and_keep_the_referenced_spelling() {
        let roots = BlueprintSemantics {
            macros: vec![call("/game/m.m.first")],
            ..Default::default()
        };
        let catalogs = BTreeMap::from([(
            "/Game/M".to_owned(),
            BlueprintSemantics {
                macro_bodies: vec![
                    body("M.First", &["/GAME/M.M.Second"]),
                    body("M.Second", &[]),
                ],
                ..Default::default()
            },
        )]);
        let result = resolve_macro_closure("/Game/BP", &roots, &catalogs);
        assert!(result.complete, "{:?}", result.unresolved_targets);
        assert_eq!(
            result.graphs.keys().collect::<Vec<_>>(),
            ["/GAME/M.M.Second", "/game/m.m.first"]
        );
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
