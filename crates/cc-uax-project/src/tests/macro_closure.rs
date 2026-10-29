use super::common::{minimal_package, temp_project};
use crate::scanner::build_project_index;
use crate::{
    AssetAnalysisSummary, AssetKind, AssetOwnership, AssetRecord, MountTable, ProjectEntryPoints,
    ProjectLayout,
};
use cc_uax_core::{
    AssetView, BlueprintEvidence, BlueprintMacroBody, BlueprintMacroInstance, BlueprintSemantics,
    MacroTargetResolution, PackageView,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

fn call(target: &str) -> BlueprintMacroInstance {
    BlueprintMacroInstance {
        node_index: 1,
        node_path: "Call".to_owned(),
        owner_graph: "Graph".to_owned(),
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

fn body(path: &str, called: &[&str]) -> BlueprintMacroBody {
    BlueprintMacroBody {
        graph_index: 1,
        graph_path: path.to_owned(),
        node_indices: vec![1],
        called_graphs: called.iter().map(|path| (*path).to_owned()).collect(),
    }
}

#[test]
fn dependency_loader_visits_only_selected_graphs_and_loads_each_package_once() {
    let root = temp_project("selective_macro_load");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let mut analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
    let summary = AssetAnalysisSummary::from_analysis(&analysis);
    let records = ["Caller", "Lib", "Used", "Unused", "Broken"].map(|name| AssetRecord {
        package_path: format!("/Game/{name}"),
        mount_root: "/Game".to_owned(),
        file_path: root.join(format!("Content/{name}.uasset")),
        relative_path: format!("{name}.uasset"),
        asset_kind: AssetKind::Asset,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: BTreeSet::new(),
        value_references: BTreeSet::new(),
        owned_sublevels: BTreeSet::new(),
        editor_only_references: BTreeSet::new(),
        analysis: summary.clone(),
    });
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        ProjectEntryPoints::default(),
        records.to_vec(),
        Vec::new(),
        Vec::new(),
        records.len(),
    );
    let catalogs = BTreeMap::from([
        (
            "/Game/Lib".to_owned(),
            BlueprintSemantics {
                macros: vec![
                    call("/Game/Used.Used.Main"),
                    call("/Game/Unused.Unused.Main"),
                    call("/Game/Broken.Broken.Main"),
                ],
                macro_bodies: vec![
                    body("Lib.First", &["Lib.Second"]),
                    body("Lib.Second", &["/GAME/USED.Used.Main"]),
                    body("Lib.Other", &["/Game/Broken.Broken.Main"]),
                    body("Lib.Unused", &["/Game/Unused.Unused.Main"]),
                ],
                ..Default::default()
            },
        ),
        (
            "/Game/Used".to_owned(),
            BlueprintSemantics {
                macro_bodies: vec![body("Used.Main", &[])],
                ..Default::default()
            },
        ),
    ]);
    for include_broken in [false, true] {
        let mut roots = BlueprintSemantics {
            macros: vec![call("/game/lib.Lib.First"), call("/GAME/LIB.Lib.First")],
            ..Default::default()
        };
        if include_broken {
            roots.macros.push(call("/Game/Lib.Lib.Other"));
        }
        analysis.blueprint_semantics = Some(roots.clone());
        let focused = BTreeMap::from([("/Game/Caller".to_owned(), analysis.clone())]);
        let loads = RefCell::new(Vec::new());
        let closures = index.focused_macro_closures_with(&focused, |record| {
            loads.borrow_mut().push(record.package_path.clone());
            catalogs
                .get(&record.package_path)
                .cloned()
                .ok_or_else(|| "injected dependency failure".to_owned())
        });
        let result = &closures["/Game/Caller"];
        let expected = crate::resolve_macro_closure("/Game/Caller", &roots, &catalogs);
        assert_eq!(result.graphs, expected.graphs);
        assert_eq!(result.unresolved_targets, expected.unresolved_targets);
        assert_eq!(result.complete, !include_broken);
        let mut loads = loads.into_inner();
        loads.sort();
        assert_eq!(
            loads,
            if include_broken {
                vec!["/Game/Broken", "/Game/Lib", "/Game/Used"]
            } else {
                vec!["/Game/Lib", "/Game/Used"]
            }
        );
        assert_eq!(result.dependency_issues.len(), usize::from(include_broken));
        if include_broken {
            assert_eq!(
                result.dependency_issues["/Game/Broken"],
                "injected dependency failure"
            );
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}
