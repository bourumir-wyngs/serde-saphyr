#![cfg(feature = "deserialize")]

use rstest::rstest;
use serde::Deserialize;
use serde_saphyr::{
    DuplicateKeyPolicy, Error, Options, from_reader_with_options, from_str_with_options,
};
use std::borrow::Cow;
use std::collections::BTreeMap;

fn enabled() -> Options {
    serde_saphyr::options! { null_as_string: true }
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn null_strings_are_opt_in(#[case] text: &str) {
    assert!(!Options::default().null_as_string);
    let yaml = format!("--- {text}\n");
    for error in [
        serde_saphyr::from_str::<String>(&yaml).unwrap_err(),
        serde_saphyr::from_str::<&str>(&yaml).unwrap_err(),
        serde_saphyr::from_str::<Cow<'_, str>>(&yaml).unwrap_err(),
    ] {
        assert!(
            matches!(error.without_snippet(), Error::NullIntoString { .. }),
            "{text:?}: {error}"
        );
    }

    let yaml = format!("? {text}\n: 1\n");
    assert!(serde_saphyr::from_str::<BTreeMap<String, u32>>(&yaml).is_err());
    assert!(serde_saphyr::from_str::<serde_json::Value>(&yaml).is_err());
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn owned_borrowed_and_cow_roots_preserve_null_text(#[case] text: &str) {
    let yaml = format!("--- {text}\n");
    let owned: String = from_str_with_options(&yaml, enabled()).unwrap();
    let borrowed: &str = from_str_with_options(&yaml, enabled()).unwrap();
    let cow: Cow<'_, str> = from_str_with_options(&yaml, enabled()).unwrap();
    let from_slice: &str =
        serde_saphyr::from_slice_with_options(yaml.as_bytes(), enabled()).unwrap();
    let from_reader: String = from_reader_with_options(yaml.as_bytes(), enabled()).unwrap();
    let reader_cow: Cow<'_, str> = from_reader_with_options(yaml.as_bytes(), enabled()).unwrap();

    assert_eq!(owned, text);
    assert_eq!(borrowed, text);
    assert_eq!(cow, text);
    assert_eq!(from_slice, text);
    assert_eq!(from_reader, text);
    assert_eq!(reader_cow, text);
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn mapping_keys_and_values_preserve_null_text(#[case] text: &str) {
    let yaml = format!("? {text}\n: {text}\n");
    let owned: BTreeMap<String, String> = from_str_with_options(&yaml, enabled()).unwrap();
    let borrowed: BTreeMap<&str, &str> = from_str_with_options(&yaml, enabled()).unwrap();
    let cow: BTreeMap<Cow<'_, str>, Cow<'_, str>> =
        from_str_with_options(&yaml, enabled()).unwrap();
    let streamed: BTreeMap<String, String> =
        from_reader_with_options(yaml.as_bytes(), enabled()).unwrap();

    assert_eq!(owned, BTreeMap::from([(text.to_owned(), text.to_owned())]));
    assert_eq!(borrowed, BTreeMap::from([(text, text)]));
    assert_eq!(
        cow,
        BTreeMap::from([(Cow::Borrowed(text), Cow::Borrowed(text))])
    );
    assert_eq!(streamed, owned);

    let value: serde_json::Value = from_str_with_options(&yaml, enabled()).unwrap();
    assert_eq!(value.as_object().unwrap().len(), 1);
    assert_eq!(value[text], serde_json::Value::Null);
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn struct_fields_and_borrowing_cow_preserve_null_text(#[case] text: &str) {
    #[derive(Debug, Deserialize)]
    struct Strings<'a> {
        owned: String,
        borrowed: &'a str,
        #[serde(borrow)]
        cow: Cow<'a, str>,
    }

    let yaml = format!("owned: {text}\nborrowed: {text}\ncow: {text}\n");
    for value in [
        from_str_with_options::<Strings<'_>>(&yaml, enabled()).unwrap(),
        serde_saphyr::from_slice_with_options::<Strings<'_>>(yaml.as_bytes(), enabled()).unwrap(),
    ] {
        assert_eq!(value.owned, text);
        assert_eq!(value.borrowed, text);
        assert!(matches!(value.cow, Cow::Borrowed(value) if value == text));
    }
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn null_string_aliases_preserve_the_anchored_text(#[case] text: &str) {
    let yaml = format!("first: &value {text}\nsecond: *value\n");
    let value: BTreeMap<&str, &str> = from_str_with_options(&yaml, enabled()).unwrap();
    assert_eq!(value, BTreeMap::from([("first", text), ("second", text)]));

    let value: BTreeMap<String, String> =
        from_reader_with_options(yaml.as_bytes(), enabled()).unwrap();
    assert_eq!(value["first"], text);
    assert_eq!(value["second"], text);
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn null_aliases_can_be_string_mapping_keys(#[case] text: &str) {
    let yaml = format!("original: &key {text}\n? *key\n: value\n");
    let value: BTreeMap<&str, &str> = from_str_with_options(&yaml, enabled()).unwrap();
    assert_eq!(value, BTreeMap::from([("original", text), (text, "value")]));

    let value: BTreeMap<String, String> =
        from_reader_with_options(yaml.as_bytes(), enabled()).unwrap();
    assert_eq!(value["original"], text);
    assert_eq!(value[text], "value");
}

#[rstest]
#[case::null("!!null null")]
#[case::tilde("!!null ~")]
#[case::empty("!!null")]
#[case::quoted_null("!!null 'null'")]
fn explicit_null_tags_still_reject_string_targets(#[case] yaml: &str) {
    for error in [
        from_str_with_options::<String>(yaml, enabled()).unwrap_err(),
        from_str_with_options::<&str>(yaml, enabled()).unwrap_err(),
        from_str_with_options::<Cow<'_, str>>(yaml, enabled()).unwrap_err(),
    ] {
        assert!(
            matches!(error.without_snippet(), Error::NullIntoString { .. }),
            "{yaml}: {error}"
        );
    }

    let mapping = format!("? {yaml}\n: value\n");
    assert!(from_str_with_options::<BTreeMap<String, String>>(&mapping, enabled()).is_err());
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn optional_and_untyped_nulls_keep_their_meaning(#[case] text: &str) {
    let yaml = format!("--- {text}\n");
    assert_eq!(
        from_str_with_options::<Option<String>>(&yaml, enabled()).unwrap(),
        None
    );
    assert_eq!(
        from_str_with_options::<Option<&str>>(&yaml, enabled()).unwrap(),
        None
    );
    assert_eq!(
        from_str_with_options::<Option<Cow<'_, str>>>(&yaml, enabled()).unwrap(),
        None
    );
    assert_eq!(
        from_str_with_options::<serde_json::Value>(&yaml, enabled()).unwrap(),
        serde_json::Value::Null
    );
    from_str_with_options::<()>(&yaml, enabled()).unwrap();
    assert!(from_str_with_options::<char>(&yaml, enabled()).is_err());

    let yaml = format!("? {text}\n: 1\n");
    let value: BTreeMap<Option<String>, u32> = from_str_with_options(&yaml, enabled()).unwrap();
    assert_eq!(value, BTreeMap::from([(None, 1)]));
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn no_schema_still_requires_quoting(#[case] text: &str) {
    let yaml = format!("--- {text}\n");
    let options = serde_saphyr::options! { null_as_string: true, no_schema: true };
    for error in [
        from_str_with_options::<String>(&yaml, options.clone()).unwrap_err(),
        from_str_with_options::<&str>(&yaml, options.clone()).unwrap_err(),
        from_str_with_options::<Cow<'_, str>>(&yaml, options).unwrap_err(),
    ] {
        assert!(
            matches!(error.without_snippet(), Error::QuotingRequired { .. }),
            "{text:?}: {error}"
        );
    }
}

#[rstest]
#[case::quoted("'null'")]
#[case::string_tag("!!str null")]
#[case::non_specific_tag("! null")]
fn no_schema_accepts_explicit_strings(#[case] yaml: &str) {
    let options = serde_saphyr::options! { null_as_string: true, no_schema: true };
    assert_eq!(
        from_str_with_options::<String>(yaml, options).unwrap(),
        "null"
    );
}

#[test]
fn no_schema_checks_quoting_on_the_retained_string_key() {
    type Map = BTreeMap<String, u32>;
    let yaml = "'null': 1\nnull: 2\n";
    let mut options = serde_saphyr::options! { null_as_string: true, no_schema: true };
    let error = from_str_with_options::<Map>(yaml, options.clone()).unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        Error::DuplicateMappingKey { key: Some(key), .. } if key == "null"
    ));

    options.duplicate_keys = DuplicateKeyPolicy::FirstWins;
    let values = from_str_with_options::<Map>(yaml, options.clone()).unwrap();
    assert_eq!(values, BTreeMap::from([("null".to_owned(), 1)]));

    options.duplicate_keys = DuplicateKeyPolicy::LastWins;
    let error = from_str_with_options::<Map>(yaml, options).unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        Error::QuotingRequired { .. }
    ));
}

#[test]
fn no_schema_accepts_omitted_collection_nodes() {
    type Map = BTreeMap<String, Vec<u32>>;
    let options = serde_saphyr::options! { null_as_string: true, no_schema: true };
    let root = from_str_with_options::<Map>("---", options.clone()).unwrap();
    assert!(root.is_empty());
    let fields = from_str_with_options::<Map>("items:", options.clone()).unwrap();
    assert_eq!(fields, BTreeMap::from([("items".to_owned(), Vec::new())]));
    for yaml in ["items: null", "items: ~"] {
        assert!(from_str_with_options::<Map>(yaml, options.clone()).is_err());
    }
}

#[rstest]
#[case::first_wins(DuplicateKeyPolicy::FirstWins)]
#[case::last_wins(DuplicateKeyPolicy::LastWins)]
fn buffered_mappings_preserve_null_strings(#[case] policy: DuplicateKeyPolicy) {
    let options = serde_saphyr::options! { null_as_string: true, duplicate_keys: policy };
    let value: BTreeMap<String, String> = from_str_with_options("null: ~\n", options).unwrap();
    assert_eq!(value, BTreeMap::from([("null".to_owned(), "~".to_owned())]));
}

#[rstest]
#[case::error(DuplicateKeyPolicy::Error)]
#[case::first_wins(DuplicateKeyPolicy::FirstWins)]
#[case::last_wins(DuplicateKeyPolicy::LastWins)]
fn different_null_spellings_remain_distinct(#[case] policy: DuplicateKeyPolicy) {
    let options = serde_saphyr::options! { null_as_string: true, duplicate_keys: policy };
    let value: BTreeMap<String, String> =
        from_str_with_options("null: first\n~: second\n", options).unwrap();
    assert_eq!(
        value,
        BTreeMap::from([
            ("null".to_owned(), "first".to_owned()),
            ("~".to_owned(), "second".to_owned()),
        ])
    );
}

#[test]
fn repeated_null_keys_are_rejected() {
    let error =
        from_str_with_options::<BTreeMap<String, String>>("null: first\nnull: second\n", enabled())
            .unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        Error::DuplicateMappingKey { .. }
    ));
}

#[test]
fn omitted_keys_distinguish_duplicates_from_merge_overrides() {
    type Map = BTreeMap<String, u32>;

    // An omitted key and '' name the same string within a single mapping.
    for yaml in ["'': 1\n?\n: 2\n", "<<:\n  '': 1\n  ?\n  : 2\n"] {
        let error = from_str_with_options::<Map>(yaml, enabled()).unwrap_err();
        assert!(
            matches!(
                error.without_snippet(),
                Error::DuplicateMappingKey { key: Some(key), .. } if key.is_empty()
            ),
            "{yaml:?}: {error}"
        );
    }

    // Across mappings the explicit key wins. The shadowed value cannot parse as u32.
    let yaml = "<<: {'': ignored}\n?\n: 2\n";
    let map = from_str_with_options::<Map>(yaml, enabled()).unwrap();
    assert_eq!(map, BTreeMap::from([(String::new(), 2)]));
}

#[test]
fn omitted_and_tilde_keys_have_distinct_text_but_both_deserialize_to_none() {
    let yaml = "?\n: first\n~: second\n";
    type OptionalKeys<'a> = BTreeMap<Option<String>, &'a str>;
    let baseline = serde_saphyr::from_str::<OptionalKeys>(yaml).unwrap_err();
    assert!(matches!(
        baseline.without_snippet(),
        Error::DuplicateMappingKey { .. }
    ));
    let values: BTreeMap<&str, &str> = from_str_with_options(yaml, enabled()).unwrap();
    assert_eq!(values, BTreeMap::from([("", "first"), ("~", "second")]));

    // Both spellings reach the map visitor, where they deserialize to the same key.
    let optional_keys: OptionalKeys = from_str_with_options(yaml, enabled()).unwrap();
    assert_eq!(optional_keys, BTreeMap::from([(None, "second")]));
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn plain_and_quoted_null_keys_compare_by_text_when_enabled(#[case] text: &str) {
    type Map = BTreeMap<Option<String>, u32>;
    let plain = format!("? {text}\n: 1\n");
    let quoted = format!("'{text}': 2\n");
    let both = BTreeMap::from([(None, 1), (Some(text.to_owned()), 2)]);
    for (yaml, first_key, last_key) in [
        (format!("{plain}{quoted}"), None, Some(text.to_owned())),
        (format!("{quoted}{plain}"), Some(text.to_owned()), None),
    ] {
        assert_eq!(serde_saphyr::from_str::<Map>(&yaml).unwrap(), both);
        let error = from_str_with_options::<Map>(&yaml, enabled()).unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            Error::DuplicateMappingKey { key: Some(key), .. } if key == text
        ));
        for (policy, winner) in [
            (DuplicateKeyPolicy::FirstWins, first_key),
            (DuplicateKeyPolicy::LastWins, last_key),
        ] {
            let expected = BTreeMap::from([(winner.clone(), both[&winner])]);
            let options = serde_saphyr::options! { null_as_string: true, duplicate_keys: policy };
            assert_eq!(
                from_str_with_options::<Map>(&yaml, options).unwrap(),
                expected
            );
        }
        let pass_through = serde_saphyr::options! {
            null_as_string: true,
            duplicate_keys: DuplicateKeyPolicy::PassThrough,
        };
        assert_eq!(
            from_str_with_options::<Map>(&yaml, pass_through).unwrap(),
            both
        );
    }
}

#[test]
fn explicit_tags_keep_their_key_identity() {
    for string_key in ["!!str null", "! null"] {
        let yaml = format!("null: 1\n{string_key}: 2\n");
        let error = from_str_with_options::<BTreeMap<String, u32>>(&yaml, enabled()).unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            Error::DuplicateMappingKey { .. }
        ));
    }
    let yaml = "null: 1\n!!null null: 2\n";
    from_str_with_options::<serde::de::IgnoredAny>(yaml, enabled()).unwrap();
}

#[test]
fn null_like_field_names_follow_duplicate_policy() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Fields {
        #[serde(rename = "null")]
        named_null: u32,
        #[serde(rename = "")]
        empty: u32,
    }

    let single = "null: 1\n?\n: 3\n";
    assert!(serde_saphyr::from_str::<Fields>(single).is_err());
    let fields: Fields = from_str_with_options(single, enabled()).unwrap();
    assert_eq!(
        fields,
        Fields {
            named_null: 1,
            empty: 3
        }
    );

    let yaml = format!("{single}'null': 2\n'': 4\n");
    let error = from_str_with_options::<Fields>(&yaml, enabled()).unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        Error::DuplicateMappingKey { .. }
    ));
    for (policy, expected) in [
        (DuplicateKeyPolicy::FirstWins, fields),
        (
            DuplicateKeyPolicy::LastWins,
            Fields {
                named_null: 2,
                empty: 4,
            },
        ),
    ] {
        let options = serde_saphyr::options! { null_as_string: true, duplicate_keys: policy };
        assert_eq!(
            from_reader_with_options::<_, Fields>(yaml.as_bytes(), options).unwrap(),
            expected
        );
    }
}

#[test]
fn composite_null_like_keys_compare_by_text_during_merge() {
    let yaml = "<<: { ['null']: 1 }\n? [null]\n: 2\n";
    type Map = BTreeMap<Vec<Option<String>>, u32>;
    assert_eq!(
        serde_saphyr::from_str::<Map>(yaml).unwrap(),
        BTreeMap::from([(vec![Some("null".into())], 1), (vec![None], 2)])
    );
    assert_eq!(
        from_str_with_options::<Map>(yaml, enabled()).unwrap(),
        BTreeMap::from([(vec![None], 2)])
    );
}

#[test]
fn merged_mapping_keys_preserve_the_winning_null_spelling() {
    type Key = BTreeMap<String, Option<String>>;
    #[derive(Deserialize)]
    struct Document {
        merged: BTreeMap<Key, u32>,
        overridden: BTreeMap<Key, u32>,
    }

    let yaml = "\
first: &first
  ? {a: '', b: 'null'}
  : 1
second: &second
  ? {b: null, a: }
  : 2
merged: &merged
  <<: [*first, *second]
overridden:
  <<: *merged
  ? {b: null, a: }
  : 3
";
    let quoted = BTreeMap::from([
        ("a".into(), Some(String::new())),
        ("b".into(), Some("null".into())),
    ]);
    let omitted_and_null = BTreeMap::from([("a".into(), None), ("b".into(), None)]);
    for policy in [
        DuplicateKeyPolicy::Error,
        DuplicateKeyPolicy::FirstWins,
        DuplicateKeyPolicy::LastWins,
        DuplicateKeyPolicy::PassThrough,
    ] {
        let options = serde_saphyr::options! { null_as_string: true, duplicate_keys: policy };
        let doc = from_reader_with_options::<_, Document>(yaml.as_bytes(), options).unwrap();
        assert_eq!(
            doc.merged,
            BTreeMap::from([(quoted.clone(), 1)]),
            "{policy:?}"
        );
        assert_eq!(
            doc.overridden,
            BTreeMap::from([(omitted_and_null.clone(), 3)]),
            "{policy:?}"
        );
    }
}

#[rstest]
#[case::null("null")]
#[case::title_null("Null")]
#[case::upper_null("NULL")]
#[case::tilde("~")]
#[case::empty("")]
fn serde_buffering_still_infers_null(#[case] text: &str) {
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum StringOrNull {
        Text(String),
        Null(()),
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct FlatStrings {
        #[serde(flatten)]
        values: BTreeMap<String, String>,
    }

    #[derive(Debug, Deserialize)]
    struct FlatValues {
        #[serde(flatten)]
        values: BTreeMap<String, serde_json::Value>,
    }

    let yaml = format!("--- {text}\n");
    assert_eq!(
        from_str_with_options::<StringOrNull>(&yaml, enabled()).unwrap(),
        StringOrNull::Null(())
    );

    let yaml = format!("value: {text}\n");
    assert!(from_str_with_options::<FlatStrings>(&yaml, enabled()).is_err());
    let value: FlatValues = from_str_with_options(&yaml, enabled()).unwrap();
    assert_eq!(value.values["value"], serde_json::Value::Null);
}
