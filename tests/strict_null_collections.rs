#![cfg(feature = "deserialize")]

use rstest::rstest;
use serde::{Deserialize, de::DeserializeOwned};
use serde_saphyr::{DuplicateKeyPolicy, Error, from_str_with_options, options};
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

#[test]
fn empty_into_collection_accepts_empty_documents_and_omitted_values() {
    #[track_caller]
    fn check<T: DeserializeOwned + PartialEq + Debug>(expected: T) {
        let opts = options! { empty_into_collection: true };
        assert_eq!(
            from_str_with_options::<T>("---", opts.clone()).unwrap(),
            expected
        );
        let field = from_str_with_options::<Field<T>>("items:\n", opts).unwrap();
        assert_eq!(field.items, expected);
    }

    check(Vec::<String>::new());
    check(BTreeMap::<String, String>::new());
    check([0u8; 0]);
    check(EmptyTuple());
    check(Defaulted { items: Vec::new() });
    check(Field::<Option<String>> { items: None });
    check(None::<Vec<String>>);
    check(serde_json::Value::Null);
}

#[test]
fn empty_into_collection_preserves_missing_field_and_tuple_length_errors() {
    let opts = options! { empty_into_collection: true };
    let missing = from_str_with_options::<Field<Field<String>>>("other: 1\nitems:", opts.clone())
        .unwrap_err();
    assert!(matches!(
        missing.without_snippet(),
        Error::SerdeMissingField { field: "items", .. }
    ));
    assert_eq!(missing.location().unwrap().line(), 2);
    let short = from_str_with_options::<(u8, u8)>("---", opts).unwrap_err();
    assert!(matches!(
        short.without_snippet(),
        Error::SerdeInvalidLength { len: 0, .. }
    ));
}

#[test]
fn empty_into_collection_rejects_spelled_nulls_and_empty_strings() {
    let opts = options! { empty_into_collection: true };
    for yaml in [
        "~",
        "null",
        "Null",
        "NULL",
        "!!null null",
        "!!null ~",
        "''",
        "\"\"",
        "|\n",
        ">\n",
    ] {
        assert!(
            from_str_with_options::<Vec<u8>>(yaml, opts.clone()).is_err(),
            "{yaml:?}"
        );
        assert!(
            from_str_with_options::<BTreeMap<String, u8>>(yaml, opts.clone()).is_err(),
            "{yaml:?}"
        );
        assert!(
            from_str_with_options::<EmptyTuple>(yaml, opts.clone()).is_err(),
            "{yaml:?}"
        );
        assert!(
            from_str_with_options::<Defaulted>(yaml, opts.clone()).is_err(),
            "{yaml:?}"
        );
    }
}

#[test]
fn empty_into_collection_accepts_tag_only_plain_scalars() {
    let opts = options! { empty_into_collection: true };
    for yaml in ["!!null", "!!str"] {
        let seq = from_str_with_options::<Vec<u8>>(yaml, opts.clone()).unwrap();
        let map = from_str_with_options::<BTreeMap<String, u8>>(yaml, opts.clone()).unwrap();
        assert!(seq.is_empty(), "{yaml}");
        assert!(map.is_empty(), "{yaml}");
    }
}

#[test]
fn empty_into_collection_keeps_local_tags_on_untyped_values() {
    let opts = options! { empty_into_collection: true, local_tags_as_maps: true };
    let value = from_str_with_options::<serde_json::Value>("!Stop", opts).unwrap();
    assert_eq!(value, serde_json::json!({"Stop": null}));
}

#[test]
fn empty_into_collection_preserves_replayed_scalar_spelling() {
    let opts = options! {
        empty_into_collection: true,
        duplicate_keys: DuplicateKeyPolicy::LastWins,
    };
    for spelling in ["", "~", "null"] {
        let yaml = format!("anchor: &value {spelling}\nitems: [first]\nitems: *value\n");
        let field = from_str_with_options::<Field<Vec<String>>>(&yaml, opts.clone());
        if spelling.is_empty() {
            assert_eq!(field.unwrap().items, Vec::<String>::new());
        } else {
            assert!(field.is_err(), "{yaml:?}");
        }
    }
}
