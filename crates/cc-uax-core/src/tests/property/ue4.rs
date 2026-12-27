//! Property-layer gates a UE4-format package can reach: each test sits on both
//! sides of the version threshold the UE loader checks.

use super::super::common::*;
use crate::DecodedValue;
use crate::model::OpaqueReason;
use crate::name::NameMap;
use crate::pin::{PinSerCtx, parse_pin_type};
use crate::property::{
    ParseCtx, parse_object_properties, parse_properties, parse_soft_object,
    parse_struct_properties_report, parse_text,
};
use crate::reader::Reader;
use crate::version::{
    FEditorObjectVersion, FFortniteMainBranchObjectVersion, FFrameworkObjectVersion,
    FReleaseObjectVersion, FSequencerObjectVersion, SerializationPolicy, ue4,
};

fn names(list: &[&str]) -> NameMap {
    NameMap {
        names: list.iter().map(|name| name.to_string()).collect(),
    }
}

fn ctx(names: &NameMap, ue4: i32, serialization: SerializationPolicy) -> ParseCtx<'_> {
    ParseCtx {
        names,
        resolve_object: &|_| DecodedValue::Null,
        pins: PinSerCtx::default(),
        soft_object_paths: &[],
        soft_object_paths_unavailable: false,
        serialization,
        file_version_ue4: ue4,
        file_version_ue5: 0,
        nested_diagnostics: Default::default(),
        nesting_depth: Default::default(),
    }
}

fn editor(version: i32) -> SerializationPolicy {
    SerializationPolicy {
        editor_version: version,
        ..Default::default()
    }
}

fn parse_text_at(
    bytes: &[u8],
    ue4: i32,
    serialization: SerializationPolicy,
) -> (anyhow::Result<DecodedValue>, u64) {
    let table = names(&["None"]);
    let context = ctx(&table, ue4, serialization);
    let mut r = Reader::new(bytes);
    let value = parse_text(&mut r, &context, bytes.len() as u64, 0);
    (value, r.pos())
}

fn base_text(v: &mut Vec<u8>, source: &str) {
    push_u32(v, 0);
    v.push(0);
    push_fstring(v, "NS");
    push_fstring(v, "KEY");
    push_fstring(v, source);
}

#[test]
fn text_gender_type_only_exists_from_ue413() {
    let mut data = Vec::new();
    push_u32(&mut data, 0);
    data.push(2); // OrderedFormat
    base_text(&mut data, "{0}");
    push_i32(&mut data, 1);
    data.push(5);
    for (release, supported) in [((4, 12), false), ((4, 13), true), ((4, 27), true)] {
        let index = crate::version::RELEASES
            .iter()
            .position(|&r| r == release)
            .unwrap();
        let (result, pos) = parse_text_at(&data, ue4::LATEST_BY_RELEASE[index], editor(-1));
        assert_eq!(result.is_ok(), supported, "{release:?}");
        assert_eq!(pos, data.len() as u64);
    }
}

#[test]
fn text_below_the_history_version_is_source_namespace_key_then_flags() {
    let mut v = Vec::new();
    push_fstring(&mut v, "Src");
    push_fstring(&mut v, "NS");
    push_fstring(&mut v, "K");
    push_u32(&mut v, 7);
    let (value, pos) = parse_text_at(&v, ue4::VER_UE4_FTEXT_HISTORY - 1, editor(-1));
    let value = value.unwrap();
    assert_eq!(pos, v.len() as u64);
    assert_eq!(value["text"], "Src");
    assert_eq!(value["namespace"], "NS");
    assert_eq!(value["key"], "K");
    assert_eq!(value["flags"], 7);

    // Before the namespace and key were added only the source string precedes the flags.
    let mut v = Vec::new();
    push_fstring(&mut v, "Src");
    push_u32(&mut v, 3);
    let (value, pos) = parse_text_at(
        &v,
        ue4::VER_UE4_ADDED_NAMESPACE_AND_KEY_DATA_TO_FTEXT - 1,
        editor(-1),
    );
    let value = value.unwrap();
    assert_eq!(pos, v.len() as u64);
    assert_eq!(value["text"], "Src");
    assert_eq!(value["namespace"], "");
    assert_eq!(value["flags"], 3);

    // At the history version the history byte and a Base history follow the flags.
    let mut v = Vec::new();
    base_text(&mut v, "Src");
    let (value, pos) = parse_text_at(&v, ue4::VER_UE4_FTEXT_HISTORY, editor(-1));
    assert_eq!(value.unwrap()["text"], "Src");
    assert_eq!(pos, v.len() as u64);
}

#[test]
fn text_none_history_reads_the_culture_invariant_string_from_its_editor_version() {
    let mut header = Vec::new();
    push_u32(&mut header, 0);
    header.push(0xFF); // history None

    for version in [
        -1,
        FEditorObjectVersion::CultureInvariantTextSerializationKeyStability - 1,
    ] {
        let (value, pos) = parse_text_at(&header, ue4::VER_UE4_AUTOMATIC_VERSION, editor(version));
        assert!(value.unwrap()["text"].is_null(), "editor version {version}");
        assert_eq!(pos, header.len() as u64, "nothing follows below the gate");
    }

    let mut with_string = header.clone();
    push_i32(&mut with_string, 1);
    push_fstring(&mut with_string, "Invariant");
    let (value, pos) = parse_text_at(
        &with_string,
        ue4::VER_UE4_AUTOMATIC_VERSION,
        editor(FEditorObjectVersion::CultureInvariantTextSerializationKeyStability),
    );
    assert_eq!(value.unwrap()["text"], "Invariant");
    assert_eq!(pos, with_string.len() as u64);
}

#[test]
fn text_date_time_zone_and_currency_code_follow_their_versions() {
    let date = |with_zone: bool| {
        let mut v = Vec::new();
        push_u32(&mut v, 0);
        v.push(7); // AsDate
        push_i64(&mut v, 99);
        v.push(2);
        if with_zone {
            push_fstring(&mut v, "UTC");
        }
        push_fstring(&mut v, "en");
        v
    };
    for (version, with_zone) in [
        (ue4::VER_UE4_FTEXT_HISTORY_DATE_TIMEZONE - 1, false),
        (ue4::VER_UE4_FTEXT_HISTORY_DATE_TIMEZONE, true),
    ] {
        let bytes = date(with_zone);
        let (value, pos) = parse_text_at(&bytes, version, editor(-1));
        let value = value.unwrap();
        assert_eq!(pos, bytes.len() as u64, "{version}");
        assert_eq!(value["culture"], "en", "{version}");
        assert_eq!(value["time_zone"], if with_zone { "UTC" } else { "" });
    }

    let currency = |with_code: bool| {
        let mut v = Vec::new();
        push_u32(&mut v, 0);
        v.push(6); // AsCurrency
        if with_code {
            push_fstring(&mut v, "USD");
        }
        v.push(0); // source value type: Int
        push_i64(&mut v, 5);
        push_i32(&mut v, 0); // no format options
        push_fstring(&mut v, "en");
        v
    };
    for (version, with_code) in [
        (ue4::VER_UE4_ADDED_CURRENCY_CODE_TO_FTEXT - 1, false),
        (ue4::VER_UE4_ADDED_CURRENCY_CODE_TO_FTEXT, true),
    ] {
        let bytes = currency(with_code);
        let (value, pos) = parse_text_at(&bytes, version, editor(-1));
        let value = value.unwrap();
        assert_eq!(pos, bytes.len() as u64, "{version}");
        assert_eq!(value["culture"], "en", "{version}");
        assert_eq!(value["currency_code"].as_str().is_some(), with_code);
    }
}

#[test]
fn number_format_always_sign_follows_its_editor_version() {
    let number = |with_always_sign: bool| {
        let mut v = Vec::new();
        push_u32(&mut v, 0);
        v.push(4); // AsNumber
        v.push(0);
        push_i64(&mut v, 1);
        push_i32(&mut v, 1); // has options
        if with_always_sign {
            push_i32(&mut v, 1);
        }
        push_i32(&mut v, 1); // use grouping
        v.push(0); // rounding mode
        for digits in [1, 2, 3, 4] {
            push_i32(&mut v, digits);
        }
        push_fstring(&mut v, "");
        v
    };
    for (version, with_always_sign) in [
        (
            FEditorObjectVersion::AddedAlwaysSignNumberFormattingOption - 1,
            false,
        ),
        (
            FEditorObjectVersion::AddedAlwaysSignNumberFormattingOption,
            true,
        ),
    ] {
        let bytes = number(with_always_sign);
        let (value, pos) = parse_text_at(&bytes, ue4::VER_UE4_AUTOMATIC_VERSION, editor(version));
        let value = value.unwrap();
        assert_eq!(pos, bytes.len() as u64, "{version}");
        assert_eq!(value["format_options"]["use_grouping"], true);
        assert_eq!(value["format_options"]["maximum_fractional_digits"], 4);
    }
}

#[test]
fn format_argument_data_name_and_type_follow_their_versions() {
    // Old layout: the argument name is an FText and there is no type byte
    // (the value is always text).
    let mut old = Vec::new();
    push_u32(&mut old, 0);
    old.push(3); // ArgumentFormat
    base_text(&mut old, "{0}");
    push_i32(&mut old, 1);
    base_text(&mut old, "Count"); // ArgumentName as FText
    base_text(&mut old, "Value"); // text value
    let (value, pos) = parse_text_at(
        &old,
        ue4::VER_UE4_K2NODE_VAR_REFERENCEGUIDS - 1,
        editor(FEditorObjectVersion::TextFormatArgumentDataIsVariant - 1),
    );
    let value = value.unwrap();
    assert_eq!(pos, old.len() as u64);
    assert_eq!(value["arguments"][0]["name"], "Count");
    assert_eq!(value["arguments"][0]["value"]["text"], "Value");

    // New layout: FString name, type byte, typed value.
    let mut new = Vec::new();
    push_u32(&mut new, 0);
    new.push(3);
    base_text(&mut new, "{0}");
    push_i32(&mut new, 1);
    push_fstring(&mut new, "Count");
    new.push(2); // Float
    push_f32(&mut new, 1.5);
    let (value, pos) = parse_text_at(
        &new,
        ue4::VER_UE4_K2NODE_VAR_REFERENCEGUIDS,
        editor(FEditorObjectVersion::TextFormatArgumentDataIsVariant),
    );
    let value = value.unwrap();
    assert_eq!(pos, new.len() as u64);
    assert_eq!(value["arguments"][0]["name"], "Count");
    assert_eq!(value["arguments"][0]["value"].as_f64(), Some(1.5));
}

fn soft_path_at(bytes: &[u8], table: &NameMap, ue4: i32) -> (DecodedValue, u64) {
    let context = ctx(table, ue4, SerializationPolicy::default());
    let mut r = Reader::new(bytes);
    let value = parse_soft_object(&mut r, &context, bytes.len() as u64).unwrap();
    (value, r.pos())
}

#[test]
fn soft_object_path_below_the_soft_object_path_version_is_one_string() {
    let table = names(&["None", "/Game/A.A"]);
    let below = ue4::VER_UE4_ADDED_SOFT_OBJECT_PATH - 1;
    for (text, asset, sub) in [
        (
            "Texture2D'/Game/A.A:Sub.Part'",
            "/Game/A.A",
            Some("Sub.Part"),
        ),
        ("/Game/A.A", "/Game/A.A", None),
        ("/Game/Pkg", "/Game/Pkg", None),
        ("/Game/A.A:One:Two", "/Game/A.A", Some("One.Two")),
        ("None", "", None),
        ("", "", None),
        ("ShortName", "", None),
        ("/Game/A.", "", None),
        ("/Game/A..B", "", None),
    ] {
        let mut v = Vec::new();
        push_fstring(&mut v, text);
        let (value, pos) = soft_path_at(&v, &table, below);
        assert_eq!(pos, v.len() as u64, "{text}");
        assert_eq!(value["asset_path"].as_str(), Some(asset), "{text}");
        assert_eq!(value["sub_path"].as_str(), sub, "{text}");
    }

    // At the version the path is an FName followed by the sub path FString.
    let mut v = Vec::new();
    push_raw_name(&mut v, 1);
    push_fstring(&mut v, "Sub");
    let (value, pos) = soft_path_at(&v, &table, ue4::VER_UE4_ADDED_SOFT_OBJECT_PATH);
    assert_eq!(pos, v.len() as u64);
    assert_eq!(value["asset_path"], "/Game/A.A");
    assert_eq!(value["sub_path"], "Sub");
}

fn legacy_tag(
    v: &mut Vec<u8>,
    ue4: i32,
    name: i32,
    type_name: i32,
    size: i32,
    struct_name: Option<i32>,
    array_inner: Option<i32>,
) {
    push_raw_name(v, name);
    push_raw_name(v, type_name);
    push_i32(v, size);
    push_i32(v, 0); // array index
    if let Some(struct_name) = struct_name {
        push_raw_name(v, struct_name);
        if ue4 >= ue4::VER_UE4_STRUCT_GUID_IN_PROPERTY_TAG {
            push_guid(v, 0, 0, 0, 0);
        }
    }
    if let Some(inner) = array_inner {
        push_raw_name(v, inner);
    }
    if ue4 >= ue4::VER_UE4_PROPERTY_GUID_IN_PROPERTY_TAG {
        v.push(0); // HasPropertyGuid
    }
}

fn one_property(bytes: &[u8], table: &NameMap, ue4: i32) -> crate::property::PropertyEntry {
    let context = ctx(table, ue4, SerializationPolicy::default());
    let mut r = Reader::new(bytes);
    let mut entries = parse_properties(&mut r, &context, bytes.len() as u64);
    assert_eq!(entries.len(), 1);
    entries.remove(0)
}

#[test]
fn asset_object_property_and_string_asset_reference_decode_as_soft_paths() {
    let table = names(&[
        "Ref",                  // 0
        "AssetObjectProperty",  // 1
        "StructProperty",       // 2
        "StringAssetReference", // 3
        "None",                 // 4
    ]);
    let ue4 = ue4::VER_UE4_ADDED_SOFT_OBJECT_PATH - 1;
    let mut value = Vec::new();
    push_fstring(&mut value, "Texture2D'/Game/T.T'");

    let mut v = Vec::new();
    legacy_tag(&mut v, ue4, 0, 1, value.len() as i32, None, None);
    v.extend_from_slice(&value);
    push_raw_name(&mut v, 4);
    let entry = one_property(&v, &table, ue4);
    assert_eq!(entry.type_str, "AssetObjectProperty");
    assert_eq!(entry.value["asset_path"], "/Game/T.T");

    let mut v = Vec::new();
    legacy_tag(&mut v, ue4, 0, 2, value.len() as i32, Some(3), None);
    v.extend_from_slice(&value);
    push_raw_name(&mut v, 4);
    let entry = one_property(&v, &table, ue4);
    assert_eq!(entry.type_str, "StructProperty(StringAssetReference)");
    assert_eq!(entry.value["asset_path"], "/Game/T.T");
}

#[test]
fn multicast_delegate_property_decodes_its_invocation_list() {
    let table = names(&["Event", "MulticastDelegateProperty", "OnFire", "None"]);
    let ue4 = ue4::VER_UE4_AUTOMATIC_VERSION;
    let mut value = Vec::new();
    push_i32(&mut value, 1);
    push_i32(&mut value, 0); // object (null)
    push_raw_name(&mut value, 2);
    let mut v = Vec::new();
    legacy_tag(&mut v, ue4, 0, 1, value.len() as i32, None, None);
    v.extend_from_slice(&value);
    push_raw_name(&mut v, 3);
    let entry = one_property(&v, &table, ue4);
    assert_eq!(entry.value[0]["function"], "OnFire");
}

fn field_path_value(
    policy: SerializationPolicy,
    with_owner: bool,
    names_in_path: &[i32],
) -> DecodedValue {
    let table = names(&["Path", "FieldPathProperty", "None", "Alpha", "Beta"]);
    let ue4 = ue4::VER_UE4_AUTOMATIC_VERSION;
    let mut value = Vec::new();
    push_i32(&mut value, names_in_path.len() as i32);
    for &index in names_in_path {
        push_raw_name(&mut value, index);
    }
    if with_owner {
        push_i32(&mut value, 0);
    }
    let mut v = Vec::new();
    legacy_tag(&mut v, ue4, 0, 1, value.len() as i32, None, None);
    v.extend_from_slice(&value);
    push_raw_name(&mut v, 2);
    let context = ctx(&table, ue4, policy);
    let mut r = Reader::new(&v);
    let entries = parse_properties(&mut r, &context, v.len() as u64);
    assert_eq!(entries.len(), 1);
    entries[0].value.clone()
}

#[test]
fn field_path_owner_follows_either_custom_version() {
    let fortnite_at = SerializationPolicy {
        fortnite_main_version: FFortniteMainBranchObjectVersion::FFieldPathOwnerSerialization,
        ..Default::default()
    };
    let release_at = SerializationPolicy {
        release_object_version: FReleaseObjectVersion::FFieldPathOwnerSerialization,
        ..Default::default()
    };
    let below = SerializationPolicy {
        fortnite_main_version: FFortniteMainBranchObjectVersion::FFieldPathOwnerSerialization - 1,
        release_object_version: FReleaseObjectVersion::FFieldPathOwnerSerialization - 1,
        ..Default::default()
    };
    for policy in [fortnite_at, release_at] {
        assert!(policy.field_path_has_owner());
        let value = field_path_value(policy, true, &[3, 4]);
        assert_eq!(value["path"][1], "Beta");
        assert!(value.get("owner").is_some());
    }
    for policy in [below, SerializationPolicy::default()] {
        assert!(!policy.field_path_has_owner());
        let value = field_path_value(policy, false, &[3]);
        assert_eq!(value["path"][0], "Alpha");
        assert!(value.get("owner").is_none());
    }
    // A path of exactly one `None` is the empty path.
    let value = field_path_value(SerializationPolicy::default(), false, &[2]);
    assert_eq!(value["path"].as_array().map(|items| items.len()), Some(0));
}

fn pin_type_at(bytes: &[u8], vc: PinSerCtx) -> (anyhow::Result<crate::pin::PinType>, u64) {
    let table = names(&["None", "exec", "Member"]);
    let context = ctx(&table, vc.file_version_ue4, SerializationPolicy::default());
    let mut r = Reader::new(bytes);
    let pin_type = parse_pin_type(&mut r, &context, &vc);
    (pin_type, r.pos())
}

#[test]
fn pin_type_old_layout_uses_strings_bool_containers_and_the_asset_rename() {
    // FString names, bIsMap/bIsSet/bIsArray, no const flag below 456.
    let vc = PinSerCtx {
        file_version_ue4: ue4::VER_UE4_SERIALIZE_PINTYPE_CONST - 1,
        framework_version: FFrameworkObjectVersion::EdGraphPinContainerType - 1,
        blueprints_version: crate::version::FBlueprintsObjectVersion::AdvancedContainerSupport,
        ..PinSerCtx::default()
    };
    let mut v = Vec::new();
    push_fstring(&mut v, "asset");
    push_fstring(&mut v, "");
    push_i32(&mut v, 0); // sub category object
    push_i32(&mut v, 1); // bIsMap
    push_fstring(&mut v, "assetclass"); // terminal category
    push_fstring(&mut v, "");
    push_i32(&mut v, 0);
    push_i32(&mut v, 0); // terminal const
    push_i32(&mut v, 1); // terminal weak
    push_i32(&mut v, 0); // bIsSet
    push_i32(&mut v, 0); // bIsArray
    push_i32(&mut v, 1); // bIsReference
    push_i32(&mut v, 0); // bIsWeakPointer
    push_i32(&mut v, 0); // member parent
    push_raw_name(&mut v, 2); // member name
    push_guid(&mut v, 1, 2, 3, 4);
    let (pin_type, pos) = pin_type_at(&v, vc);
    let pin_type = pin_type.unwrap();
    assert_eq!(pos, v.len() as u64);
    assert_eq!(pin_type.category, "softobject");
    assert_eq!(pin_type.container_type, crate::pin::CONTAINER_TYPE_MAP);
    let value = pin_type.value_type.unwrap();
    assert_eq!(value.category, "softclass");
    assert!(value.is_weak_pointer);
    assert!(pin_type.is_reference);
    assert!(!pin_type.is_const);
    assert_eq!(pin_type.member_name, "Member");

    // Without the Blueprint container version only bIsArray precedes the flags,
    // and below the member-reference version there is no member reference.
    let vc = PinSerCtx {
        file_version_ue4: ue4::VER_UE4_MEMBERREFERENCE_IN_PINTYPE - 1,
        framework_version: FFrameworkObjectVersion::EdGraphPinContainerType - 1,
        blueprints_version: -1,
        ..PinSerCtx::default()
    };
    let mut v = Vec::new();
    push_fstring(&mut v, "int");
    push_fstring(&mut v, "");
    push_i32(&mut v, 0);
    push_i32(&mut v, 1); // bIsArray
    push_i32(&mut v, 0);
    push_i32(&mut v, 0);
    let (pin_type, pos) = pin_type_at(&v, vc);
    let pin_type = pin_type.unwrap();
    assert_eq!(pos, v.len() as u64);
    assert_eq!(pin_type.container_type, crate::pin::CONTAINER_TYPE_ARRAY);
    assert_eq!(pin_type.member_parent, 0);
    assert_eq!(pin_type.category, "int");
}

#[test]
fn pin_type_gates_sit_on_both_sides_of_their_thresholds() {
    let body = |ue4: i32, framework: i32| {
        let mut v = Vec::new();
        if framework >= FFrameworkObjectVersion::PinsStoreFName {
            push_raw_name(&mut v, 1);
            push_raw_name(&mut v, 0);
        } else {
            push_fstring(&mut v, "exec");
            push_fstring(&mut v, "");
        }
        push_i32(&mut v, 0);
        if framework >= FFrameworkObjectVersion::EdGraphPinContainerType {
            v.push(0);
        } else {
            push_i32(&mut v, 0);
        }
        push_i32(&mut v, 0);
        push_i32(&mut v, 0);
        if ue4 >= ue4::VER_UE4_MEMBERREFERENCE_IN_PINTYPE {
            push_i32(&mut v, 0);
            push_raw_name(&mut v, 0);
            push_guid(&mut v, 0, 0, 0, 0);
        }
        if ue4 >= ue4::VER_UE4_SERIALIZE_PINTYPE_CONST {
            push_i32(&mut v, 1);
        }
        v
    };
    for (ue4, framework) in [
        (
            ue4::VER_UE4_MEMBERREFERENCE_IN_PINTYPE,
            FFrameworkObjectVersion::PinsStoreFName - 1,
        ),
        (
            ue4::VER_UE4_SERIALIZE_PINTYPE_CONST - 1,
            FFrameworkObjectVersion::PinsStoreFName,
        ),
        (
            ue4::VER_UE4_SERIALIZE_PINTYPE_CONST,
            FFrameworkObjectVersion::PinsStoreFName,
        ),
        (
            ue4::VER_UE4_AUTOMATIC_VERSION,
            FFrameworkObjectVersion::EdGraphPinContainerType,
        ),
    ] {
        let vc = PinSerCtx {
            file_version_ue4: ue4,
            framework_version: framework,
            blueprints_version: -1,
            ..PinSerCtx::default()
        };
        let bytes = body(ue4, framework);
        let (pin_type, pos) = pin_type_at(&bytes, vc);
        let pin_type = pin_type.unwrap_or_else(|error| panic!("{ue4}/{framework}: {error}"));
        assert_eq!(pos, bytes.len() as u64, "{ue4}/{framework}");
        assert_eq!(pin_type.category, "exec", "{ue4}/{framework}");
        assert_eq!(
            pin_type.is_const,
            ue4 >= ue4::VER_UE4_SERIALIZE_PINTYPE_CONST
        );
    }
}

#[test]
fn pin_type_struct_below_its_serialization_version_is_tagged() {
    let table = names(&[
        "Type",
        "StructProperty",
        "EdGraphPinType",
        "Value",
        "IntProperty",
        "None",
    ]);
    let ue4 = ue4::VER_UE4_EDGRAPHPINTYPE_SERIALIZATION - 1;
    let mut inner = Vec::new();
    legacy_tag(&mut inner, ue4, 3, 4, 4, None, None);
    push_i32(&mut inner, 9);
    push_raw_name(&mut inner, 5);
    let mut v = Vec::new();
    legacy_tag(&mut v, ue4, 0, 1, inner.len() as i32, Some(2), None);
    v.extend_from_slice(&inner);
    push_raw_name(&mut v, 5);
    let entry = one_property(&v, &table, ue4);
    assert_eq!(entry.value["@struct"], "EdGraphPinType");
    assert_eq!(entry.value["properties"][0]["value"].as_i64(), Some(9));
}

fn struct_value(
    struct_name: &str,
    ue4: i32,
    payload: &[u8],
    policy: SerializationPolicy,
) -> DecodedValue {
    let table = names(&[
        "Prop",
        "StructProperty",
        struct_name,
        "Value",
        "IntProperty",
        "None",
    ]);
    let mut v = Vec::new();
    legacy_tag(&mut v, ue4, 0, 1, payload.len() as i32, Some(2), None);
    v.extend_from_slice(payload);
    push_raw_name(&mut v, 5);
    let context = ctx(&table, ue4, policy);
    let mut r = Reader::new(&v);
    let entries = parse_properties(&mut r, &context, v.len() as u64);
    assert_eq!(entries.len(), 1, "{struct_name}");
    entries[0].value.clone()
}

fn tagged_int_block(ue4: i32) -> Vec<u8> {
    let mut v = Vec::new();
    // names: 3 = "Value", 4 = "IntProperty", 5 = "None" in `struct_value`'s table.
    legacy_tag(&mut v, ue4, 3, 4, 4, None, None);
    push_i32(&mut v, 7);
    push_raw_name(&mut v, 5);
    v
}

#[test]
fn rich_curve_key_is_tagged_below_its_serialize_version() {
    let native = {
        let mut v = vec![1u8, 2, 3];
        for value in [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0] {
            push_f32(&mut v, value);
        }
        v
    };
    let ue4 = ue4::VER_UE4_SERIALIZE_RICH_CURVE_KEY;
    let value = struct_value("RichCurveKey", ue4, &native, SerializationPolicy::default());
    assert_eq!(value["interp_mode"], 1);
    assert_eq!(value["leave_tangent_weight"].as_f64(), Some(6.0));

    let ue4 = ue4::VER_UE4_SERIALIZE_RICH_CURVE_KEY - 1;
    let value = struct_value(
        "RichCurveKey",
        ue4,
        &tagged_int_block(ue4),
        SerializationPolicy::default(),
    );
    assert_eq!(value["@struct"], "RichCurveKey");
    assert_eq!(value["properties"][0]["value"].as_i64(), Some(7));
}

#[test]
fn ue4_structs_outside_the_immutable_set_are_tagged() {
    let ue4 = ue4::VER_UE4_AUTOMATIC_VERSION;
    for name in ["IntRect", "Sphere", "IntVector4"] {
        let value = struct_value(
            name,
            ue4,
            &tagged_int_block(ue4),
            SerializationPolicy::default(),
        );
        assert_eq!(value["@struct"], name);
    }
    // An immutable core struct stays binary.
    let mut v = Vec::new();
    push_i32(&mut v, 3);
    push_i32(&mut v, 4);
    let value = struct_value("IntPoint", ue4, &v, SerializationPolicy::default());
    assert_eq!(value["x"], 3);
}

#[test]
fn float_channel_is_tagged_until_a_sequencer_or_fortnite_version_serializes_it() {
    let ue4 = ue4::VER_UE4_AUTOMATIC_VERSION;
    let native = {
        let mut v = vec![0u8, 0];
        push_i32(&mut v, 4);
        push_i32(&mut v, 0);
        push_i32(&mut v, 28);
        push_i32(&mut v, 0);
        push_f32(&mut v, 0.0);
        push_i32(&mut v, 0);
        push_i32(&mut v, 24000);
        push_i32(&mut v, 1);
        v
    };
    let below = SerializationPolicy {
        sequencer_version: FSequencerObjectVersion::SerializeFloatChannelCompletely - 1,
        ..Default::default()
    };
    let value = struct_value("MovieSceneFloatChannel", ue4, &tagged_int_block(ue4), below);
    assert_eq!(value["@struct"], "MovieSceneFloatChannel");

    let at = SerializationPolicy {
        sequencer_version: FSequencerObjectVersion::SerializeFloatChannelCompletely,
        ..Default::default()
    };
    let value = struct_value("MovieSceneFloatChannel", ue4, &native, at);
    assert_eq!(value["tick_resolution"]["numerator"], 24000);
}

fn container_property(
    type_name: &str,
    property: &str,
    ue4: i32,
    struct_owner: Option<&str>,
    value: &[u8],
    array_inner: Option<i32>,
) -> (Vec<crate::property::PropertyEntry>, u64, u64) {
    let table = names(&[
        property,
        type_name,
        "NameProperty",
        "StructProperty",
        "None",
    ]);
    let mut v = Vec::new();
    legacy_tag(&mut v, ue4, 0, 1, value.len() as i32, None, array_inner);
    v.extend_from_slice(value);
    push_raw_name(&mut v, 4);
    let context = ctx(&table, ue4, SerializationPolicy::default());
    let mut r = Reader::new(&v);
    let end = v.len() as u64;
    let entries = match struct_owner {
        Some(owner) => parse_struct_properties_report(&mut r, &context, end, "/p", owner).entries,
        None => parse_object_properties(&mut r, &context, end),
    };
    (entries, r.pos(), end)
}

#[test]
fn a_set_or_map_tag_without_inner_types_takes_them_from_the_declaration() {
    // Below VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT the tag names no key or value type.
    let ue4 = ue4::VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT - 1;
    let mut value = Vec::new();
    push_i32(&mut value, 0); // removed keys
    push_i32(&mut value, 1);
    push_raw_name(&mut value, 2); // key: an FName
    push_guid(&mut value, 1, 2, 3, 4); // value: an FGuid
    let (entries, pos, end) =
        container_property("MapProperty", "PropertyGuids", ue4, None, &value, None);
    assert_eq!(pos, end);
    assert_eq!(entries[0].value[0]["key"], "NameProperty");
    assert!(entries[0].value[0]["value"].is_string());

    // A property the table does not declare cannot be decoded.
    let (entries, _, _) = container_property("MapProperty", "Unknown", ue4, None, &value, None);
    assert!(entries[0].value.is_opaque());

    // From the support version the tag names the types itself.
    let ue4 = ue4::VER_UE4_PROPERTY_TAG_SET_MAP_SUPPORT;
    let table = names(&[
        "PropertyGuids",
        "MapProperty",
        "NameProperty",
        "StructProperty",
        "None",
    ]);
    let mut v = Vec::new();
    push_raw_name(&mut v, 0);
    push_raw_name(&mut v, 1);
    push_i32(&mut v, value.len() as i32);
    push_i32(&mut v, 0);
    push_raw_name(&mut v, 2);
    push_raw_name(&mut v, 3);
    v.push(0);
    v.extend_from_slice(&value);
    push_raw_name(&mut v, 4);
    let context = ctx(&table, ue4, SerializationPolicy::default());
    let mut r = Reader::new(&v);
    let entries = parse_properties(&mut r, &context, v.len() as u64);
    // The value struct is still named by the declaration.
    assert!(!entries[0].value.is_opaque(), "{:?}", entries[0].value);
}

#[test]
fn a_struct_array_without_an_inner_tag_takes_its_element_struct_from_the_declaration() {
    let ue4 = ue4::VER_UE4_INNER_ARRAY_TAG_INFO - 1;
    let mut guids = Vec::new();
    push_i32(&mut guids, 2);
    push_guid(&mut guids, 1, 0, 0, 0);
    push_guid(&mut guids, 2, 0, 0, 0);
    let (entries, pos, end) = container_property(
        "ArrayProperty",
        "ReferencedTextureGuids",
        ue4,
        None,
        &guids,
        Some(3),
    );
    assert_eq!(pos, end);
    assert_eq!(
        entries[0].value.as_array().map(|items| items.len()),
        Some(2)
    );

    // `VertexData` is declared on FKConvexElem only.
    let mut vertices = Vec::new();
    push_i32(&mut vertices, 1);
    for value in [1.0f32, 2.0, 3.0] {
        push_f32(&mut vertices, value);
    }
    let (entries, pos, end) = container_property(
        "ArrayProperty",
        "VertexData",
        ue4,
        Some("KConvexElem"),
        &vertices,
        Some(3),
    );
    assert_eq!(pos, end);
    assert_eq!(entries[0].value[0]["z"].as_f64(), Some(3.0));
    let (entries, _, _) = container_property(
        "ArrayProperty",
        "VertexData",
        ue4,
        Some("SomethingElse"),
        &vertices,
        Some(3),
    );
    let opaque = entries[0]
        .value
        .as_opaque()
        .expect("unnamed element struct");
    assert_eq!(opaque.reason, OpaqueReason::MissingInnerStructName);

    // The inner tag is written from VER_UE4_INNER_ARRAY_TAG_INFO, so the
    // declaration is not consulted there.
    assert!(ue4::VER_UE4_INNER_ARRAY_TAG_INFO > ue4);
}

#[test]
fn an_undeclared_pre_500_struct_array_is_read_as_tagged_elements() {
    let ue4 = ue4::VER_UE4_INNER_ARRAY_TAG_INFO - 1;
    let mut elements = Vec::new();
    push_i32(&mut elements, 2);
    for _ in 0..2 {
        legacy_tag(&mut elements, ue4, 0, 2, 8, None, None);
        push_raw_name(&mut elements, 0);
        push_raw_name(&mut elements, 4); // None
    }
    let (entries, pos, end) =
        container_property("ArrayProperty", "Undeclared", ue4, None, &elements, Some(3));
    assert_eq!(pos, end);
    let items = entries[0].value.as_array().expect("decoded array");
    assert_eq!(items.len(), 2);
    assert_eq!(items[1]["properties"][0]["value"], "Undeclared");

    // Binary FVector elements are not a tagged block, so the strict read fails and
    // the value stays opaque with the missing-struct-name code.
    let mut vectors = Vec::new();
    push_i32(&mut vectors, 1);
    for value in [1.0f32, 2.0, 3.0] {
        push_f32(&mut vectors, value);
    }
    let (entries, _, _) =
        container_property("ArrayProperty", "Undeclared", ue4, None, &vectors, Some(3));
    let opaque = entries[0].value.as_opaque().expect("binary elements");
    assert_eq!(opaque.reason, OpaqueReason::MissingInnerStructName);
}
