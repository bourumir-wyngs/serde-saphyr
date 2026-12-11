#![cfg(all(feature = "serialize", feature = "deserialize"))]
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
    assert_ne!(location.source_id(), 0, "expected the included source");
    assert_eq!(location.line(), 2);
    assert_eq!(
        docs.next().unwrap().unwrap(),
        serde_json::json!({ "new": 42, "copy": 42, "extra": "from include" })
    );
    assert!(docs.next().is_none());
}
