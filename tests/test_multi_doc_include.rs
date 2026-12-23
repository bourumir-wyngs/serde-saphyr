#![cfg(feature = "include")]

#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct Root {
    foo: String,
}

fn include_options() -> serde_saphyr::Options {
    use serde_saphyr::{InputSource, ResolvedInclude};

    serde_saphyr::options! {}.with_include_resolver(|req| {
        let source = match req.spec {
            "x" => InputSource::from_string("# c".to_owned()),
            "reader" => InputSource::from_reader(b"  # a\r\n# b\r\n".as_slice()),
            "empty" => InputSource::from_reader(b"".as_slice()),
            "blank" => InputSource::from_string("  \n".to_owned()),
            "nested" => InputSource::from_string("!include x".to_owned()),
            "value" => InputSource::from_reader(b"# c\n3\n".as_slice()),
            _ => panic!("unexpected include: {}", req.spec),
        };
        Ok(ResolvedInclude::new(req.spec, req.spec, source))
    })
}

#[test]
fn comment_only_include_preserves_the_first_document() {
    for name in ["x", "reader", "empty", "blank", "nested"] {
        let yaml = format!("--- !include {name}\n--- 1\n");
        let error = serde_saphyr::from_str_with_options::<Option<u32>>(&yaml, include_options())
            .unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            serde_saphyr::Error::MultipleDocuments { .. }
        ));
    }
}

#[test]
fn comment_only_include_reports_type_errors_in_the_child() {
    let error = serde_saphyr::from_str_with_options::<u32>("!include x", include_options())
        .unwrap_err();
    assert_eq!(error.location().unwrap().source_id(), 2);
}

#[test]
fn comment_only_include_preserves_sequence_and_mapping_positions() {
    use serde_saphyr::from_str_with_options;

    let yaml = "- !include x\n- 2\n- !include reader\n- !include value\n";
    let values: Vec<Option<u32>> = from_str_with_options(yaml, include_options()).unwrap();
    assert_eq!(values, [None, Some(2), None, Some(3)]);

    let yaml = "a: !include x\nb: 2\n";
    let map: serde_json::Value = from_str_with_options(yaml, include_options()).unwrap();
    assert_eq!(map, serde_json::json!({"a": null, "b": 2}));
}

#[test]
fn comment_only_include_keeps_its_anchor_with_comments_disabled() {
    let mut options = include_options();
    options.emit_comments = false;
    let yaml = "- &a !include x\n- 2\n- *a\n";
    let values: Vec<Option<u32>> = serde_saphyr::from_str_with_options(yaml, options).unwrap();
    assert_eq!(values, [None, Some(2), None]);
}

#[test]
fn test_multi_doc_include() {
    let yaml = "foo: !include multi.yaml\n";
    let options = serde_saphyr::options! {};
    let options = options.with_include_resolver(|req| {
        Ok(serde_saphyr::ResolvedInclude::new(
            req.spec,
            req.spec,
            serde_saphyr::InputSource::from_string("doc1\n---\ndoc2\n".to_string()),
        ))
    });

    let err = serde_saphyr::from_str_with_options::<Root>(yaml, options)
        .expect_err("multi-document include must fail for single-document API");

    assert!(matches!(
        err.without_snippet(),
        serde_saphyr::Error::MultipleDocuments { .. }
    ));
}

#[test]
fn streaming_rejects_multi_document_root_includes_before_yielding() {
    use serde_saphyr::{Error, InputSource, ResolvedInclude};

    let options = serde_saphyr::options! {}.with_include_resolver(|req| {
        let source = match req.spec {
            "multi.yaml" => InputSource::from_string("first\n---\nsecond\n".to_owned()),
            // The inner include ends cleanly, but its parent has a second document.
            "outer.yaml" => InputSource::from_reader(
                b"!include inner.yaml\n...\n# trailing comment\n---\nsecond\n".as_slice(),
            ),
            "inner.yaml" => InputSource::from_string("first\n".to_owned()),
            _ => panic!("unexpected include: {}", req.spec),
        };
        Ok(ResolvedInclude::new(req.spec, req.spec, source))
    });
    let mut input =
        b"before\n--- !include multi.yaml\n--- !include outer.yaml\n---\nafter\n".as_slice();
    let mut docs = serde_saphyr::read_with_options::<_, String>(&mut input, options);

    assert_eq!(docs.next().unwrap().unwrap(), "before");
    for source_id in [2, 3] {
        let error = docs.next().unwrap().unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            Error::MultipleDocuments { .. }
        ));
        assert_eq!(error.location().unwrap().source_id(), source_id);
    }
    assert_eq!(docs.next().unwrap().unwrap(), "after");
    assert!(docs.next().is_none());
}

#[test]
fn valid_root_include_preserves_the_next_documents_error() {
    let options = serde_saphyr::options! {}.with_include_resolver(|req| {
        Ok(serde_saphyr::ResolvedInclude::new(
            req.spec,
            req.spec,
            serde_saphyr::InputSource::from_string("first\n...\n# tail\n".to_owned()),
        ))
    });
    let mut input = b"!include good.yaml\n---\n*missing\n---\nlast\n".as_slice();
    let mut docs = serde_saphyr::read_with_options::<_, String>(&mut input, options);

    assert_eq!(docs.next().unwrap().unwrap(), "first");
    let error = docs.next().unwrap().unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        serde_saphyr::Error::UnknownAnchor { .. }
    ));
    let location = error.location().unwrap();
    assert_eq!((location.source_id(), location.line()), (1, 3));
    assert_eq!(docs.next().unwrap().unwrap(), "last");
    assert!(docs.next().is_none());
}

#[test]
fn streaming_recovers_after_a_missing_root_include() {
    let options = serde_saphyr::options! {}
        .with_include_resolver(|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound).into()));
    let mut input = b"a\n--- !include missing.yaml\n---\nc\n".as_slice();
    let mut docs = serde_saphyr::read_with_options::<_, String>(&mut input, options);

    assert_eq!(docs.next().unwrap().unwrap(), "a");
    assert!(matches!(
        docs.next(),
        Some(Err(serde_saphyr::Error::ResolverError { target, .. })) if target == "missing.yaml"
    ));
    assert_eq!(docs.next().unwrap().unwrap(), "c");
    assert!(docs.next().is_none());
}

#[test]
fn root_include_depth_breach_ends_iteration() {
    use serde_saphyr::budget::BudgetBreach;
    use std::cell::Cell;
    use std::rc::Rc;

    let reported = Rc::new(Cell::new(None));
    let capture = Rc::clone(&reported);
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! { max_inclusion_depth: 0 },
    }
    .with_include_resolver(|_| panic!("includes are disabled by the budget"))
    .with_budget_report(move |report| capture.set(report.breached));
    let mut input = b"!include child.yaml\n---\nc\n".as_slice();
    let mut docs = serde_saphyr::read_with_options::<_, String>(&mut input, options);

    let error = docs.next().unwrap().unwrap_err();
    assert!(matches!(
        error.budget_breach(),
        Some(BudgetBreach::InclusionDepth { depth: 1 })
    ));
    assert!(matches!(
        reported.take(),
        Some(BudgetBreach::InclusionDepth { depth: 1 })
    ));
    assert!(docs.next().is_none());
}

#[test]
fn streaming_recovers_at_the_root_boundary_after_an_included_syntax_error() {
    let options = serde_saphyr::options! {}.with_include_resolver(|req| {
        let yaml = match req.spec {
            "broken.yaml" => "\nchild: \"\\q\"\n---\nchild_tail: ignored\n",
            "healthy.yaml" => "from include\n",
            _ => panic!("unexpected include in abandoned document: {}", req.spec),
        };
        Ok(serde_saphyr::ResolvedInclude::new(
            req.spec,
            req.spec,
            serde_saphyr::InputSource::from_string(yaml.to_owned()),
        ))
    });
    let root = concat!(
        "first\n",
        "---\n",
        "old: &value abandoned\n",
        "bad: !include broken.yaml\n",
        "skip: !include skipped.yaml\n",
        "---\n",
        "new: &value 42\n",
        "copy: *value\n",
        "extra: !include healthy.yaml\n",
    );
    let mut reader = root.as_bytes();
    let mut docs = serde_saphyr::read_with_options::<_, serde_json::Value>(&mut reader, options);

    assert_eq!(docs.next().unwrap().unwrap(), "first");
    let error = docs.next().unwrap().unwrap_err();
    let location = error.location().unwrap();
    assert_eq!(location.source_id(), 2, "expected broken.yaml");
    assert_eq!(location.line(), 2);
    assert_eq!(
        docs.next().unwrap().unwrap(),
        serde_json::json!({ "new": 42, "copy": 42, "extra": "from include" })
    );
    assert!(docs.next().is_none());
}
