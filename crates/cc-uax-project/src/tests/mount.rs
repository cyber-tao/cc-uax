use super::common::{minimal_package, temp_project};
use crate::{
    CachePathPolicy, MountTable, ProjectLayout, ProjectScanner, ScanFailureStage, ScanMode,
    ScanOptions, package_path_from_relative,
};

fn no_cache() -> ScanOptions {
    ScanOptions {
        mode: ScanMode::Strict,
        cache: CachePathPolicy::Disabled,
    }
}

#[test]
fn plugin_discovery_gaps_are_preserved_by_default_and_explicit_mounts() {
    let root = temp_project("plugin_discovery_gaps");
    std::fs::write(root.join("Content/Visible.uasset"), minimal_package()).unwrap();
    std::fs::write(root.join("Plugins"), b"not a directory").unwrap();
    let layout = ProjectLayout::discover(&root).unwrap();
    for mounts in [
        MountTable::default_for(&layout),
        MountTable::resolve(&layout, &["/Game".to_owned()]).unwrap(),
    ] {
        assert_eq!(mounts.discovery_failures().len(), 1);
        let index = ProjectScanner::with_mounts(layout.clone(), mounts)
            .scan(no_cache())
            .unwrap();
        assert_eq!(index.stats.indexed, 1);
        assert_eq!(index.stats.failed, 0);
        assert_eq!(index.analysis.status, cc_uax_core::AnalysisStatus::Partial);
        assert_eq!(index.failures.len(), 1);
        assert_eq!(index.failures[0].stage, ScanFailureStage::Discovery);
        assert!(index.failures[0].path.ends_with("Plugins"));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn plugin_nesting_limit_reports_a_gap_and_keeps_reachable_plugins() {
    let root = temp_project("plugin_nesting_gap");
    std::fs::create_dir_all(root.join("Plugins/Visible/Content")).unwrap();
    std::fs::write(root.join("Plugins/Visible/Visible.uplugin"), b"{}").unwrap();
    std::fs::write(
        root.join("Plugins/Visible/Content/A.uasset"),
        minimal_package(),
    )
    .unwrap();
    let mut nested = root.join("Plugins");
    for _ in 0..9 {
        nested.push("Nested");
    }
    std::fs::create_dir_all(nested.join("Content")).unwrap();
    std::fs::write(nested.join("TooDeep.uplugin"), b"{}").unwrap();
    let index = ProjectScanner::new(ProjectLayout::discover(&root).unwrap())
        .scan(no_cache())
        .unwrap();
    assert!(index.assets.contains_key("/Visible/A"));
    assert_eq!(index.analysis.status, cc_uax_core::AnalysisStatus::Partial);
    assert!(
        index
            .failures
            .iter()
            .any(|failure| failure.stage == ScanFailureStage::Discovery
                && failure.message.contains("nesting limit"))
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn converts_mounted_disk_paths_to_canonical_package_paths() {
    assert_eq!(
        package_path_from_relative("Maps\\Main.UMAP", "Game/").unwrap(),
        "/Game/Maps/Main"
    );
    assert_eq!(
        package_path_from_relative("Widgets/W_HUD.uasset", "/Plugin").unwrap(),
        "/Plugin/Widgets/W_HUD"
    );
}

#[test]
fn scans_game_plugin_and_engine_mounts_once() {
    let root = temp_project("multi_mount");
    let plugin = root.join("Plugins/X/Content");
    let engine = root.join("Engine/Content");
    let unmapped = root.join("Unmapped");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::create_dir_all(&engine).unwrap();
    std::fs::create_dir_all(&unmapped).unwrap();
    std::fs::write(root.join("Content/GameAsset.uasset"), minimal_package()).unwrap();
    std::fs::write(plugin.join("PluginAsset.uasset"), minimal_package()).unwrap();
    std::fs::write(engine.join("EngineAsset.uasset"), minimal_package()).unwrap();
    std::fs::write(unmapped.join("Ignored.uasset"), minimal_package()).unwrap();

    let layout = ProjectLayout::discover(&root).unwrap();
    let mounts = MountTable::resolve(
        &layout,
        &["/Plugin=Plugins/X/Content,/Engine=Engine/Content".to_string()],
    )
    .unwrap();
    let index = ProjectScanner::with_mounts(layout, mounts)
        .scan(no_cache())
        .unwrap();

    assert_eq!(index.stats.discovered, 3);
    assert_eq!(index.stats.indexed, 3);
    assert_eq!(index.stats.failed, 0);
    assert!(index.asset("/Game/GameAsset").is_some());
    assert!(index.asset("/Plugin/PluginAsset").is_some());
    assert!(index.asset("/Engine/EngineAsset").is_some());
    assert!(index.asset("/Game/Ignored").is_none());

    std::fs::remove_dir_all(root).unwrap();
}

// FPluginManager mounts /{.uplugin base name}/, which routinely differs from the
// plugin's directory name. Leaving these unmounted made plugin packages invisible
// to inventory, adjacency and reachability; guessing the name from the directory
// would invent package paths the project does not contain.
#[test]
fn plugin_content_roots_mount_under_their_uplugin_name() {
    let root = temp_project("plugin_mounts");
    // Directory name and descriptor name disagree, as they do in real projects.
    let renamed = root.join("Plugins/MetaXR");
    std::fs::create_dir_all(renamed.join("Content")).unwrap();
    std::fs::write(renamed.join("OculusXR.uplugin"), "{}").unwrap();
    std::fs::write(renamed.join("Content/Rig.uasset"), minimal_package()).unwrap();
    // Plugins nest, and a code-only plugin has no content root to mount.
    let nested = root.join("Plugins/NVIDIA/DLSS");
    std::fs::create_dir_all(nested.join("Content")).unwrap();
    std::fs::write(nested.join("DLSS.uplugin"), "{}").unwrap();
    std::fs::write(nested.join("Content/Cfg.uasset"), minimal_package()).unwrap();
    let code_only = root.join("Plugins/CodeTool");
    std::fs::create_dir_all(code_only.join("Source")).unwrap();
    std::fs::write(code_only.join("CodeTool.uplugin"), "{}").unwrap();
    std::fs::write(root.join("Content/GameAsset.uasset"), minimal_package()).unwrap();

    let layout = ProjectLayout::discover(&root).unwrap();
    let mounts = MountTable::default_for(&layout);
    let roots = mounts
        .mounts()
        .iter()
        .map(|mount| mount.package_root())
        .collect::<Vec<_>>();
    assert_eq!(roots, vec!["/Game", "/DLSS", "/OculusXR"]);

    let index = ProjectScanner::with_mounts(layout, mounts)
        .scan(no_cache())
        .unwrap();
    assert_eq!(index.stats.discovered, 3);
    assert!(index.asset("/OculusXR/Rig").is_some());
    assert!(index.asset("/DLSS/Cfg").is_some());
    assert!(index.asset("/MetaXR/Rig").is_none());

    std::fs::remove_dir_all(root).unwrap();
}

// An explicit --mount names one root; it must not silently drop /Game or the
// project's other plugins, and naming an existing root redirects it.
#[test]
fn explicit_mounts_augment_the_discovered_defaults() {
    let root = temp_project("mount_merge");
    let plugin = root.join("Plugins/Extra");
    std::fs::create_dir_all(plugin.join("Content")).unwrap();
    std::fs::write(plugin.join("Extra.uplugin"), "{}").unwrap();
    std::fs::write(plugin.join("Content/P.uasset"), minimal_package()).unwrap();
    let other = root.join("Other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("O.uasset"), minimal_package()).unwrap();
    std::fs::write(root.join("Content/G.uasset"), minimal_package()).unwrap();

    let layout = ProjectLayout::discover(&root).unwrap();
    let mounts = MountTable::resolve(&layout, &["/Other=Other".to_string()]).unwrap();
    let index = ProjectScanner::with_mounts(layout, mounts)
        .scan(no_cache())
        .unwrap();

    assert!(index.asset("/Game/G").is_some());
    assert!(index.asset("/Extra/P").is_some());
    assert!(index.asset("/Other/O").is_some());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn duplicate_disk_root_is_a_structured_mount_failure() {
    let root = temp_project("duplicate_mount_root");
    std::fs::write(root.join("Content/A.uasset"), minimal_package()).unwrap();
    let layout = ProjectLayout::discover(&root).unwrap();
    let mounts = MountTable::resolve(&layout, &["/Plugin=Content".to_string()]).unwrap();
    let error = ProjectScanner::with_mounts(layout, mounts)
        .scan(no_cache())
        .unwrap_err();

    assert_eq!(error.index().stats.indexed, 1);
    assert_eq!(error.index().stats.discovered, 1);
    assert!(
        error
            .index()
            .failures
            .iter()
            .any(|failure| failure.stage == ScanFailureStage::Mount)
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn overlapping_mounts_that_map_the_same_package_fail_indexing() {
    let root = temp_project("duplicate_package");
    let content_asset = root.join("Content/Foo/A.uasset");
    let other = root.join("Other");
    std::fs::create_dir_all(content_asset.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(content_asset, minimal_package()).unwrap();
    std::fs::write(other.join("A.uasset"), minimal_package()).unwrap();
    let layout = ProjectLayout::discover(&root).unwrap();
    let mounts = MountTable::resolve(&layout, &["/Game/Foo=Other".to_string()]).unwrap();
    let error = ProjectScanner::with_mounts(layout, mounts)
        .scan(no_cache())
        .unwrap_err();

    assert_eq!(error.index().stats.discovered, 2);
    assert_eq!(error.index().stats.indexed, 1);
    // The duplicate is an asset-level failure, so the accounting still balances.
    assert_eq!(error.index().stats.failed, 1);
    assert!(error.index().failures.iter().any(|failure| {
        failure.stage == ScanFailureStage::Index
            && failure.message.contains("duplicate package path")
    }));

    std::fs::remove_dir_all(root).unwrap();
}
