#![cfg(feature = "include")]

#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct Root {
    foo: String,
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
fn streaming_recovers_after_a_missing_root_include() {
    let options = serde_saphyr::options! {}.with_include_resolver(|_| {
        Err(std::io::Error::from(std::io::ErrorKind::NotFound).into())
    });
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
