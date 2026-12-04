#![cfg(all(feature = "serialize", feature = "deserialize"))]
//! Tests that custom deserializer errors include YAML location information.

use serde::{Deserialize, de::Error};

/// A type whose deserialization always fails with a custom error.
#[derive(Debug)]
struct AlwaysFails;

impl<'de> Deserialize<'de> for AlwaysFails {
    fn deserialize<D>(_: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Err(Error::custom("oh noes"))
    }
}

#[derive(Debug, Deserialize)]
struct Outer {
    #[allow(dead_code)]
    value: AlwaysFails,
}

#[derive(Debug, Deserialize)]
struct OuterSeq {
    #[allow(dead_code)]
    items: Vec<AlwaysFails>,
}

#[track_caller]
fn assert_custom_message(err: &serde_saphyr::Error, expected: &str) {
    match err.without_snippet() {
        serde_saphyr::Error::Message { msg, .. } => assert_eq!(msg, expected),
        serde_saphyr::Error::AliasError { error, .. } => assert_eq!(error.to_string(), expected),
        other => panic!("expected custom message error, got {other:?}"),
    }
}

/// Custom deserializer errors in struct fields should include YAML location.
#[test]
fn custom_deserializer_error_in_struct_field_has_location() {
    let yaml = r#"
value: "doesn't matter"
"#;
    let err = serde_saphyr::from_str::<Outer>(yaml).unwrap_err();

    let location = err.location().expect("error should have location");
    assert_eq!(location.line(), 2, "error should point to line 2");
    // Column points to the start of the value (column 1 is the key start)
    assert!(location.column() >= 1, "error should have a valid column");

    assert_custom_message(&err, "oh noes");
}

/// Custom deserializer errors in sequence elements should include YAML location.
#[test]
fn custom_deserializer_error_in_seq_element_has_location() {
    let yaml = r#"
items:
  - first
  - second
"#;
    let err = serde_saphyr::from_str::<OuterSeq>(yaml).unwrap_err();

    let location = err.location().expect("error should have location");
    // The error should point to the first sequence element
    assert_eq!(
        location.line(),
        3,
        "error should point to line 3 (first element)"
    );

    assert_custom_message(&err, "oh noes");
}

/// Custom deserializer errors on aliased values should report both locations.
#[test]
fn custom_deserializer_error_on_alias_has_both_locations() {
    let yaml = r#"
anchor: &a "will fail"
value: *a
"#;
    let err = serde_saphyr::from_str::<Outer>(yaml).unwrap_err();

    // The error should have location information
    let location = err.location().expect("error should have location");
    // Primary location should be the alias use-site (line 3)
    assert_eq!(
        location.line(),
        3,
        "primary location should point to alias use-site (line 3)"
    );

    // Check that we have both locations via the locations() method
    let locations = err.locations().expect("error should have locations");

    // Reference location is where the alias is used (*a on line 3)
    assert_eq!(
        locations.reference_location.line(),
        3,
        "reference location should be line 3"
    );

    // The definition location points to the quoted scalar on line 2.
    assert_eq!(
        locations.defined_location.line(),
        2,
        "defined location should be line 2"
    );

    assert_custom_message(&err, "oh noes");

    let rendered = err.to_string();
    let mut lines = rendered.lines();
    for (row, token, label) in [
        ("2 | ", "\"will fail\"", "^ defined here"),
        ("3 | ", "*a", "^ the value is used here"),
    ] {
        let source = lines
            .find(|line| line.starts_with(row))
            .expect("source row");
        let marker = lines.next().expect("marker row");
        let column = source.find(token).expect("source token");
        assert_eq!(marker.find(label), Some(column), "{rendered}");
    }
}

/// Custom deserializer errors in newtype enum variants should include YAML location.
#[test]
fn custom_deserializer_error_in_newtype_variant_has_location() {
    #[derive(Debug, Deserialize)]
    enum MyEnum {
        Wrapper(AlwaysFails),
    }

    let yaml = r#"
Wrapper: "will fail"
"#;
    let err = serde_saphyr::from_str::<MyEnum>(yaml).unwrap_err();

    let location = err.location().expect("error should have location");
    // The error should point to the value (line 2)
    assert_eq!(location.line(), 2, "error should point to line 2");

    assert_custom_message(&err, "oh noes");
}

/// A key type whose deserialization always fails with a custom error.
#[derive(Debug, PartialEq, Eq, Hash)]
struct AlwaysFailsKey;

impl<'de> Deserialize<'de> for AlwaysFailsKey {
    fn deserialize<D>(_: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Err(Error::custom("key error"))
    }
}

/// Custom deserializer errors in map keys should include YAML location.
#[test]
fn custom_deserializer_error_in_map_key_has_location() {
    use std::collections::HashMap;

    let yaml = r#"
"key1": value1
"key2": value2
"#;
    // Try to deserialize into a map with AlwaysFailsKey as key type
    let err = serde_saphyr::from_str::<HashMap<AlwaysFailsKey, String>>(yaml).unwrap_err();

    let location = err.location().expect("error should have location");
    // The error should point to the first key (line 2)
    assert_eq!(location.line(), 2, "error should point to line 2");

    assert_custom_message(&err, "key error");
}
