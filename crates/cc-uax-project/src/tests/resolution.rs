use super::common::{minimal_package, temp_project};
use crate::scanner::build_project_index;
use crate::{
    AssetAnalysisSummary, AssetKind, AssetOwnership, AssetRecord, DefaultPropertyDeclaration,
    DefaultUnresolvedReason, DefaultValueSource, MountTable, ObjectReferenceEvidence,
    ProjectEntryPoints, ProjectIndex, ProjectLayout, ReferenceResolutionStatus, ScanFailure,
    ScanFailureStage, SerializedClassDefaults, SerializedRedirector,
};
use cc_uax_core::{AssetProperty, AssetView, DecodedValue, PackageView, PropertyDecodeStatus};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn record(root: &Path, package: &str, objects: &[&str]) -> AssetRecord {
    let bytes = minimal_package();
    let mut analysis = AssetAnalysisSummary::from_analysis(
        &PackageView::parse(&bytes).unwrap().analyze(AssetView::Full),
    );
    analysis.resolution.set_objects(objects.iter().copied());
    AssetRecord {
        package_path: package.to_owned(),
        mount_root: "/Game".to_owned(),
        file_path: root
            .join("Content")
            .join(format!("{}.uasset", package.trim_start_matches("/Game/"))),
        relative_path: format!("{}.uasset", package.trim_start_matches("/Game/")),
        asset_kind: AssetKind::Asset,
        ownership: AssetOwnership::ProjectAsset,
        forward_references: BTreeSet::new(),
        value_references: BTreeSet::new(),
        owned_sublevels: BTreeSet::new(),
        editor_only_references: BTreeSet::new(),
        analysis,
    }
}

fn index(root: &Path, records: Vec<AssetRecord>, failures: Vec<ScanFailure>) -> ProjectIndex {
    let layout = ProjectLayout::discover(root).unwrap();
    let discovered = records.len() + failures.len();
    build_project_index(
        layout.clone(),
        MountTable::default_for(&layout),
        ProjectEntryPoints::default(),
        records,
        failures,
        Vec::new(),
        discovered,
    )
}

fn redirect(root: &Path, package: &str, destination: Option<&str>, decoded: bool) -> AssetRecord {
    let name = package.rsplit('/').next().unwrap();
    let mut asset = record(root, package, &[name]);
    asset
        .analysis
        .resolution
        .redirectors
        .push(SerializedRedirector {
            object: name.to_owned(),
            destination_decoded: decoded,
            destination: destination.map(str::to_owned),
        });
    asset
}

fn reference(asset: &mut AssetRecord, target: &str) {
    asset
        .analysis
        .resolution
        .object_references
        .push(ObjectReferenceEvidence {
            target: target.to_owned(),
            occurrences: 1,
            source_paths: vec!["/exports/1/properties/0/value".to_owned()],
            omitted_sources: 0,
        });
}

#[test]
fn an_external_linker_target_cannot_make_a_value_only_referencer_nonisolated() {
    let root = temp_project("value_reference_isolation");
    let mut a = record(&root, "/Game/A", &["A"]);
    a.value_references.insert("/example/x".to_owned());
    let mut b = record(&root, "/Game/B", &["B"]);
    b.forward_references.insert("/Example/X".to_owned());
    let alone = index(&root, vec![a.clone()], Vec::new());
    let external = index(&root, vec![a.clone(), b.clone()], Vec::new());
    for project in [&alone, &external] {
        assert!(
            project
                .reachability
                .isolated_project_assets
                .contains("/Game/A")
        );
        assert!(!project.value_references.contains_key("/Game/A"));
    }
    assert!(external.forward["/Game/B"].contains("/Example/X"));

    let plugin = root.join("Plugins/Example");
    std::fs::create_dir_all(plugin.join("Content")).unwrap();
    std::fs::write(plugin.join("Example.uplugin"), b"{}").unwrap();
    let mut x = record(&root, "/Game/X", &["X"]);
    x.package_path = "/Example/X".to_owned();
    x.mount_root = "/Example".to_owned();
    x.file_path = plugin.join("Content/X.uasset");
    let mounted = index(&root, vec![a, b, x], Vec::new());
    assert!(mounted.value_references["/Game/A"].contains("/Example/X"));
    assert!(
        !mounted
            .reachability
            .isolated_project_assets
            .contains("/Game/A")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn redirect_resolution_keeps_the_saved_target_and_every_hop_without_rewriting_edges() {
    let root = temp_project("redirect_chain");
    let mut source = record(&root, "/Game/Source", &["Source"]);
    source.forward_references.insert("/Game/A".to_owned());
    reference(&mut source, "/game/a.a");
    let project = index(
        &root,
        vec![
            source,
            redirect(&root, "/Game/A", Some("/Game/B.B"), true),
            redirect(&root, "/Game/B", Some("/Game/C.C"), true),
            record(&root, "/Game/C", &["C"]),
        ],
        Vec::new(),
    );
    let result = project
        .dependency_resolutions
        .iter()
        .find(|item| item.source_package == "/Game/Source")
        .unwrap();
    assert_eq!(result.resolution.serialized_target, "/game/a.a");
    assert_eq!(
        result.resolution.status,
        ReferenceResolutionStatus::Resolved
    );
    assert_eq!(
        result.resolution.resolved_target.as_deref(),
        Some("/Game/C.C")
    );
    assert_eq!(result.resolution.redirect_chain.len(), 2);
    assert_eq!(result.resolution.redirect_chain[0].object, "/Game/A.A");
    assert_eq!(
        project.forward["/Game/Source"],
        BTreeSet::from(["/Game/A".to_owned()])
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_redirect_targets_cycles_null_and_undecoded_destinations_are_distinct() {
    let root = temp_project("redirect_failures");
    let mut source = record(&root, "/Game/Source", &["Source"]);
    for target in [
        "/Game/Notify.Notify",
        "/Game/A.A",
        "/Game/Null.Null",
        "/Game/Unknown.Unknown",
        "/Game/Exists.Absent",
        "/Game/Broken.Broken",
        "/Engine/Outside.Asset",
    ] {
        reference(&mut source, target);
    }
    let project = index(
        &root,
        vec![
            source,
            redirect(
                &root,
                "/Game/Notify",
                Some("/Game/Moved/Notify.Notify"),
                true,
            ),
            redirect(&root, "/Game/A", Some("/Game/B.B"), true),
            redirect(&root, "/Game/B", Some("/Game/A.A"), true),
            redirect(&root, "/Game/Null", None, true),
            redirect(&root, "/Game/Unknown", None, false),
            record(&root, "/Game/Exists", &["Exists"]),
        ],
        vec![ScanFailure::new(
            std::fs::canonicalize(&root)
                .unwrap()
                .join("Content/Broken.uasset"),
            ScanFailureStage::Parse,
            "fixture parse failed",
        )],
    );
    let results: Vec<_> = project
        .dependency_resolutions
        .iter()
        .filter(|item| item.source_package == "/Game/Source")
        .collect();
    for (target, status) in [
        (
            "/Game/Notify.Notify",
            ReferenceResolutionStatus::MissingPackage,
        ),
        ("/Game/A.A", ReferenceResolutionStatus::RedirectCycle),
        (
            "/Game/Null.Null",
            ReferenceResolutionStatus::NullRedirectDestination,
        ),
        (
            "/Game/Unknown.Unknown",
            ReferenceResolutionStatus::RedirectDestinationUndecoded,
        ),
        (
            "/Game/Exists.Absent",
            ReferenceResolutionStatus::ObjectNotSerialized,
        ),
        (
            "/Game/Broken.Broken",
            ReferenceResolutionStatus::PackageUnavailable,
        ),
    ] {
        let result = results
            .iter()
            .find(|item| item.resolution.serialized_target == target)
            .unwrap();
        assert_eq!(result.resolution.status, status, "{target}");
        assert!(result.resolution.resolved_target.is_none());
    }
    assert!(
        !results
            .iter()
            .any(|item| item.resolution.serialized_target.starts_with("/Engine/"))
    );
    let missing = results
        .iter()
        .find(|item| item.resolution.serialized_target == "/Game/Notify.Notify")
        .unwrap();
    assert_eq!(
        missing.resolution.redirect_chain[0].destination.as_deref(),
        Some("/Game/Moved/Notify.Notify")
    );
    std::fs::remove_dir_all(root).unwrap();
}

fn declaration(name: &str, type_name: &str, flags: u64) -> DefaultPropertyDeclaration {
    DefaultPropertyDeclaration {
        name: name.to_owned(),
        array_dim: 1,
        type_name: type_name.to_owned(),
        flags,
    }
}

fn defaults(root: &Path, name: &str, parent: &str, saved: Option<i64>) -> AssetRecord {
    let class = format!("{name}_C");
    let cdo = format!("Default__{name}_C");
    let mut asset = record(root, &format!("/Game/{name}"), &[&class, &cdo]);
    asset
        .analysis
        .resolution
        .classes
        .push(SerializedClassDefaults {
            class,
            parent_class: Some(parent.to_owned()),
            default_object: Some(cdo),
            archetype: None,
            declared_properties: if parent.starts_with("/Script/") {
                vec![declaration("Count", "IntProperty", 0)]
            } else {
                Vec::new()
            },
            property_status: Some(PropertyDecodeStatus::Complete),
            saved_properties: saved
                .into_iter()
                .map(|value| AssetProperty {
                    name: "Count".to_owned(),
                    type_name: "IntProperty".to_owned(),
                    array_index: 0,
                    value: DecodedValue::Integer(value),
                    guid: None,
                })
                .collect(),
        });
    asset
}

#[test]
fn cdo_default_queries_preserve_explicit_zero_inherit_saved_parent_and_leave_native_unknown() {
    let root = temp_project("default_sources");
    let project = index(
        &root,
        vec![
            defaults(&root, "Parent", "/Script/Engine.Actor", Some(12)),
            defaults(&root, "Inherited", "/Game/Parent.Parent_C", None),
            defaults(&root, "ExplicitZero", "/Game/Parent.Parent_C", Some(0)),
        ],
        Vec::new(),
    );
    let inherited = project.resolve_default("/Game/Inherited.Inherited_C", "Count", 0);
    assert_eq!(inherited.source, DefaultValueSource::InheritedParentCdo);
    assert_eq!(inherited.value, Some(DecodedValue::Integer(12)));
    assert_eq!(
        inherited.source_object.as_deref(),
        Some("/Game/Parent.Default__Parent_C")
    );
    assert_eq!(inherited.inheritance_chain.len(), 2);
    let explicit = project.resolve_default("/Game/ExplicitZero.ExplicitZero_C", "Count", 0);
    assert_eq!(explicit.source, DefaultValueSource::ExplicitSerialized);
    assert_eq!(explicit.value, Some(DecodedValue::Integer(0)));
    let native = project.resolve_default("/Game/Inherited.Inherited_C", "NotSaved", 0);
    assert_eq!(native.source, DefaultValueSource::NativeDefaultUnknown);
    assert!(native.value.is_none());
    assert_eq!(
        native.unresolved_reason,
        Some(DefaultUnresolvedReason::NativeClassDefaultsUnavailable)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn field_queries_include_parent_declarations_when_the_child_has_no_saved_override() {
    let root = temp_project("inherited_field_queries");
    let child = defaults(&root, "Child", "/Game/Parent.Parent_C", None);
    let mut parent = defaults(&root, "Parent", "/Script/Engine.Actor", Some(12));
    parent.analysis.resolution.classes[0]
        .declared_properties
        .push(declaration("NotSaved", "IntProperty", 0));
    let project = index(&root, vec![parent, child], Vec::new());
    let resolved = project
        .resolve_class_default_fields(&["/Game/Child.Child_C".to_owned()])
        .unwrap();
    let fields = &resolved["/Game/Child.Child_C"];
    assert_eq!(fields.len(), 2);
    let inherited = fields
        .iter()
        .find(|field| field.property == "Count")
        .unwrap();
    assert_eq!(inherited.source, DefaultValueSource::InheritedParentCdo);
    assert_eq!(inherited.value, Some(DecodedValue::Integer(12)));
    assert_eq!(
        inherited.source_class.as_deref(),
        Some("/Game/Parent.Parent_C")
    );
    let omitted = fields
        .iter()
        .find(|field| field.property == "NotSaved")
        .unwrap();
    assert_eq!(omitted.source, DefaultValueSource::DeclaredDefaultOmitted);
    assert_eq!(
        omitted.source_class.as_deref(),
        Some("/Game/Parent.Parent_C")
    );
    assert_eq!(
        omitted.unresolved_reason,
        Some(DefaultUnresolvedReason::OmittedEqualsTypeDefault)
    );
    assert!(omitted.value.is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn declared_properties_omitted_from_the_cdo_stop_at_the_declaring_class() {
    let root = temp_project("declared_omitted");
    let mut child = defaults(&root, "Child", "/Game/Parent.Parent_C", None);
    child.analysis.resolution.classes[0].declared_properties = vec![
        declaration("Own", "IntProperty", 0),
        declaration("Shape", "StructProperty", 0),
        declaration("Old", "IntProperty", 0x2000_0000),
        declaration("NoSave", "IntProperty", 0x0080_0000_0000_0000),
        declaration("Marked", "IntProperty", 0),
    ];
    child.analysis.resolution.classes[0]
        .saved_properties
        .push(AssetProperty {
            name: "Marked".to_owned(),
            type_name: "IntProperty".to_owned(),
            array_index: 0,
            value: serde_json::from_value(serde_json::json!({"@skipped": true})).unwrap(),
            guid: None,
        });
    let project = index(
        &root,
        vec![
            defaults(&root, "Parent", "/Script/Engine.Actor", Some(12)),
            child,
        ],
        Vec::new(),
    );
    for (property, reason) in [
        ("Own", DefaultUnresolvedReason::OmittedEqualsTypeDefault),
        ("Shape", DefaultUnresolvedReason::StructValueMissing),
        ("Old", DefaultUnresolvedReason::DeclaredNotSerialized),
        ("NoSave", DefaultUnresolvedReason::DeclaredNotSerialized),
        ("Marked", DefaultUnresolvedReason::OmittedEqualsTypeDefault),
    ] {
        let result = project.resolve_default("/Game/Child.Child_C", property, 0);
        assert_eq!(
            result.source,
            DefaultValueSource::DeclaredDefaultOmitted,
            "{property}"
        );
        assert_eq!(result.unresolved_reason, Some(reason), "{property}");
        assert!(result.value.is_none(), "{property}");
        assert_eq!(result.inheritance_chain.len(), 1, "{property}");
        assert_eq!(result.source_class.as_deref(), Some("/Game/Child.Child_C"));
        assert_eq!(
            result.source_object.as_deref(),
            Some("/Game/Child.Default__Child_C")
        );
    }
    let undeclared = project.resolve_default("/Game/Child.Child_C", "Nowhere", 0);
    assert_eq!(undeclared.source, DefaultValueSource::NativeDefaultUnknown);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_field_queries_reject_invalid_dimensions_and_bound_total_work() {
    use crate::DefaultFieldError;
    let root = temp_project("default_field_budget");
    for dimension in [0, -1, i32::MIN, 65_537, i32::MAX] {
        let mut asset = defaults(&root, "Class", "/Script/Engine.Actor", None);
        asset.analysis.resolution.classes[0].declared_properties[0].array_dim = dimension;
        let project = index(&root, vec![asset], Vec::new());
        let error = project
            .resolve_class_default_fields(&["/Game/Class.Class_C".to_owned()])
            .unwrap_err();
        if dimension <= 0 {
            assert!(matches!(
                error,
                DefaultFieldError::InvalidArrayDimension { .. }
            ));
        } else {
            assert!(matches!(
                error,
                DefaultFieldError::BudgetExceeded { limit: 65_536, .. }
            ));
        }
    }
    let mut asset = defaults(&root, "Class", "/Script/Engine.Actor", None);
    asset.analysis.resolution.classes[0].declared_properties[0].array_dim = 65_536;
    let project = index(&root, vec![asset.clone()], Vec::new());
    let values = project
        .resolve_class_default_fields(&["/Game/Class.Class_C".to_owned()])
        .unwrap();
    assert_eq!(values["/Game/Class.Class_C"].len(), 65_536);
    assert_eq!(values["/Game/Class.Class_C"][65_535].array_index, 65_535);
    asset.analysis.resolution.classes[0]
        .declared_properties
        .push(declaration("Second", "IntProperty", 0));
    let project = index(&root, vec![asset], Vec::new());
    assert!(matches!(
        project.resolve_class_default_fields(&["/Game/Class.Class_C".to_owned()]),
        Err(DefaultFieldError::BudgetExceeded { .. })
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_field_budget_is_shared_across_requested_classes() {
    let root = temp_project("default_field_shared_budget");
    let mut first = defaults(&root, "First", "/Script/Engine.Actor", None);
    let mut second = defaults(&root, "Second", "/Script/Engine.Actor", None);
    for asset in [&mut first, &mut second] {
        asset.analysis.resolution.classes[0].declared_properties[0].array_dim = 32_768;
    }
    let third = defaults(&root, "Third", "/Script/Engine.Actor", None);
    let project = index(&root, vec![first, second, third], Vec::new());
    let mut classes = vec![
        "/Game/First.First_C".to_owned(),
        "/Game/Second.Second_C".to_owned(),
    ];
    let values = project.resolve_class_default_fields(&classes).unwrap();
    assert_eq!(values.values().map(Vec::len).sum::<usize>(), 65_536);
    classes.push("/Game/Third.Third_C".to_owned());
    assert_eq!(
        project.resolve_class_default_fields(&classes).unwrap_err(),
        crate::DefaultFieldError::BudgetExceeded {
            class: "/Game/Third.Third_C".to_owned(),
            limit: 65_536,
        }
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn inherited_saved_overrides_do_not_consume_the_field_budget_twice() {
    let root = temp_project("default_field_inherited_budget");
    let mut parent = defaults(&root, "Parent", "/Script/Engine.Actor", None);
    parent.analysis.resolution.classes[0].declared_properties[0].array_dim = 65_536;
    for repeats_declaration in [false, true] {
        let mut child = defaults(&root, "Child", "/Game/Parent.Parent_C", Some(0));
        child.analysis.resolution.classes[0].saved_properties[0].name = "count".into();
        if repeats_declaration {
            child.analysis.resolution.classes[0].declared_properties =
                parent.analysis.resolution.classes[0]
                    .declared_properties
                    .clone();
            child.analysis.resolution.classes[0].declared_properties[0].name = "COUNT".into();
        }
        let project = index(&root, vec![parent.clone(), child], Vec::new());
        let values = project
            .resolve_class_default_fields(&["/Game/Child.Child_C".to_owned()])
            .unwrap();
        let fields = &values["/Game/Child.Child_C"];
        assert_eq!(fields.len(), 65_536);
        let spelling = if repeats_declaration {
            "COUNT"
        } else {
            "Count"
        };
        assert!(fields.iter().all(|field| field.property == spelling));
        assert_eq!(fields[0].source, DefaultValueSource::ExplicitSerialized);
        assert_eq!(fields[0].value, Some(DecodedValue::Integer(0)));
        assert_eq!(fields[65_535].array_index, 65_535);
        assert_eq!(
            fields[65_535].source,
            DefaultValueSource::DeclaredDefaultOmitted
        );
        assert_eq!(
            fields[65_535].source_class.as_deref(),
            Some(if repeats_declaration {
                "/Game/Child.Child_C"
            } else {
                "/Game/Parent.Parent_C"
            })
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn mixed_case_saved_values_keep_one_spelling_without_hiding_ambiguous_overrides() {
    let root = temp_project("saved_field_spellings");
    let mut child = defaults(&root, "Child", "/Script/Engine.Actor", Some(13));
    let class = &mut child.analysis.resolution.classes[0];
    class.declared_properties.clear();
    let mut sibling = class.saved_properties[0].clone();
    sibling.name = "count".into();
    class.saved_properties.push(sibling.clone());
    sibling.array_index = 1;
    class.saved_properties.push(sibling);
    let project = index(&root, vec![child], Vec::new());
    let values = project
        .resolve_class_default_fields(&["/Game/Child.Child_C".into()])
        .unwrap();
    let fields = &values["/Game/Child.Child_C"];
    assert_eq!(fields.len(), 2);
    assert!(fields.iter().all(|field| field.property == "Count"));
    assert_eq!(
        fields[0].unresolved_reason,
        Some(DefaultUnresolvedReason::AmbiguousSavedProperty)
    );
    assert_eq!(fields[1].value, Some(DecodedValue::Integer(13)));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn fixed_array_defaults_and_cdo_gaps_match_after_cache_reload() {
    use crate::cache::{CacheEntry, CachedParse, ProjectCache};
    use std::collections::HashMap;
    use std::sync::Arc;

    let root = temp_project("fixed_array_default_cache");
    let mut parent = defaults(&root, "Parent", "/Script/Engine.Actor", Some(12));
    parent.analysis.resolution.classes[0].declared_properties[0].array_dim = 3;
    let mut last_value = parent.analysis.resolution.classes[0].saved_properties[0].clone();
    last_value.array_index = 2;
    last_value.value = DecodedValue::Integer(30);
    parent.analysis.resolution.classes[0]
        .saved_properties
        .push(last_value);
    let mut child = defaults(&root, "Child", "/Game/Parent.Parent_C", Some(0));
    child.analysis.resolution.classes[0].saved_properties[0].name = "count".into();
    child.analysis.resolution.classes[0].saved_properties[0].array_index = 1;
    child.analysis.resolution.classes[0].archetype = Some("/Game/OldCdo.OldCdo".to_owned());
    let mut no_cdo = defaults(&root, "NoCdo", "/Game/Parent.Parent_C", None);
    no_cdo.analysis.resolution.classes[0].default_object = None;
    let mut absent_cdo = defaults(&root, "AbsentCdo", "/Game/Parent.Parent_C", None);
    absent_cdo.analysis.resolution.set_objects(["AbsentCdo_C"]);
    let mut wrong_archetype = defaults(&root, "WrongArchetype", "/Game/Parent.Parent_C", None);
    wrong_archetype.analysis.resolution.classes[0].archetype =
        Some("/Game/MissingCdo.MissingCdo".to_owned());
    let records = vec![
        parent,
        child,
        no_cdo,
        absent_cdo,
        wrong_archetype,
        redirect(
            &root,
            "/Game/OldCdo",
            Some("/Game/Parent.Default__Parent_C"),
            true,
        ),
        redirect(&root, "/Game/MissingCdo", Some("/Game/Parent.Absent"), true),
    ];
    let classes: Vec<_> = ["Child", "NoCdo", "AbsentCdo", "WrongArchetype"]
        .map(|name| format!("/Game/{name}.{name}_C"))
        .into_iter()
        .collect();
    let cold = index(&root, records.clone(), Vec::new())
        .resolve_class_default_fields(&classes)
        .unwrap();
    let fields = &cold["/Game/Child.Child_C"];
    assert_eq!(fields.len(), 3);
    for (array_index, value, source) in [
        (0, 12, DefaultValueSource::InheritedParentCdo),
        (1, 0, DefaultValueSource::ExplicitSerialized),
        (2, 30, DefaultValueSource::InheritedParentCdo),
    ] {
        let field = &fields[array_index];
        assert_eq!(field.property, "Count");
        assert_eq!(field.array_index, array_index as i32);
        assert_eq!(field.value, Some(DecodedValue::Integer(value)));
        assert_eq!(field.source, source);
        assert_eq!(field.unresolved_reason, None);
        assert_eq!(field.redirect_chain.len(), usize::from(array_index != 1));
    }
    for (class, reason) in [
        (
            "NoCdo",
            DefaultUnresolvedReason::ClassDefaultObjectUnavailable,
        ),
        (
            "AbsentCdo",
            DefaultUnresolvedReason::ClassDefaultObjectUnavailable,
        ),
        (
            "WrongArchetype",
            DefaultUnresolvedReason::ArchetypeIsNotParentCdo,
        ),
    ] {
        let fields = &cold[&format!("/Game/{class}.{class}_C")];
        assert_eq!(fields.len(), 3);
        assert!(fields.iter().all(|field| {
            field.source == DefaultValueSource::Unresolved
                && field.unresolved_reason == Some(reason)
                && field.value.is_none()
        }));
    }
    let path = root.join("cache.sqlite");
    let entries: HashMap<_, _> = records
        .iter()
        .map(|asset| {
            (
                asset.relative_path.clone(),
                CacheEntry {
                    mtime: 1,
                    size: 2,
                    parse: CachedParse::Ok,
                    references: Vec::new(),
                    owned_sublevels: Vec::new(),
                    editor_only_references: Vec::new(),
                    analysis: Some(Arc::new(asset.analysis.clone())),
                    reason: None,
                },
            )
        })
        .collect();
    {
        let mut cache = ProjectCache::open(&path).unwrap();
        assert!(cache.store(entries).unwrap());
    }
    let cache = ProjectCache::open(&path).unwrap();
    let warm_records = records
        .into_iter()
        .map(|mut asset| {
            asset.analysis = cache
                .lookup(&asset.relative_path, 1, 2)
                .unwrap()
                .analysis
                .as_deref()
                .unwrap()
                .clone();
            asset
        })
        .collect();
    let warm = index(&root, warm_records, Vec::new())
        .resolve_class_default_fields(&classes)
        .unwrap();
    assert_eq!(warm, cold);
    drop(cache);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn declarations_keep_their_type_and_flags_in_the_summary() {
    let bytes = minimal_package();
    let mut analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
    analysis.exports = serde_json::from_value(serde_json::json!([
        {"index":1,"name":"Child_C","class":"/Script/Engine.BlueprintGeneratedClass","outer_index":0,"full_name":"Child_C",
         "script":{"super_struct":"/Script/Engine.Actor","class":{"flags":0,"generated_by":"Child","default_object":"Default__Child_C"},
           "properties":[{"name":"Shape","type_name":"StructProperty","flags":2684354560u64,"array_dim":1}]}},
        {"index":2,"name":"Default__Child_C","class":"Child_C","outer_index":0,"full_name":"Default__Child_C","property_status":"complete"}
    ])).unwrap();
    let summary = AssetAnalysisSummary::from_analysis(&analysis);
    let declared = &summary.resolution.classes[0].declared_properties[0];
    assert_eq!(declared.type_name, "StructProperty");
    assert_eq!(declared.flags, 2684354560);
}

#[test]
fn missing_or_incomplete_cdo_parent_and_inheritance_cycles_do_not_invent_defaults() {
    let root = temp_project("default_gaps");
    let mut incomplete = defaults(&root, "Incomplete", "/Game/Parent.Parent_C", None);
    incomplete.analysis.resolution.classes[0].property_status =
        Some(PropertyDecodeStatus::FailedAfterEntries);
    let mut missing_cdo = defaults(&root, "MissingCdo", "/Game/Parent.Parent_C", None);
    missing_cdo
        .analysis
        .resolution
        .set_objects(["MissingCdo_C"]);
    let project = index(
        &root,
        vec![
            defaults(&root, "Parent", "/Script/Engine.Actor", Some(12)),
            incomplete,
            missing_cdo,
            defaults(&root, "MissingParent", "/Game/Absent.Absent_C", None),
            defaults(&root, "CycleA", "/Game/CycleB.CycleB_C", None),
            defaults(&root, "CycleB", "/Game/CycleA.CycleA_C", None),
        ],
        Vec::new(),
    );
    for (class, reason) in [
        (
            "Incomplete",
            DefaultUnresolvedReason::IncompleteSavedProperties,
        ),
        (
            "MissingCdo",
            DefaultUnresolvedReason::ClassDefaultObjectUnavailable,
        ),
        ("MissingParent", DefaultUnresolvedReason::ClassUnavailable),
        ("CycleA", DefaultUnresolvedReason::InheritanceCycle),
    ] {
        let result = project.resolve_default(&format!("/Game/{class}.{class}_C"), "Count", 0);
        assert_eq!(result.source, DefaultValueSource::Unresolved, "{class}");
        assert_eq!(result.unresolved_reason, Some(reason), "{class}");
        assert!(result.value.is_none(), "{class}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn summary_bounds_reference_samples_and_only_caches_generated_class_cdo_values() {
    let bytes = minimal_package();
    let mut analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
    analysis.exports = serde_json::from_value(serde_json::json!([
        {"index":1,"name":"Child_C","class":"/Script/Engine.BlueprintGeneratedClass","outer_index":0,"full_name":"Child_C",
         "script":{"super_struct":"/Script/Engine.Actor","class":{"flags":0,"generated_by":"Child","default_object":"Default__Child_C"}}},
        {"index":2,"name":"Default__Child_C","class":"Child_C","outer_index":0,"full_name":"Default__Child_C","property_status":"complete",
         "properties":[{"name":"Count","type_name":"IntProperty","value":0}]},
        {"index":3,"name":"NativeData","class":"/Script/Engine.DataAsset","outer_index":0,"full_name":"NativeData",
         "properties":[{"name":"Targets","type_name":"ArrayProperty","value":[
             {"ref":"/Game/Target.Target","index":-1},{"ref":"/Game/Target.Target","index":-1},
             {"ref":"/Game/Target.Target","index":-1},{"ref":"/Game/Target.Target","index":-1},
             {"ref":"/Game/Target.Target","index":-1},{"ref":"/Game/Target.Target","index":-1},
             {"ref":"/Game/Target.Target","index":-1}]}]}
    ])).unwrap();
    let summary = AssetAnalysisSummary::from_analysis(&analysis);
    assert_eq!(summary.resolution.classes.len(), 1);
    assert_eq!(
        summary.resolution.classes[0].saved_properties[0].value,
        DecodedValue::Integer(0)
    );
    let reference = &summary.resolution.object_references[0];
    assert_eq!(reference.occurrences, 7);
    assert_eq!(reference.source_paths.len(), 4);
    assert_eq!(reference.omitted_sources, 3);
    let json = serde_json::to_vec(&summary).unwrap();
    let restored: AssetAnalysisSummary = serde_json::from_slice(&json).unwrap();
    assert_eq!(restored, summary);
}

#[test]
fn field_paths_and_string_literals_are_not_misclassified_as_uobject_exports() {
    let bytes = minimal_package();
    let mut analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
    analysis.exports = serde_json::from_value(serde_json::json!([
        {"index":1,"name":"Data","class":"/Script/Engine.DataAsset","outer_index":0,"full_name":"Data",
         "properties":[
             {"name":"Field","type_name":"FieldPathProperty","value":{"path":["NativeField"],"owner":{"ref":"/Game/Owner.Owner_C","index":-1}}},
             {"name":"Description","type_name":"StrProperty","value":"/Game/Missing.NotAnObjectReference"}
         ],"script":{"bytecode":{"buffer_size":0,"serialized_size":0,"references":[
             {"kind":"function_name","target":"VirtualName"},
             {"kind":"property_reference","target":"/Game/Owner.Owner_C.NativeField"},
             {"kind":"class","target":"/Game/Owner.Owner_C"}
         ]}}}
    ])).unwrap();
    let summary = AssetAnalysisSummary::from_analysis(&analysis);
    assert_eq!(summary.resolution.object_references.len(), 1);
    assert_eq!(
        summary.resolution.object_references[0].target,
        "/Game/Owner.Owner_C"
    );
    assert_eq!(summary.resolution.object_references[0].occurrences, 2);
}

#[test]
fn a_custom_archetype_cannot_be_treated_as_the_parent_cdo() {
    let root = temp_project("default_archetype");
    let mut child = defaults(&root, "Child", "/Game/Parent.Parent_C", None);
    child.analysis.resolution.classes[0].archetype = Some("/Game/Other.Other".to_owned());
    let project = index(
        &root,
        vec![
            defaults(&root, "Parent", "/Script/Engine.Actor", Some(12)),
            child,
            record(&root, "/Game/Other", &["Other"]),
        ],
        Vec::new(),
    );
    let result = project.resolve_default("/Game/Child.Child_C", "Count", 0);
    assert_eq!(result.source, DefaultValueSource::Unresolved);
    assert_eq!(
        result.unresolved_reason,
        Some(DefaultUnresolvedReason::ArchetypeIsNotParentCdo)
    );
    assert!(result.value.is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn parent_cdo_archetype_identity_ignores_case() {
    let root = temp_project("default_archetype_case");
    let mut child = defaults(&root, "Child", "/Game/Parent.Parent_C", None);
    child.analysis.resolution.classes[0].archetype =
        Some("/game/parent.default__parent_c".to_owned());
    let project = index(
        &root,
        vec![
            defaults(&root, "Parent", "/Script/Engine.Actor", Some(12)),
            child,
        ],
        Vec::new(),
    );
    let value = project.resolve_default("/Game/Child.Child_C", "Count", 0);
    assert_eq!(value.source, DefaultValueSource::InheritedParentCdo);
    assert_eq!(value.value, Some(DecodedValue::Integer(12)));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn warm_cache_retains_typed_saved_defaults_and_redirector_evidence() {
    use crate::cache::{CacheEntry, CachedParse, ProjectCache};
    use std::collections::HashMap;

    let root = temp_project("resolution_cache");
    let path = root.join("cache.sqlite");
    let mut asset = defaults(&root, "Child", "/Script/Engine.Actor", Some(0));
    asset
        .analysis
        .resolution
        .redirectors
        .push(SerializedRedirector {
            object: "OldName".to_owned(),
            destination_decoded: true,
            destination: Some("/Game/Child.Child_C".to_owned()),
        });
    let entry = CacheEntry {
        mtime: 1,
        size: 2,
        parse: CachedParse::Ok,
        references: Vec::new(),
        owned_sublevels: Vec::new(),
        editor_only_references: Vec::new(),
        analysis: Some(std::sync::Arc::new(asset.analysis)),
        reason: None,
    };
    {
        let mut cache = ProjectCache::open(&path).unwrap();
        cache
            .store(HashMap::from([("Child".to_owned(), entry.clone())]))
            .unwrap();
    }
    let cache = ProjectCache::open(&path).unwrap();
    assert_eq!(cache.lookup("Child", 1, 2), Some(&entry));
    drop(cache);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn compact_evidence_omits_only_proven_local_objects_and_native_module_targets() {
    let bytes = minimal_package();
    let mut analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
    analysis.exports = serde_json::from_value(serde_json::json!([
        {"index":1,"name":"Data","class":"/Script/Engine.DataAsset","outer_index":0,"full_name":"Data",
         "properties":[{"name":"Targets","type_name":"ArrayProperty","value":[
             {"ref":"Data.Component","index":2}, {"ref":"MissingLocal","index":-1},
             {"ref":"Old","index":3}, {"ref":"/Script/Engine.Actor","index":-2},
             {"ref":"/Game/Other.Other","index":-3}
         ]}]},
        {"index":2,"name":"Component","class":"/Script/Engine.ActorComponent","outer_index":1,"full_name":"Data.Component"},
        {"index":3,"name":"Old","class":"/Script/CoreUObject.ObjectRedirector","outer_index":0,"full_name":"Old",
         "redirector_destination":{"ref":"/Game/New.New","index":-4}}
    ])).unwrap();
    let summary = AssetAnalysisSummary::from_analysis(&analysis);
    let targets: BTreeSet<_> = summary
        .resolution
        .object_references
        .iter()
        .map(|reference| reference.target.as_str())
        .collect();
    assert_eq!(
        targets,
        BTreeSet::from(["MissingLocal", "Old", "/Game/Other.Other"])
    );
    assert_eq!(summary.resolution.object_keys.len(), 3);
    assert_eq!(summary.resolution.redirectors.len(), 1);
    let inventory = summary.inventory_summary();
    assert!(inventory.resolution.is_empty());
    assert_eq!(inventory.coverage, summary.coverage);
    assert_eq!(inventory.status, summary.status);
    assert!(!summary.resolution.is_empty());
}

#[test]
fn indexed_external_objects_remain_addressable_under_their_owning_package() {
    let root = temp_project("external_object_identity");
    let mut source = record(&root, "/Game/Source", &["Source"]);
    reference(&mut source, "/Game/Map.Map:PersistentLevel.Actor");
    let project = index(
        &root,
        vec![
            source,
            record(&root, "/Game/Map", &["Map"]),
            record(
                &root,
                "/Game/External",
                &["/Game/Map.Map.PersistentLevel.Actor"],
            ),
        ],
        Vec::new(),
    );
    assert!(
        !project
            .dependency_resolutions
            .iter()
            .any(|resolution| resolution.source_package == "/Game/Source")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn lazy_object_lookups_preserve_local_colon_names_and_external_duplicate_precedence() {
    let root = temp_project("lazy_object_lookup");
    let project = index(
        &root,
        vec![
            record(&root, "/Game/Target", &["Target:Component"]),
            record(&root, "/Game/Map", &["Map"]),
            record(
                &root,
                "/Game/AExternal",
                &["/Game/Map.Map.PersistentLevel.Actor"],
            ),
            record(
                &root,
                "/Game/ZExternal",
                &["/game/map.map.persistentlevel.actor"],
            ),
        ],
        Vec::new(),
    );
    let resolver = crate::resolution::ReferenceResolver::new(
        &project.assets,
        &project.mounts,
        &project.failures,
    );
    for _ in 0..2 {
        let local = resolver.resolve("/Game/Target", "/game/target.target.component");
        assert_eq!(local.status, ReferenceResolutionStatus::Resolved);
        assert_eq!(
            local.resolved_target.as_deref(),
            Some("/Game/Target.target.component")
        );
        let external = resolver.resolve("/Game/Map", "/Game/Map.Map:PersistentLevel.Actor");
        assert_eq!(external.status, ReferenceResolutionStatus::Resolved);
        assert_eq!(
            external.resolved_target.as_deref(),
            Some("/game/map.map.persistentlevel.actor")
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn cached_default_floats_keep_their_exact_bits_and_public_json() {
    use crate::cache::{CacheEntry, CachedParse, ProjectCache};
    use std::collections::HashMap;
    use std::sync::Arc;

    let root = temp_project("default_float_roundtrip");
    let path = root.join("cache.sqlite");
    let numbers = [
        0.8745098114013672_f64,
        f64::from_bits(1),
        -0.0,
        1e-300,
        f64::MAX,
        std::f32::consts::PI as f64,
    ];
    let mut asset = defaults(&root, "Child", "/Script/Engine.Actor", None);
    asset.analysis.resolution.classes[0]
        .saved_properties
        .push(AssetProperty {
            name: "Colors".to_owned(),
            type_name: "ArrayProperty".to_owned(),
            array_index: 0,
            value: DecodedValue::Array(numbers.iter().copied().map(DecodedValue::Float).collect()),
            guid: None,
        });
    let expected_json = serde_json::to_string(&asset.analysis).unwrap();
    let entry = CacheEntry {
        mtime: 1,
        size: 2,
        parse: CachedParse::Ok,
        references: Vec::new(),
        owned_sublevels: Vec::new(),
        editor_only_references: Vec::new(),
        analysis: Some(Arc::new(asset.analysis)),
        reason: None,
    };
    {
        let mut cache = ProjectCache::open(&path).unwrap();
        cache
            .store(HashMap::from([("Child".to_owned(), entry)]))
            .unwrap();
    }
    let cache = ProjectCache::open(&path).unwrap();
    let actual = cache
        .lookup("Child", 1, 2)
        .unwrap()
        .analysis
        .as_ref()
        .unwrap();
    let values = actual.resolution.classes[0].saved_properties[0]
        .value
        .as_array()
        .unwrap();
    assert_eq!(values.len(), numbers.len());
    for (actual, expected) in values.iter().zip(numbers) {
        assert_eq!(actual.as_f64().unwrap().to_bits(), expected.to_bits());
    }
    assert_eq!(
        serde_json::to_string(actual.as_ref()).unwrap(),
        expected_json
    );
    drop(cache);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn nonfinite_saved_defaults_are_cached_and_reload_intact() {
    use crate::cache::{CacheEntry, CachedParse, ProjectCache};
    use std::collections::HashMap;
    use std::sync::Arc;

    let root = temp_project("nonfinite_default_cache");
    let path = root.join("cache.sqlite");
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut asset = defaults(&root, "Child", "/Script/Engine.Actor", None);
        let mut fields = cc_uax_core::ValueMap::new();
        fields.insert("number".to_owned(), DecodedValue::Float(value));
        asset.analysis.resolution.classes[0]
            .saved_properties
            .push(AssetProperty {
                name: "Nested".to_owned(),
                type_name: "ArrayProperty".to_owned(),
                array_index: 0,
                value: DecodedValue::Array(vec![DecodedValue::Object(fields)]),
                guid: None,
            });
        let entry = CacheEntry {
            mtime: 1,
            size: 2,
            parse: CachedParse::Ok,
            references: Vec::new(),
            owned_sublevels: Vec::new(),
            editor_only_references: Vec::new(),
            analysis: Some(Arc::new(asset.analysis)),
            reason: None,
        };
        let current = HashMap::from([("Child".to_owned(), entry)]);
        let mut cache = ProjectCache::open(&path).unwrap();
        assert!(cache.store(current.clone()).unwrap());
        assert!(!cache.store(current).unwrap());
        drop(cache);
        let cache = ProjectCache::open(&path).unwrap();
        let entry = cache
            .lookup("Child", 1, 2)
            .expect("a warm reload is not a miss");
        assert_eq!(entry.parse, CachedParse::Ok);
        let analysis = entry.analysis.as_ref().expect("the summary was cached");
        let DecodedValue::Array(items) = &analysis.resolution.classes[0].saved_properties[0].value
        else {
            panic!("array");
        };
        let DecodedValue::Object(fields) = &items[0] else {
            panic!("object");
        };
        let restored = fields.get("number").and_then(DecodedValue::as_f64).unwrap();
        assert_eq!(restored.is_nan(), value.is_nan());
        if !value.is_nan() {
            assert_eq!(restored, value);
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn scalar_children_do_not_hide_nested_references_or_change_source_paths() {
    let bytes = minimal_package();
    let mut analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
    analysis.exports = serde_json::from_value(serde_json::json!([
        {"index":1,"name":"Data","class":"/Script/Engine.DataAsset","outer_index":0,"full_name":"Data",
         "properties":[{"name":"Mixed","type_name":"StructProperty","value":{
             "r/g~b": [0, false, "literal", {"ref":"/Game/Other.Other","index":-1}],
             "number":2.5
         }}]}
    ])).unwrap();
    let summary = AssetAnalysisSummary::from_analysis(&analysis);
    let reference = &summary.resolution.object_references[0];
    assert_eq!(summary.resolution.object_references.len(), 1);
    assert_eq!(reference.target, "/Game/Other.Other");
    assert_eq!(
        reference.source_paths,
        ["/exports/1/properties/0/value/r~1g~0b/3"]
    );
}

fn macro_call(target: &str) -> cc_uax_core::BlueprintMacroInstance {
    cc_uax_core::BlueprintMacroInstance {
        node_index: 1,
        node_path: "BP.Call".to_owned(),
        owner_graph: "BP.Graph".to_owned(),
        target_graph: Some(target.to_owned()),
        target_blueprint: None,
        target_guid: None,
        resolution: cc_uax_core::MacroTargetResolution::ExternalPackage,
        evidence: cc_uax_core::BlueprintEvidence {
            export_index: 1,
            property_path: "MacroGraphReference".to_owned(),
        },
    }
}

fn macro_body(path: &str, called: &[&str]) -> cc_uax_core::BlueprintMacroBody {
    cc_uax_core::BlueprintMacroBody {
        graph_index: 1,
        graph_path: path.to_owned(),
        node_indices: vec![2],
        called_graphs: called.iter().map(|target| (*target).to_owned()).collect(),
    }
}

fn macro_focus(caller_target: &str) -> BTreeMap<String, cc_uax_core::AssetAnalysis> {
    let bytes = minimal_package();
    let mut analysis = PackageView::parse(&bytes).unwrap().analyze(AssetView::Full);
    analysis.blueprint_semantics = Some(cc_uax_core::BlueprintSemantics {
        macros: vec![macro_call(caller_target)],
        ..Default::default()
    });
    BTreeMap::from([("/Game/Caller".to_owned(), analysis)])
}

fn macro_project(root: &Path, packages: &[&str]) -> ProjectIndex {
    let mut records = vec![record(root, "/Game/Caller", &["Caller"])];
    records.extend(
        packages
            .iter()
            .map(|package| record(root, package, &["Lib"])),
    );
    index(root, records, Vec::new())
}

#[test]
fn macro_dependencies_are_found_case_insensitively_and_transitively() {
    let root = temp_project("macro_dependency_case");
    let project = macro_project(&root, &["/Game/Lib1", "/Game/Lib2"]);
    let focused = macro_focus("/game/LIB1.Lib1.A");
    let closures = project.focused_macro_closures_with(&focused, |record| {
        Ok(match record.package_path.as_str() {
            "/Game/Lib1" => cc_uax_core::BlueprintSemantics {
                macros: vec![macro_call("/Game/Lib2.Lib2.B")],
                macro_bodies: vec![macro_body("Lib1.A", &["/Game/Lib2.Lib2.B"])],
                ..Default::default()
            },
            _ => cc_uax_core::BlueprintSemantics {
                macro_bodies: vec![macro_body("Lib2.B", &[])],
                ..Default::default()
            },
        })
    });
    let closure = &closures["/Game/Caller"];
    assert!(closure.complete, "{:?}", closure.unresolved_targets);
    assert_eq!(closure.graphs.len(), 2);
    assert!(closure.dependency_issues.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn unindexed_and_unloadable_macro_dependencies_are_recorded_as_issues() {
    let root = temp_project("macro_dependency_issues");
    let project = macro_project(&root, &["/Game/Broken"]);
    let missing = project
        .focused_macro_closures_with(&macro_focus("/Game/Absent.Absent.A"), |_| {
            panic!("an unindexed dependency has nothing to load")
        });
    let closure = &missing["/Game/Caller"];
    assert!(!closure.complete);
    assert_eq!(
        closure.dependency_issues["/Game/Absent"],
        "Macro dependency is not indexed in the supplied mounts"
    );
    let broken = project.focused_macro_closures_with(&macro_focus("/Game/Broken.Broken.A"), |_| {
        Err("Failed to read macro dependency: denied".to_owned())
    });
    let closure = &broken["/Game/Caller"];
    assert!(!closure.complete);
    assert_eq!(
        closure.dependency_issues["/Game/Broken"],
        "Failed to read macro dependency: denied"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn export_names_are_hashed_keys_that_round_trip_and_match_loosely() {
    let mut evidence = crate::AssetResolutionEvidence::default();
    evidence.set_objects([
        "Graph.Node_1",
        "Default__BP_C",
        "Target:Component",
        "/Game/Map.Map.PersistentLevel.Actor",
        "Graph.Node_1",
    ]);
    assert_eq!(evidence.object_keys.len(), 3);
    assert_eq!(
        evidence.external_objects,
        ["/Game/Map.Map.PersistentLevel.Actor"]
    );
    for name in [
        "graph.node_1",
        "DEFAULT__bp_c",
        "Target.Component",
        "target:component",
    ] {
        assert!(evidence.contains_object(name), "{name}");
    }
    assert!(!evidence.contains_object("Missing"));
    assert!(!evidence.contains_object("/Game/Map.Map.PersistentLevel.Actor"));
    assert!(evidence.contains_qualified("/Game/Pkg", "/game/pkg.graph.NODE_1"));
    assert!(evidence.contains_qualified("/Game/Pkg", "/Game/Map.Map.PersistentLevel.Actor"));
    assert!(!evidence.contains_qualified("/Game/Pkg", "/Game/Other.Graph.Node_1"));

    let json = serde_json::to_value(&evidence).unwrap();
    let keys = json["object_keys"].as_str().unwrap();
    assert_eq!(keys.len(), 48);
    assert!(
        keys.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    let restored: crate::AssetResolutionEvidence = serde_json::from_value(json).unwrap();
    assert_eq!(restored, evidence);
    assert!(
        serde_json::from_value::<crate::AssetResolutionEvidence>(
            serde_json::json!({"object_keys": "xyz"})
        )
        .is_err()
    );
    assert!(
        serde_json::to_value(crate::AssetResolutionEvidence::default())
            .unwrap()
            .get("object_keys")
            .is_none()
    );
}

#[test]
fn local_objects_resolve_with_the_queried_spelling_and_external_ones_with_the_stored_one() {
    let root = temp_project("hashed_object_resolution");
    let project = index(
        &root,
        vec![
            record(&root, "/Game/Target", &["Target", "Target:Component"]),
            record(&root, "/Game/Map", &["Map"]),
            record(
                &root,
                "/Game/External",
                &["/Game/Map.Map.PersistentLevel.Actor"],
            ),
        ],
        Vec::new(),
    );
    let resolver = crate::resolution::ReferenceResolver::new(
        &project.assets,
        &project.mounts,
        &project.failures,
    );
    let local = resolver.resolve("/Game/Target", "/game/target.Target.component");
    assert_eq!(local.status, ReferenceResolutionStatus::Resolved);
    assert_eq!(
        local.resolved_target.as_deref(),
        Some("/Game/Target.Target.component")
    );
    let external = resolver.resolve("/Game/Map", "/game/map.map:persistentlevel.actor");
    assert_eq!(
        external.resolved_target.as_deref(),
        Some("/Game/Map.Map.PersistentLevel.Actor")
    );
    let missing = resolver.resolve("/Game/Target", "/Game/Target.Missing");
    assert_eq!(
        missing.status,
        ReferenceResolutionStatus::ObjectNotSerialized
    );
    std::fs::remove_dir_all(root).unwrap();
}
