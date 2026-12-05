#![cfg(feature = "deserialize")]

use rstest::rstest;
use serde::{Deserialize, de::DeserializeOwned};
use serde_saphyr::DuplicateKeyPolicy;
use serde_saphyr::budget::BudgetBreach;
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
fn omitted_enum_variant_payloads_use_the_variant_shape() {
    #[derive(Debug, Deserialize, PartialEq)]
    enum Choice {
        Record { count: Option<u8> },
        Tuple(),
        Pair(u8, u8),
    }

    for (yaml, expected) in [
        ("Record:", Choice::Record { count: None }),
        ("Tuple:", Choice::Tuple()),
    ] {
        assert!(serde_saphyr::from_str::<Choice>(yaml).is_err());
        let actual = serde_saphyr::from_str_with_options::<Choice>(yaml, null_as_string()).unwrap();
        assert_eq!(actual, expected);
    }
    let error =
        serde_saphyr::from_str_with_options::<Choice>("Pair:", null_as_string()).unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        serde_saphyr::Error::SerdeInvalidLength { len: 0, .. }
    ));
}

#[test]
fn omitted_flow_values_and_sequence_entries_use_the_target_shape() {
    let field: Field<Vec<u8>> =
        serde_saphyr::from_str_with_options("{items: }", null_as_string()).unwrap();
    assert!(field.items.is_empty());
    let lists: Vec<Vec<u8>> =
        serde_saphyr::from_str_with_options("-\n- [1]\n", null_as_string()).unwrap();
    assert_eq!(lists, [vec![], vec![1]]);
    let records: Vec<Field<Option<u8>>> =
        serde_saphyr::from_str_with_options("-\n- items: 1\n", null_as_string()).unwrap();
    assert_eq!(records, [Field { items: None }, Field { items: Some(1) }]);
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

#[test]
fn omitted_sequence_key_deserializes_as_an_empty_vector() {
    type Map = BTreeMap<Vec<String>, u32>;
    let yaml = "?\n: 7\n? [tail]\n: 8\n";
    let map = serde_saphyr::from_str_with_options::<Map>(yaml, null_as_string()).unwrap();
    assert_eq!(map, Map::from([(vec![], 7), (vec!["tail".into()], 8)]));
    assert!(serde_saphyr::from_str::<Map>(yaml).is_err());
    for key in ["~", "null"] {
        let yaml = format!("? {key}\n: 7\n");
        assert!(serde_saphyr::from_str_with_options::<Map>(&yaml, null_as_string()).is_err());
    }
}

fn collection_depth_options(max_depth: usize) -> serde_saphyr::Options {
    serde_saphyr::options! {
        null_as_string: true,
        budget: serde_saphyr::budget! { max_depth: max_depth },
    }
}

#[track_caller]
fn check_collection_depth<T: DeserializeOwned + Debug>(yaml: &str, depth: usize) {
    serde_saphyr::from_str_with_options::<T>(yaml, collection_depth_options(depth)).unwrap();
    let reported = std::rc::Rc::new(std::cell::Cell::new(None));
    let callback = reported.clone();
    let opts = collection_depth_options(depth - 1)
        .with_budget_report(move |report| callback.set(report.breached));
    let error = serde_saphyr::from_str_with_options::<T>(yaml, opts).unwrap_err();
    assert!(
        matches!(error.without_snippet(), serde_saphyr::Error::Budget {
            breach: BudgetBreach::Depth { depth: reached }, ..
        } if *reached == depth),
        "{yaml:?}: {error:?}"
    );
    assert!(
        matches!(reported.take(), Some(BudgetBreach::Depth { depth: reached }) if reached == depth)
    );
}

#[test]
fn omitted_and_explicit_collections_observe_the_same_depth_limit() {
    for yaml in ["---", "[]"] {
        check_collection_depth::<Vec<String>>(yaml, 1);
    }
    for yaml in ["---", "{}"] {
        check_collection_depth::<BTreeMap<String, String>>(yaml, 1);
    }
    for yaml in ["items:", "items: []"] {
        check_collection_depth::<Field<Vec<String>>>(yaml, 2);
    }
    for yaml in ["items:", "items: {}"] {
        check_collection_depth::<Field<BTreeMap<String, String>>>(yaml, 2);
    }
    for yaml in ["?\n: 7", "? []\n: 7"] {
        check_collection_depth::<BTreeMap<Vec<String>, u32>>(yaml, 2);
    }

    #[derive(Debug, Deserialize)]
    struct Tree {
        #[serde(rename = "items")]
        _items: Vec<Tree>,
    }
    for leaf in ["{items: }", "{items: []}"] {
        let yaml = format!("{}{leaf}{}", "{items: [".repeat(15), "]}".repeat(15));
        check_collection_depth::<Tree>(&yaml, 32);
    }
}

#[test]
fn omitted_collection_depth_resets_at_document_boundaries() {
    #[derive(Debug, Deserialize, Default, PartialEq)]
    struct Document {
        list: Vec<u8>,
        map: BTreeMap<String, u8>,
    }

    let yaml = "list: []\nmap:\n---\nlist:\nmap: {}\n---\nlist:\nmap:\n";
    let opts = collection_depth_options(2);
    let documents =
        serde_saphyr::from_multiple_with_options::<Document>(yaml, opts.clone()).unwrap();
    let streamed = serde_saphyr::read_with_options::<_, Document>(&mut yaml.as_bytes(), opts)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(documents.len(), 3);
    assert!(documents.iter().all(|doc| doc == &Document::default()));
    assert_eq!(streamed, documents);
}
