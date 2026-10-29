use super::common::{minimal_package, temp_project};
use crate::scanner::build_project_index;
use crate::{
    AssetAnalysisSummary, AssetKind, AssetOwnership, AssetRecord, ConfigReference, MountTable,
    ProjectEntryPoints, ProjectLayout,
};
use cc_uax_core::{AssetView, PackageView};
use std::collections::BTreeSet;

#[test]
fn builds_forward_and_reverse_adjacency_with_canonical_case() {
    let root = temp_project("graph");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    let record = |package: &str, references: &[&str]| AssetRecord {
        package_path: package.to_string(),
        mount_root: "/Game".to_string(),
        file_path: root.join(format!(
            "Content/{}.uasset",
            package.trim_start_matches("/Game/")
        )),
        relative_path: format!("{}.uasset", package.trim_start_matches("/Game/")),
        asset_kind: AssetKind::Asset,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: references.iter().map(|value| value.to_string()).collect(),
        value_references: BTreeSet::new(),
        owned_sublevels: BTreeSet::new(),
        editor_only_references: BTreeSet::new(),
        analysis: analysis.clone(),
    };
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        ProjectEntryPoints::default(),
        vec![record("/Game/A", &["/game/b"]), record("/Game/B", &[])],
        Vec::new(),
        Vec::new(),
        2,
    );

    assert_eq!(
        index.forward_references("/game/a").unwrap(),
        &BTreeSet::from(["/Game/B".to_string()])
    );
    assert_eq!(
        index.reverse_referencers("/game/b").unwrap(),
        &BTreeSet::from(["/Game/A".to_string()])
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn self_reference_is_excluded_from_adjacency_so_the_asset_can_be_isolated() {
    let root = temp_project("selfref");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    let record = |package: &str, references: &[&str]| AssetRecord {
        package_path: package.to_string(),
        mount_root: "/Game".to_string(),
        file_path: root.join(format!(
            "Content/{}.uasset",
            package.trim_start_matches("/Game/")
        )),
        relative_path: format!("{}.uasset", package.trim_start_matches("/Game/")),
        asset_kind: AssetKind::Asset,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: references.iter().map(|value| value.to_string()).collect(),
        value_references: BTreeSet::new(),
        owned_sublevels: BTreeSet::new(),
        editor_only_references: BTreeSet::new(),
        analysis: analysis.clone(),
    };
    // /Game/Loner cites only itself (as UE writes a Blueprint's own GeneratedClass),
    // and nothing else references it.
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        ProjectEntryPoints::default(),
        vec![record("/Game/Loner", &["/game/loner"])],
        Vec::new(),
        Vec::new(),
        1,
    );

    // The self-edge is gone from both directions.
    assert!(index.forward_references("/Game/Loner").unwrap().is_empty());
    assert!(index.reverse_referencers("/Game/Loner").is_none());
    // With no real edges, the asset is correctly reported as isolated.
    assert!(
        index
            .reachability
            .isolated_project_assets
            .contains("/Game/Loner")
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn edges_to_script_and_unscanned_packages_do_not_prevent_isolation() {
    let root = temp_project("isolation");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    let record = |package: &str, references: &[&str]| AssetRecord {
        package_path: package.to_string(),
        mount_root: "/Game".to_string(),
        file_path: root.join(format!(
            "Content/{}.uasset",
            package.trim_start_matches("/Game/")
        )),
        relative_path: format!("{}.uasset", package.trim_start_matches("/Game/")),
        asset_kind: AssetKind::Asset,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: references.iter().map(|value| value.to_string()).collect(),
        value_references: BTreeSet::new(),
        owned_sublevels: BTreeSet::new(),
        editor_only_references: BTreeSet::new(),
        analysis: analysis.clone(),
    };
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        ProjectEntryPoints::default(),
        vec![
            record(
                "/Game/Loner",
                &[
                    "/Script/CoreUObject",
                    "/Script/Engine",
                    "/Engine/EngineMaterials/Grid",
                ],
            ),
            record("/Game/A", &["/Script/CoreUObject", "/Game/B"]),
            record("/Game/B", &["/Script/CoreUObject"]),
        ],
        Vec::new(),
        Vec::new(),
        3,
    );

    assert_eq!(
        index.reachability.unreachable_project_assets.len(),
        3,
        "no configured roots, so every asset is unreachable"
    );
    // A has a forward edge to an indexed asset and B a reverse one.
    assert_eq!(
        index.reachability.isolated_project_assets,
        BTreeSet::from(["/Game/Loner".to_string()])
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn repeated_external_references_normalize_to_a_single_case() {
    let root = temp_project("extref");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    let record = |package: &str, references: &[&str]| AssetRecord {
        package_path: package.to_string(),
        mount_root: "/Game".to_string(),
        file_path: root.join(format!(
            "Content/{}.uasset",
            package.trim_start_matches("/Game/")
        )),
        relative_path: format!("{}.uasset", package.trim_start_matches("/Game/")),
        asset_kind: AssetKind::Asset,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: references.iter().map(|value| value.to_string()).collect(),
        value_references: BTreeSet::new(),
        owned_sublevels: BTreeSet::new(),
        editor_only_references: BTreeSet::new(),
        analysis: analysis.clone(),
    };
    // /Engine/Shared has no project record; A and B cite it with different casing.
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        ProjectEntryPoints::default(),
        vec![
            record("/Game/A", &["/Engine/Shared"]),
            record("/Game/B", &["/engine/shared"]),
        ],
        Vec::new(),
        Vec::new(),
        2,
    );

    let a_refs = index.forward_references("/Game/A").unwrap();
    let b_refs = index.forward_references("/Game/B").unwrap();
    assert_eq!(a_refs, b_refs);
    assert_eq!(a_refs, &BTreeSet::from(["/Engine/Shared".to_string()]));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn level_instance_sublevels_join_the_owner_closure() {
    let root = temp_project("li_closure");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    let record = |package: &str, owned: &[&str]| AssetRecord {
        package_path: package.to_string(),
        mount_root: "/Game".to_string(),
        file_path: root.join(format!(
            "Content/{}.uasset",
            package.trim_start_matches("/Game/")
        )),
        relative_path: format!("{}.uasset", package.trim_start_matches("/Game/")),
        asset_kind: AssetKind::Map,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: BTreeSet::new(),
        value_references: BTreeSet::new(),
        owned_sublevels: owned.iter().map(|value| value.to_string()).collect(),
        editor_only_references: BTreeSet::new(),
        analysis: analysis.clone(),
    };
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        ProjectEntryPoints::default(),
        vec![
            record("/Game/Maps/World", &["/Game/Maps/Sub"]),
            record("/Game/Maps/Sub", &[]),
        ],
        Vec::new(),
        Vec::new(),
        2,
    );

    let closure = index
        .ownership_closure
        .get("/Game/Maps/World")
        .expect("host map should own its Level Instance sublevel");
    assert!(closure.contains("/Game/Maps/World"));
    assert!(closure.contains("/Game/Maps/Sub"));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn nested_level_instances_include_external_packages_and_terminate_cycles() {
    let root = temp_project("nested_li_closure");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    for cycle in [false, true] {
        let record = |name: &str, owned: &[&str], external: bool| AssetRecord {
            package_path: format!("/Game/{name}"),
            mount_root: "/Game".to_owned(),
            file_path: root.join(format!("Content/{name}.uasset")),
            relative_path: format!("{name}.uasset"),
            asset_kind: AssetKind::Map,
            ownership: if external {
                AssetOwnership::External {
                    external_kind: crate::ExternalPackageKind::Actor,
                    owner_package: None,
                }
            } else {
                AssetOwnership::ProjectAsset
            },
            forward_references: BTreeSet::new(),
            value_references: BTreeSet::new(),
            owned_sublevels: owned.iter().map(|value| value.to_string()).collect(),
            editor_only_references: BTreeSet::new(),
            analysis: analysis.clone(),
        };
        let index = build_project_index(
            layout.clone(),
            MountTable::default_for(&layout),
            ProjectEntryPoints::default(),
            vec![
                record("World", &["/game/sub"], false),
                record("Shared", &["/Game/Sub"], false),
                record("Sub", &[], false),
                record("__ExternalActors__/Sub/A", &["/Game/Leaf"], true),
                record("Leaf", if cycle { &["/Game/World"] } else { &[] }, false),
                record("__ExternalActors__/Leaf/B", &[], true),
            ],
            Vec::new(),
            Vec::new(),
            6,
        );
        let descendants = [
            "/Game/World",
            "/Game/Sub",
            "/Game/Leaf",
            "/Game/__ExternalActors__/Sub/A",
            "/Game/__ExternalActors__/Leaf/B",
        ]
        .map(str::to_owned)
        .into_iter()
        .collect::<BTreeSet<_>>();
        assert_eq!(index.closure_for("/game/world").unwrap(), descendants);
        let shared = index.closure_for("/Game/Shared").unwrap();
        assert!(shared.contains("/Game/Leaf"));
        assert!(shared.contains("/Game/__ExternalActors__/Leaf/B"));
        assert_eq!(shared.contains("/Game/World"), cycle);
        let external = index.closure_for("/Game/__ExternalActors__/Sub/A").unwrap();
        assert!(external.contains("/Game/Leaf"));
        assert!(index.failures.is_empty());
    }
    std::fs::remove_dir_all(root).unwrap();
}

// An asset path typed into a graph pin is not a typed reference, so the linker
// tables never record it. Following those value-level edges is what keeps the
// target out of `unreachable_project_assets`, and the difference has to be
// reported rather than silently folded into the adjacency maps.
#[test]
fn value_level_edges_reach_a_package_the_linker_tables_do_not_record() {
    let root = temp_project("value_refs");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    let record = |package: &str, value_references: &[&str]| AssetRecord {
        package_path: package.to_string(),
        mount_root: "/Game".to_string(),
        file_path: root.join(format!(
            "Content/{}.uasset",
            package.trim_start_matches("/Game/")
        )),
        relative_path: format!("{}.uasset", package.trim_start_matches("/Game/")),
        asset_kind: AssetKind::Asset,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: BTreeSet::new(),
        value_references: value_references
            .iter()
            .map(|value| value.to_string())
            .collect(),
        owned_sublevels: BTreeSet::new(),
        editor_only_references: BTreeSet::new(),
        analysis: analysis.clone(),
    };
    let mut entry_points = ProjectEntryPoints::default();
    entry_points.defaults.insert(
        "GameDefaultMap".to_string(),
        ConfigReference {
            key: "GameDefaultMap".to_string(),
            source: "Config/DefaultEngine.ini".to_string(),
            object_path: "/Game/Root.Root".to_string(),
            package_path: "/Game/Root".to_string(),
        },
    );
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        entry_points,
        vec![
            // Cites the widget only through a decoded value, with different casing.
            record("/Game/Root", &["/game/ui/w_popup"]),
            record("/Game/UI/W_Popup", &[]),
        ],
        Vec::new(),
        Vec::new(),
        2,
    );

    // Table adjacency stays exactly what the linker recorded.
    assert!(index.forward_references("/Game/Root").unwrap().is_empty());
    assert_eq!(
        index.value_references.get("/Game/Root"),
        Some(&BTreeSet::from(["/Game/UI/W_Popup".to_string()])),
        "the value edge is canonicalized and kept in its own map"
    );

    let reachability = &index.reachability;
    assert!(
        reachability
            .reachable_runtime_packages
            .contains("/Game/UI/W_Popup")
    );
    assert!(
        !reachability
            .unreachable_project_assets
            .contains("/Game/UI/W_Popup")
    );
    assert_eq!(
        reachability.value_reference_only_reachable,
        BTreeSet::from(["/Game/UI/W_Popup".to_string()]),
        "the widget is reachable only because the value edge was followed"
    );
    assert!(
        reachability.isolated_project_assets.is_empty(),
        "a value edge is a real edge in both directions"
    );

    std::fs::remove_dir_all(root).unwrap();
}

// A value-level path that names nothing the scan knows must not invent a target,
// or a stale pin string would keep resurrecting a package that no longer exists.
#[test]
fn an_unresolvable_value_path_creates_no_edge() {
    let root = temp_project("value_refs_unresolved");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        ProjectEntryPoints::default(),
        vec![AssetRecord {
            package_path: "/Game/Root".to_string(),
            mount_root: "/Game".to_string(),
            file_path: root.join("Content/Root.uasset"),
            relative_path: "Root.uasset".to_string(),
            asset_kind: AssetKind::Asset,
            ownership: AssetOwnership::ProjectAsset,
            forward_references: BTreeSet::new(),
            value_references: BTreeSet::from(["/Game/Deleted/Gone".to_string()]),
            owned_sublevels: BTreeSet::new(),
            editor_only_references: BTreeSet::new(),
            analysis,
        }],
        Vec::new(),
        Vec::new(),
        1,
    );

    assert!(index.value_references.is_empty());
    assert!(index.reachability.value_reference_only_reachable.is_empty());

    std::fs::remove_dir_all(root).unwrap();
}

// An edge UE recorded as not used in game stays in `forward`, and what only such
// edges reach is reported without touching the runtime-reachable set.
#[test]
fn editor_only_edges_are_reported_and_separate_what_only_they_reach() {
    let root = temp_project("editor_only_edges");
    let layout = ProjectLayout::discover(&root).unwrap();
    let bytes = minimal_package();
    let analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    let record = |package: &str, references: &[&str], editor_only: &[&str]| AssetRecord {
        package_path: package.to_string(),
        mount_root: "/Game".to_string(),
        file_path: root.join(format!(
            "Content/{}.uasset",
            package.trim_start_matches("/Game/")
        )),
        relative_path: format!("{}.uasset", package.trim_start_matches("/Game/")),
        asset_kind: AssetKind::Asset,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: references.iter().map(|value| value.to_string()).collect(),
        value_references: BTreeSet::new(),
        owned_sublevels: BTreeSet::new(),
        editor_only_references: editor_only.iter().map(|value| value.to_string()).collect(),
        analysis: analysis.clone(),
    };
    let mut entry_points = ProjectEntryPoints::default();
    entry_points.defaults.insert(
        "GameDefaultMap".to_string(),
        ConfigReference {
            key: "GameDefaultMap".to_string(),
            source: "Config/DefaultEngine.ini".to_string(),
            object_path: "/Game/A.A".to_string(),
            package_path: "/Game/A".to_string(),
        },
    );
    let index = build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        entry_points,
        vec![
            record("/Game/A", &["/Game/B", "/game/c"], &["/game/c"]),
            record("/Game/B", &[], &[]),
            record("/Game/C", &["/Game/D"], &[]),
            record("/Game/D", &[], &[]),
        ],
        Vec::new(),
        Vec::new(),
        4,
    );

    assert_eq!(
        index.editor_only_references.get("/Game/A"),
        Some(&BTreeSet::from(["/Game/C".to_string()])),
        "the edge keeps its canonical casing"
    );
    assert!(
        index
            .forward_references("/Game/A")
            .unwrap()
            .contains("/Game/C")
    );
    let reachability = &index.reachability;
    assert_eq!(
        reachability.editor_only_reachable,
        BTreeSet::from(["/Game/C".to_string(), "/Game/D".to_string()])
    );
    for package in ["/Game/A", "/Game/B", "/Game/C", "/Game/D"] {
        assert!(reachability.reachable_runtime_packages.contains(package));
    }

    std::fs::remove_dir_all(root).unwrap();
}
