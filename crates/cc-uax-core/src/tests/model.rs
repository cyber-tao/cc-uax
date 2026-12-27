use super::common::test_import;
use crate::diagnostic::DiagnosticCode;
use crate::name::NameMap;
use crate::object::PackageIndex;
use crate::property::TypeName;
use crate::reader::Reader;
use crate::{ByteRangePreview, Diagnostic, Severity};

#[test]
fn package_index_semantics() {
    assert!(PackageIndex(0).is_null());

    assert_eq!(PackageIndex(1).export_index(), Some(0));

    assert_eq!(PackageIndex(5).export_index(), Some(4));

    assert!(PackageIndex(5).import_index().is_none());

    assert_eq!(PackageIndex(-1).import_index(), Some(0));

    assert_eq!(PackageIndex(-3).import_index(), Some(2));

    assert_eq!(PackageIndex(i32::MIN).import_index(), None);
}

#[test]
fn typename_rejects_excessive_nesting() {
    let names = NameMap {
        names: vec!["Nested".to_string()],
    };
    let mut bytes = Vec::new();
    for _ in 0..=64 {
        bytes.extend_from_slice(&0_i32.to_le_bytes());
        bytes.extend_from_slice(&0_i32.to_le_bytes());
        bytes.extend_from_slice(&1_i32.to_le_bytes());
    }
    bytes.extend_from_slice(&0_i32.to_le_bytes());
    bytes.extend_from_slice(&0_i32.to_le_bytes());
    bytes.extend_from_slice(&0_i32.to_le_bytes());

    let end = bytes.len() as u64;
    let err = TypeName::parse(&mut Reader::new(&bytes), &names, end).unwrap_err();
    assert!(err.to_string().contains("nesting exceeds"));
}

#[test]
fn name_resolution_with_number() {
    let names = NameMap {
        names: vec!["Foo".to_string(), "Bar".to_string()],
    };

    assert_eq!(names.resolve(0, 0), "Foo");

    assert_eq!(names.resolve(1, 3), "Bar_2");

    assert_eq!(names.resolve(99, 0), "<invalid_name#99>");
}

#[test]
fn typename_display_nested() {
    let t = TypeName {
        name: "MapProperty".to_string(),

        params: vec![
            TypeName {
                name: "NameProperty".to_string(),

                params: vec![],
            },
            TypeName {
                name: "IntProperty".to_string(),

                params: vec![],
            },
        ],
    };

    assert_eq!(t.display(), "MapProperty(NameProperty,IntProperty)");

    let simple = TypeName {
        name: "IntProperty".to_string(),

        params: vec![],
    };

    assert_eq!(simple.display(), "IntProperty");
}

#[test]
fn diagnostic_json_shape_is_stable() {
    let diagnostic = Diagnostic::warning(
        DiagnosticCode::PropertyValueFallback,
        "/exports/2/properties/Health",
        "decoded property value using fallback bytes",
    )
    .with_offset(128)
    .with_context(crate::structured_value::json!({
        "preview": ByteRangePreview {
            start: 128,
            end: 132,
            size: 4,
            preview: "01020304".to_string(),
        }
    }));

    let json = serde_json_crate::to_value(&diagnostic).unwrap();
    assert_eq!(json["severity"], "warning");
    assert_eq!(json["code"], "property_value_fallback");
    assert_eq!(json["path"], "/exports/2/properties/Health");
    assert_eq!(json["offset"], 128);
    assert_eq!(json["context"]["preview"]["size"], 4);

    let info = Diagnostic::new(
        Severity::Info,
        DiagnosticCode::PropertyValueFallback,
        "/",
        "message",
    );
    let info_json = serde_json_crate::to_value(&info).unwrap();
    assert_eq!(info_json["severity"], "info");
    assert!(info_json.get("offset").is_none());
    assert!(info_json.get("context").is_none());
}

#[test]
fn package_references_partition() {
    let names = NameMap {
        names: [
            "Package",
            "Class",
            "/Game/Foo/BP_Bar",
            "/Script/Engine",
            "Actor",
            "/Script/CoreUObject",
            "/Game/Audio/SC_Test",
            "",
        ]
        .map(str::to_owned)
        .to_vec(),
    };
    let imports = [2, 3, 4, 2, 5, 6, 7].map(|name| test_import(i32::from(name == 4), name, 0, 5));
    let refs = crate::references::asset_references(&names, &imports, &[], None);
    assert_eq!(refs.assets, ["/Game/Audio/SC_Test", "/Game/Foo/BP_Bar"]);
    assert_eq!(refs.scripts, ["/Script/CoreUObject", "/Script/Engine"]);
}

#[test]
fn diagnostic_codes_are_unique_snake_case_and_serialize_as_their_string() {
    let mut seen = std::collections::BTreeSet::new();
    for code in DiagnosticCode::ALL {
        let text = code.as_str();
        assert!(!text.is_empty());
        assert!(
            text.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "{text} is not snake_case"
        );
        assert!(seen.insert(text), "{text} is declared twice");
        assert_eq!(
            serde_json_crate::to_string(&code).unwrap(),
            format!("\"{text}\"")
        );
        let parsed: DiagnosticCode = serde_json_crate::from_str(&format!("\"{text}\"")).unwrap();
        assert_eq!(parsed, code);
    }
}

fn summary_saved_by(version: &str) -> crate::model::AssetSummary {
    crate::model::AssetSummary {
        package_name: String::new(),
        tag: 0,
        legacy_file_version: 0,
        file_version_ue4: 0,
        file_version_ue5: 0,
        file_version_licensee: 0,
        package_flags: 0,
        filter_editor_only: false,
        total_header_size: 0,
        bulk_data_start_offset: 0,
        name_count: 0,
        import_count: 0,
        export_count: 0,
        saved_by_engine_version: version.to_string(),
        compatible_engine_version: String::new(),
        custom_versions: Vec::new(),
    }
}

#[test]
fn the_saving_release_is_read_from_the_engine_version_string() {
    use crate::model::EngineRelease;
    let release = |major, minor| Some(EngineRelease { major, minor });

    assert_eq!(
        summary_saved_by("5.7.4-40574608+++UE5+Release-5.7").saved_by_release(),
        release(5, 7)
    );
    assert_eq!(
        summary_saved_by("4.27.2-18319896+++UE4+Release-4.27").saved_by_release(),
        release(4, 27)
    );
    assert_eq!(summary_saved_by("0.0.0-0+").saved_by_release(), None);
    assert_eq!(summary_saved_by("garbage").saved_by_release(), None);
    assert_eq!(summary_saved_by("5.x.0-1+b").saved_by_release(), None);
}

#[test]
fn engine_releases_order_numerically_and_round_trip_as_strings() {
    use crate::model::EngineRelease;
    let parse = |text: &str| serde_json_crate::from_str::<EngineRelease>(&format!("\"{text}\""));

    let mut releases = ["5.0", "4.12", "4.5"].map(|text| parse(text).unwrap());
    releases.sort();
    assert_eq!(
        releases.map(|release| release.to_string()),
        ["4.5", "4.12", "5.0"]
    );
    assert_eq!(
        serde_json_crate::to_string(&releases[1]).unwrap(),
        "\"4.12\""
    );
    assert!(parse("5").is_err());
    assert!(parse("five.one").is_err());
    let counts = std::collections::BTreeMap::from([(releases[1], 3usize)]);
    assert_eq!(
        serde_json_crate::to_string(&counts).unwrap(),
        r#"{"4.12":3}"#
    );
    let back: std::collections::BTreeMap<EngineRelease, usize> =
        serde_json_crate::from_str(r#"{"4.12":3}"#).unwrap();
    assert_eq!(back, counts);
}
