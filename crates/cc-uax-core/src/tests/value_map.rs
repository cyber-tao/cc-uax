use crate::model::{DecodedValue, ValueMap};
use serde_json_crate as serde_json;
use std::collections::BTreeMap;

const KEYS: [&str; 8] = ["name", "@struct", "Zeta", "alpha", "b2", "B2", "10", "9"];

fn filled(order: &[&'static str]) -> ValueMap {
    order
        .iter()
        .enumerate()
        .map(|(index, key)| (*key, DecodedValue::Integer(index as i64)))
        .collect()
}

#[test]
fn iteration_is_key_ordered_whatever_the_insertion_order() {
    let reversed: Vec<&str> = KEYS.iter().rev().copied().collect();
    let mut expected: Vec<&str> = KEYS.to_vec();
    expected.sort_unstable();

    for order in [KEYS.to_vec(), reversed] {
        let map = filled(&order);
        assert_eq!(map.keys().collect::<Vec<_>>(), expected);
        assert_eq!(map.iter().map(|(key, _)| key).collect::<Vec<_>>(), expected);
        assert_eq!(map.len(), KEYS.len());
    }
}

#[test]
fn inserting_an_existing_key_replaces_the_value_and_returns_the_old_one() {
    let mut map = filled(&["a", "b", "c"]);

    let old = map.insert("b", DecodedValue::Bool(true));

    assert_eq!(old, Some(DecodedValue::Integer(1)));
    assert_eq!(map.get("b"), Some(&DecodedValue::Bool(true)));
    assert_eq!(map.keys().collect::<Vec<_>>(), ["a", "b", "c"]);
    assert_eq!(map.insert(String::from("d"), DecodedValue::Null), None);
}

#[test]
fn lookup_and_removal_use_the_key() {
    let mut map = filled(&["a", "b"]);

    assert!(map.contains_key("a"));
    assert!(!map.contains_key("z"));
    *map.get_mut("a").unwrap() = DecodedValue::Null;
    assert_eq!(map.get("a"), Some(&DecodedValue::Null));
    assert_eq!(map.remove("a"), Some(DecodedValue::Null));
    assert_eq!(map.remove("a"), None);
    assert!(!map.is_empty());
    map.values_mut()
        .for_each(|value| *value = DecodedValue::Bool(false));
    assert_eq!(
        map.values().collect::<Vec<_>>(),
        [&DecodedValue::Bool(false)]
    );
}

#[test]
fn json_output_matches_a_btree_map() {
    let map = filled(&KEYS);
    let btree: BTreeMap<String, DecodedValue> = KEYS
        .iter()
        .enumerate()
        .map(|(index, key)| (key.to_string(), DecodedValue::Integer(index as i64)))
        .collect();

    assert_eq!(
        serde_json_crate::to_string(&map).unwrap(),
        serde_json_crate::to_string(&btree).unwrap()
    );
}

#[test]
fn deserialize_then_serialize_round_trips() {
    let text = r#"{"b":1,"@struct":"S","a":{"z":[1,2],"y":null},"b":2}"#;

    let map: ValueMap = serde_json_crate::from_str(text).unwrap();

    assert_eq!(map.get("b"), Some(&DecodedValue::Integer(2)));
    assert_eq!(
        serde_json_crate::to_string(&map).unwrap(),
        r#"{"@struct":"S","a":{"y":null,"z":[1,2]},"b":2}"#
    );
}

#[test]
fn non_finite_floats_round_trip_through_an_explicit_marker() {
    for (value, marker) in [
        (f64::NAN, "nan"),
        (f64::INFINITY, "inf"),
        (f64::NEG_INFINITY, "-inf"),
    ] {
        let json = serde_json::to_value(DecodedValue::Float(value)).unwrap();
        assert_eq!(json, serde_json::json!({ "@float": marker }));
        match serde_json::from_value::<DecodedValue>(json).unwrap() {
            DecodedValue::Float(restored) => {
                assert_eq!(restored.is_nan(), value.is_nan());
                if !value.is_nan() {
                    assert_eq!(restored, value);
                }
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn finite_floats_stay_plain_numbers_and_lookalike_objects_stay_objects() {
    assert_eq!(
        serde_json::to_string(&DecodedValue::Float(1.5)).unwrap(),
        "1.5"
    );
    assert_eq!(
        serde_json::to_string(&DecodedValue::Float(-0.0)).unwrap(),
        "-0.0"
    );
    let negative_zero: DecodedValue = serde_json::from_str("-0.0").unwrap();
    assert!(
        matches!(negative_zero, DecodedValue::Float(value) if value.to_bits() == (-0.0f64).to_bits())
    );
    for text in [r#"{"@float":"nan","x":1}"#, r#"{"@float":"bogus"}"#] {
        let value: DecodedValue = serde_json::from_str(text).unwrap();
        assert!(matches!(value, DecodedValue::Object(_)), "{text}");
    }
}
