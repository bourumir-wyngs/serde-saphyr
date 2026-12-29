#![cfg(all(feature = "serialize", feature = "deserialize"))]
use serde_json::Value;

#[test]
fn infer_numbers_and_bools_into_json_value() {
    // unquoted numbers become JSON numbers
    let v: Value = serde_saphyr::from_str("30").expect("parse 30");
    assert!(v.is_number());
    assert_eq!(v, Value::from(30));

    // floats become numbers
    let v: Value = serde_saphyr::from_str("1.5").expect("parse float");
    assert!(v.is_number());

    // YAML 1.1 booleans
    let v: Value = serde_saphyr::from_str("Yes").expect("parse yes");
    assert_eq!(v, Value::Bool(true));
    let v: Value = serde_saphyr::from_str("off").expect("parse off");
    assert_eq!(v, Value::Bool(false));
}

#[test]
fn quoted_scalars_remain_strings_in_json_value() {
    let v: Value = serde_saphyr::from_str("\"30\"").expect("parse quoted 30");
    assert_eq!(v, Value::String("30".to_owned()));

    let v: Value = serde_saphyr::from_str("\"null\"").expect("parse quoted null");
    assert_eq!(v, Value::String("null".to_owned()));
}

#[test]
fn nullish_literals_remain_strings_in_json_value() {
    let v: Value = serde_saphyr::from_str("~").expect("parse ~");
    assert_eq!(v, Value::Null);

    let v: Value = serde_saphyr::from_str("null").expect("parse null");
    assert_eq!(v, Value::Null);
}

#[test]
fn binary_decodes_to_string_when_valid_utf8() {
    let v: Value = serde_saphyr::from_str("!!binary aGVsbG8=").expect("parse !!binary hello");
    assert_eq!(v, Value::String("hello".to_owned()));
}

#[test]
fn tagged_null_yields_json_null() {
    let v: Value = serde_saphyr::from_str("!!null").expect("parse !!null");
    assert!(v.is_null(), "expected JSON null, got: {:?}", v);
}

#[test]
fn implicit_numbers_and_plain_text_keep_their_types() {
    let yaml = "[brand_replacement, π, _1, .5, +11, -2, 0xB, 1e2]";
    let values: Value = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(
        values,
        serde_json::json!(["brand_replacement", "π", "_1", 0.5, 11, -2, 11, 100.0])
    );
}

#[cfg(feature = "robotics")]
#[test]
fn implicit_robotics_expressions_can_start_with_a_name_or_parenthesis() {
    let yaml = "[pi, (2+3)]";
    let opts = serde_saphyr::options! { angle_conversions: true };
    let values: Value = serde_saphyr::from_str_with_options(yaml, opts).unwrap();
    assert_eq!(values, serde_json::json!([std::f64::consts::PI, 5.0]));
}
