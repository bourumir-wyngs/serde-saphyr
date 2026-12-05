#![cfg(feature = "deserialize")]

use rstest::rstest;
use serde::{Deserialize, de::DeserializeOwned};
use serde_saphyr::DuplicateKeyPolicy;
use std::{collections::BTreeMap, fmt::Debug};

#[derive(Debug, Deserialize, PartialEq)]
struct Field<T> {
    items: T,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Defaulted {
    #[serde(default)]
    items: Vec<String>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct EmptyTuple();

fn assert_rejected_by_single_document_apis<T: DeserializeOwned + Debug>(yaml: &str) {
    for (api, result) in [
        ("from_str", serde_saphyr::from_str::<T>(yaml)),
        ("from_slice", serde_saphyr::from_slice::<T>(yaml.as_bytes())),
        (
            "from_reader",
            serde_saphyr::from_reader::<_, T>(yaml.as_bytes()),
        ),
    ] {
        assert!(
            result.is_err(),
            "{api} accepted {yaml:?} as {}: {result:?}",
            std::any::type_name::<T>()
        );
    }
}

#[rstest]
#[case::null("null")]
#[case::title_case("Null")]
#[case::uppercase("NULL")]
#[case::tilde("~")]
#[case::empty("---\n")]
#[case::tagged_empty("!!null")]
#[case::tagged_null("!!null null")]
#[case::tagged_tilde("!!null ~")]
fn null_is_not_an_empty_collection(#[case] yaml: &str) {
    assert_rejected_by_single_document_apis::<Vec<String>>(yaml);
    assert_rejected_by_single_document_apis::<[String; 0]>(yaml);
    assert_rejected_by_single_document_apis::<EmptyTuple>(yaml);
    assert_rejected_by_single_document_apis::<BTreeMap<String, String>>(yaml);
    assert_rejected_by_single_document_apis::<Defaulted>(yaml);

    // Null remains valid for optional and unit targets.
    assert_eq!(
        serde_saphyr::from_str::<Option<Vec<String>>>(yaml).unwrap(),
        None
    );
    assert_eq!(
        serde_saphyr::from_str::<Option<BTreeMap<String, String>>>(yaml).unwrap(),
        None
    );
    serde_saphyr::from_str::<()>(yaml).unwrap();
}

#[rstest]
#[case::null("items: null\n")]
#[case::omitted_value("items:\n")]
#[case::tilde("items: ~\n")]
fn default_only_applies_to_missing_fields(#[case] yaml: &str) {
    assert_rejected_by_single_document_apis::<Defaulted>(yaml);
    assert_rejected_by_single_document_apis::<Field<Vec<String>>>(yaml);
    assert_eq!(
        serde_saphyr::from_str::<Field<Option<Vec<String>>>>(yaml)
            .unwrap()
            .items,
        None
    );
}

#[test]
fn missing_fields_keep_serde_default_and_option_semantics() {
    assert!(serde_saphyr::from_str::<Field<Vec<String>>>("{}").is_err());
    assert!(
        serde_saphyr::from_str::<Defaulted>("{}")
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        serde_saphyr::from_str::<Field<Option<Vec<String>>>>("{}")
            .unwrap()
            .items,
        None
    );
}

#[test]
fn explicit_empty_collections_remain_valid() {
    assert!(
        serde_saphyr::from_str::<Vec<String>>("[]")
            .unwrap()
            .is_empty()
    );
    assert!(
        serde_saphyr::from_str::<[String; 0]>("[]")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        serde_saphyr::from_str::<EmptyTuple>("[]").unwrap(),
        EmptyTuple()
    );
    assert!(
        serde_saphyr::from_str::<BTreeMap<String, String>>("{}")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        serde_saphyr::from_str::<Defaulted>("items: []\n").unwrap(),
        Defaulted { items: Vec::new() }
    );
    assert_eq!(
        serde_saphyr::from_str::<Field<Option<Vec<String>>>>("items: []\n")
            .unwrap()
            .items,
        Some(Vec::new())
    );
}

#[rstest]
#[case::alias("anchor: &empty null\nitems: *empty\n", DuplicateKeyPolicy::Error)]
#[case::empty_alias("anchor: &empty\nitems: *empty\n", DuplicateKeyPolicy::Error)]
#[case::last_wins("items: [first]\nitems: null\n", DuplicateKeyPolicy::LastWins)]
#[case::last_wins_empty("items: [first]\nitems:\n", DuplicateKeyPolicy::LastWins)]
fn replayed_null_is_not_an_empty_collection(
    #[case] yaml: &str,
    #[case] policy: DuplicateKeyPolicy,
) {
    let options = serde_saphyr::options! { duplicate_keys: policy };
    assert!(
        serde_saphyr::from_str_with_options::<Field<Vec<String>>>(yaml, options.clone()).is_err()
    );
    assert!(
        serde_saphyr::from_str_with_options::<Field<BTreeMap<String, String>>>(
            yaml,
            options.clone()
        )
        .is_err()
    );
    assert!(
        serde_saphyr::from_str_with_options::<Field<Defaulted>>(yaml, options.clone()).is_err()
    );
    assert_eq!(
        serde_saphyr::from_str_with_options::<Field<Option<Vec<String>>>>(yaml, options)
            .unwrap()
            .items,
        None
    );
}

fn null_as_string() -> serde_saphyr::Options {
    serde_saphyr::options! { null_as_string: true }
}

fn assert_omitted_collection<T: DeserializeOwned + Debug + PartialEq>(expected: T) {
    let root = serde_saphyr::from_str_with_options::<T>("---", null_as_string()).unwrap();
    assert_eq!(root, expected);
    let field =
        serde_saphyr::from_reader_with_options::<_, Field<T>>(&b"items:\n"[..], null_as_string())
            .unwrap();
    assert_eq!(field.items, expected);
}

#[test]
fn null_as_string_accepts_omitted_nodes_as_empty_collections() {
    assert_omitted_collection(Vec::<String>::new());
    assert_omitted_collection(BTreeMap::<String, String>::new());
    assert_omitted_collection::<[String; 0]>([]);
    assert_omitted_collection(EmptyTuple());
    assert_omitted_collection(Defaulted { items: Vec::new() });
    assert_omitted_collection(Field::<Option<u32>> { items: None });

    let optional: Option<Vec<String>> =
        serde_saphyr::from_str_with_options("---", null_as_string()).unwrap();
    assert_eq!(optional, None);
    let untyped: serde_json::Value =
        serde_saphyr::from_str_with_options("items:", null_as_string()).unwrap();
    assert_eq!(untyped, serde_json::json!({ "items": null }));
}

#[test]
fn omitted_collection_still_reports_required_fields_and_tuple_lengths() {
    let error =
        serde_saphyr::from_str_with_options::<Field<u32>>("---", null_as_string()).unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        serde_saphyr::Error::SerdeMissingField { field: "items", .. }
    ));
    let error =
        serde_saphyr::from_str_with_options::<Field<(u32, u32)>>("items:", null_as_string())
            .unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        serde_saphyr::Error::SerdeInvalidLength { len: 0, .. }
    ));
}

#[rstest]
#[case::tilde("~")]
#[case::null("null")]
#[case::title_case("Null")]
#[case::uppercase("NULL")]
#[case::explicit_null("!!null")]
#[case::explicit_string("!!str")]
#[case::quoted_empty("''")]
#[case::empty_block("|\n")]
fn null_as_string_keeps_written_scalars_out_of_collections(#[case] scalar: &str) {
    let yaml = format!("items: {scalar}\n");
    assert!(
        serde_saphyr::from_str_with_options::<Field<Vec<String>>>(&yaml, null_as_string()).is_err()
    );
    assert!(
        serde_saphyr::from_str_with_options::<Field<BTreeMap<String, u32>>>(
            &yaml,
            null_as_string()
        )
        .is_err()
    );
}

#[rstest]
#[case::alias("source: &empty\nitems: *empty\n")]
#[case::last_wins("items: [first]\nitems:\n")]
fn replay_preserves_omitted_collection_values(#[case] yaml: &str) {
    let options = serde_saphyr::options! {
        null_as_string: true,
        duplicate_keys: DuplicateKeyPolicy::LastWins,
    };
    let field: Field<Vec<String>> =
        serde_saphyr::from_slice_with_options(yaml.as_bytes(), options).unwrap();
    assert!(field.items.is_empty());
}
