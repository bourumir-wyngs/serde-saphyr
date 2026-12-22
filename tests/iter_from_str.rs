#![cfg(feature = "deserialize")]

use serde_saphyr::budget::{BudgetBreach, EnforcingPolicy};
use serde_saphyr::{
    Error, RequireIndent, budget, iter_from_str, iter_from_str_with_options, options,
};

#[test]
fn borrowed_fields_survive_advancing_and_dropping_the_iterator() {
    #[derive(serde::Deserialize)]
    struct Person<'a> {
        name: &'a str,
    }

    let input = String::from("\u{feff}---\n---\nname: First\n---\nnull\n---\nname: 'Second'\n");
    let mut docs = iter_from_str::<Person<'_>>(&input);
    let first = docs.next().unwrap().unwrap();
    let second = docs.next().unwrap().unwrap();
    assert!(docs.next().is_none());
    drop(docs);

    assert_eq!((first.name, second.name), ("First", "Second"));
    for name in [first.name, second.name] {
        assert!(input.as_bytes().as_ptr_range().contains(&name.as_ptr()));
    }
}

#[test]
fn stopping_early_reports_only_the_consumed_document_once() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let reports = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&reports);
    let opts = options! {}.with_budget_report(move |report| {
        recorded.borrow_mut().push((report.documents, report.nodes));
    });
    opts.validate().unwrap();
    assert!(reports.borrow().is_empty());
    let mut docs = iter_from_str_with_options::<&str>("first\n---\n[second, third]\n", opts);
    assert_eq!(docs.next().unwrap().unwrap(), "first");
    assert!(reports.borrow().is_empty());
    drop(docs);
    assert_eq!(*reports.borrow(), [(1, 1)]);
}

#[test]
fn transformed_string_error_keeps_its_location_and_allows_recovery() {
    let input = "first\n---\n\"hello\\nworld\"\n---\nlast\n";
    let mut docs = iter_from_str::<&str>(input);
    let first = docs.next().unwrap().unwrap();
    let err = docs.next().unwrap().unwrap_err();
    assert!(matches!(
        err.without_snippet(),
        Error::CannotBorrowTransformedString { .. }
    ));
    assert_eq!(err.location().unwrap().line(), 3);
    assert!(err.render().contains("hello"));
    assert_eq!(docs.next().unwrap().unwrap(), "last");
    assert_eq!(first, "first");
    assert!(docs.next().is_none());
}

#[test]
fn syntax_recovery_resets_depth_but_keeps_the_whole_input_document_count() {
    let input = concat!(
        "items:\n  - nested: first\n    invalid: \"\\q\"\n",
        "---\nitems:\n  - nested: second\n",
        "---\nthird\n",
    );
    let opts = options! {
        budget: budget! { max_depth: 3, max_documents: 2 },
    };
    let mut docs = iter_from_str_with_options::<serde_json::Value>(input, opts);
    let err = docs.next().unwrap().unwrap_err();
    assert_eq!(err.location().unwrap().line(), 3);
    assert_eq!(
        docs.next().unwrap().unwrap(),
        serde_json::json!({ "items": [{ "nested": "second" }] })
    );
    assert!(matches!(
        docs.next().unwrap().unwrap_err().budget_breach(),
        Some(BudgetBreach::Documents { documents: 3 })
    ));
    assert!(docs.next().is_none());
}

#[test]
fn budget_scopes_match_the_borrowed_collection_apis() {
    let input = "red\n---\nnull\n---\nblue\n---\ngreen\n";
    let mut opts = options! { budget: budget! { max_nodes: 1, max_documents: 3 } };
    let mut docs = iter_from_str_with_options::<&str>(input, opts.clone());
    assert_eq!(docs.next().unwrap().unwrap(), "red");
    assert!(matches!(
        docs.next().unwrap().unwrap_err().budget_breach(),
        Some(BudgetBreach::Nodes { nodes: 2 })
    ));
    assert!(docs.next().is_none());

    opts.budget_scope = EnforcingPolicy::PerDocument;
    let values = iter_from_str_with_options::<&str>(input, opts.clone())
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(values, ["red", "blue", "green"]);

    opts.budget_scope = EnforcingPolicy::PerDocumentCounting;
    let mut docs = iter_from_str_with_options::<&str>(input, opts);
    assert_eq!(docs.next().unwrap().unwrap(), "red");
    assert_eq!(docs.next().unwrap().unwrap(), "blue");
    assert!(matches!(
        docs.next().unwrap().unwrap_err().budget_breach(),
        Some(BudgetBreach::Documents { documents: 4 })
    ));
    assert!(docs.next().is_none());
}

#[test]
fn default_string_iterator_counts_skipped_documents_toward_the_limit() {
    let input = "--- null\n".repeat(1_023) + "--- last\n--- extra\n";
    let mut docs = iter_from_str::<&str>(&input);
    assert_eq!(docs.next().unwrap().unwrap(), "last");
    assert!(matches!(
        docs.next().unwrap().unwrap_err().budget_breach(),
        Some(BudgetBreach::Documents { documents: 1_025 })
    ));
    assert!(docs.next().is_none());
}

#[test]
fn budget_scope_controls_when_the_alias_ratio_is_checked() {
    let mut opts = options! {
        budget: budget! { alias_anchor_min_aliases: 1, alias_anchor_ratio_multiplier: 1 },
    };
    for scope in [
        EnforcingPolicy::AllContent,
        EnforcingPolicy::PerDocument,
        EnforcingPolicy::PerDocumentCounting,
    ] {
        opts.budget_scope = scope;
        let mut docs = iter_from_str_with_options::<Vec<u8>>("[&a 1, *a, *a]", opts.clone());
        if scope == EnforcingPolicy::AllContent {
            assert_eq!(docs.next().unwrap().unwrap(), [1, 1, 1]);
        }
        assert!(matches!(
            docs.next().unwrap().unwrap_err().budget_breach(),
            Some(BudgetBreach::AliasAnchorRatio { .. })
        ));
        assert!(docs.next().is_none());
    }
}

#[test]
fn invalid_options_are_reported_once_even_for_empty_input() {
    let opts = options! { require_indent: RequireIndent::Divisible(0) };
    assert!(matches!(opts.validate(), Err(Error::InvalidOptions { .. })));
    let mut docs = iter_from_str_with_options::<&str>("", opts);
    assert!(matches!(
        docs.next().unwrap().unwrap_err().without_snippet(),
        Error::InvalidOptions { .. }
    ));
    assert!(docs.next().is_none());
    assert!(docs.next().is_none());
}

#[cfg(feature = "include")]
#[test]
fn root_include_is_resolved_on_demand_and_checked_before_yielding() {
    use serde_saphyr::{InputSource, ResolvedInclude};
    use std::cell::Cell;
    use std::rc::Rc;

    let called = Rc::new(Cell::new(false));
    let resolved = Rc::clone(&called);
    let opts = options! {}.with_include_resolver(move |req| {
        resolved.set(true);
        let source = InputSource::from_string("one\n---\ntwo\n".to_owned());
        Ok(ResolvedInclude::new(req.spec, req.spec, source))
    });
    let input = "before\n--- !include multi.yaml\n---\nafter\n";
    let mut docs = iter_from_str_with_options::<String>(input, opts);
    assert_eq!(docs.next().unwrap().unwrap(), "before");
    assert!(!called.get());
    let err = docs.next().unwrap().unwrap_err();
    assert!(called.get());
    assert!(matches!(
        err.without_snippet(),
        Error::MultipleDocuments { .. }
    ));
    assert_eq!(docs.next().unwrap().unwrap(), "after");
    assert!(docs.next().is_none());
}
