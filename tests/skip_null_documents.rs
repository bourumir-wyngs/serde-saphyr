#![cfg(feature = "deserialize")]

use serde_saphyr::budget::BudgetBreach;
use serde_saphyr::{
    Error, Options, budget, from_multiple_with_options, from_slice_multiple_with_options,
    iter_from_str_with_options, options, read_with_options,
};

fn keep_nulls() -> Options {
    options! { skip_null_documents: false }
}

#[test]
fn explicit_documents_keep_their_positions_in_all_input_forms() {
    let yaml = "---\n--- null\n--- ~\n--- !!null null\n--- 42\n---\n";
    let expected = [None, None, None, None, Some(42), None];
    let mut reader = yaml.as_bytes();
    let results = [
        from_multiple_with_options::<Option<u32>>(yaml, keep_nulls()),
        from_slice_multiple_with_options::<Option<u32>>(yaml.as_bytes(), keep_nulls()),
        iter_from_str_with_options::<Option<u32>>(yaml, keep_nulls()).collect(),
        read_with_options::<_, Option<u32>>(&mut reader, keep_nulls()).collect(),
    ];
    for result in results {
        assert_eq!(result.unwrap(), expected);
    }
    let default = serde_saphyr::from_multiple::<Option<u32>>(yaml).unwrap();
    assert_eq!(default, [Some(42)]);
}

#[test]
fn empty_stream_is_distinct_from_an_explicit_empty_document() {
    for yaml in ["", " \n", "# comment only\n"] {
        let mut reader = yaml.as_bytes();
        let mut docs = read_with_options::<_, Option<u32>>(&mut reader, keep_nulls());
        assert!(docs.next().is_none());
        let mut docs = iter_from_str_with_options::<Option<u32>>(yaml, keep_nulls());
        assert!(docs.next().is_none());
        let values = from_multiple_with_options::<u32>(yaml, keep_nulls()).unwrap();
        assert!(values.is_empty());
    }
    let mut docs = iter_from_str_with_options::<Option<&str>>("---\n--- 'null'\n", keep_nulls());
    assert!(matches!(docs.next(), Some(Ok(None))));
    assert!(matches!(docs.next(), Some(Ok(Some("null")))));
    assert!(docs.next().is_none());
}

#[test]
fn target_type_decides_how_to_handle_a_retained_null() {
    use serde_json::{Value, json};

    let yaml = "null\n--- [null]\n--- 'null'\n";
    let values = from_multiple_with_options::<Value>(yaml, keep_nulls()).unwrap();
    assert_eq!(values, [Value::Null, json!([null]), json!("null")]);

    let opts = options! { skip_null_documents: false, null_as_string: true };
    let words = from_multiple_with_options::<&str>("null\n--- ~\n", opts).unwrap();
    assert_eq!(words, ["null", "~"]);
}

#[cfg(feature = "include")]
#[test]
fn root_includes_keep_null_document_positions() {
    use serde_saphyr::{InputSource, ResolvedInclude};

    let yaml = "--- !include x\n--- 1\n";
    for content in ["", "  \n", "---", "null", "~"] {
        let opts = keep_nulls().with_include_resolver(move |req| {
            let source = InputSource::from_string(content.to_owned());
            Ok(ResolvedInclude::new(req.spec, req.spec, source))
        });
        let mut reader = yaml.as_bytes();
        let results = [
            from_multiple_with_options::<Option<u32>>(yaml, opts.clone()),
            iter_from_str_with_options::<Option<u32>>(yaml, opts.clone()).collect(),
            read_with_options::<_, Option<u32>>(&mut reader, opts).collect(),
        ];
        for result in results {
            assert_eq!(result.unwrap(), [None, Some(1)], "include: {content:?}");
        }
    }
}

#[test]
fn single_document_apis_still_reject_extra_documents() {
    let error = serde_saphyr::from_str_with_options::<Option<u32>>("null\n--- 42", keep_nulls())
        .unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        Error::MultipleDocuments { .. }
    ));
}

#[test]
fn iterators_recover_after_a_rejected_null() {
    fn check(mut docs: impl Iterator<Item = Result<u32, Error>>) {
        assert!(matches!(docs.next(), Some(Err(_))));
        assert_eq!(docs.next().unwrap().unwrap(), 42);
        assert!(docs.next().is_none());
    }

    let yaml = "null\n--- 42\n";
    let mut reader = yaml.as_bytes();
    check(iter_from_str_with_options(yaml, keep_nulls()));
    check(read_with_options(&mut reader, keep_nulls()));
    assert!(from_multiple_with_options::<u32>(yaml, keep_nulls()).is_err());
}

#[test]
fn a_retained_null_counts_toward_the_document_limit() {
    let opts = options! {
        skip_null_documents: false,
        budget: budget! { max_documents: 1 },
    };
    let mut docs = iter_from_str_with_options::<Option<u32>>("null\n--- 42\n", opts);
    assert!(matches!(docs.next(), Some(Ok(None))));
    assert!(matches!(
        docs.next().unwrap().unwrap_err().budget_breach(),
        Some(BudgetBreach::Documents { documents: 2 })
    ));
    assert!(docs.next().is_none());
}

#[cfg(feature = "properties")]
#[test]
fn interpolated_null_reaches_the_target() {
    use serde_saphyr::PropertySyntax;

    let opts = options! {
        skip_null_documents: false,
        property_syntax: PropertySyntax::DockerComposeWithNulls,
    }
    .with_properties(std::collections::HashMap::new());
    let values = from_multiple_with_options::<Option<String>>("$MISSING\n--- ok\n", opts).unwrap();
    assert_eq!(values, [None, Some("ok".to_owned())]);
}
