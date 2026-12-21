#![cfg(feature = "deserialize")]

use serde_saphyr::budget::{BudgetBreach, EnforcingPolicy, check_yaml_budget};
use serde_saphyr::{
    Error, Options, budget, from_multiple_with_options, from_slice_multiple_with_options,
    from_str_with_options, options, read_with_options,
};

#[test]
fn borrowed_documents_share_limits_unless_per_document_is_selected() {
    let yaml = String::from("red\n---\nblue");
    let mut opts = options! { budget: budget! { max_nodes: 1 } };
    let err = from_multiple_with_options::<&str>(&yaml, opts.clone()).unwrap_err();
    assert!(matches!(
        err.budget_breach(),
        Some(BudgetBreach::Nodes { nodes: 2 })
    ));

    opts.budget_scope = EnforcingPolicy::PerDocument;
    let docs = from_multiple_with_options::<&str>(&yaml, opts).unwrap();
    assert_eq!(docs, ["red", "blue"]);
    for doc in docs {
        assert!(yaml.as_bytes().as_ptr_range().contains(&doc.as_ptr()));
    }
}

#[test]
fn per_document_bytes_skip_nulls_and_still_reject_an_oversized_document() {
    let opts = options! {
        budget_scope: EnforcingPolicy::PerDocument,
        budget: budget! { max_total_scalar_bytes: 4, max_events: 3 },
    };
    let yaml = b"red\n---\nnull\n---\nblue";
    let docs = from_slice_multiple_with_options::<&str>(yaml, opts.clone()).unwrap();
    assert_eq!(docs, ["red", "blue"]);
    assert!(yaml.as_ptr_range().contains(&docs[1].as_ptr()));

    let err = from_slice_multiple_with_options::<&str>(b"red\n---\ngreen", opts).unwrap_err();
    assert!(matches!(
        err.budget_breach(),
        Some(BudgetBreach::ScalarBytes {
            total_scalar_bytes: 5
        })
    ));
    assert_eq!(err.location().unwrap().line(), 3);
}

#[test]
fn existing_policies_keep_their_document_count_behavior() {
    let yaml = "a\n---\nb";
    let mut opts = options! { budget: budget! { max_documents: 1 } };
    let err = from_multiple_with_options::<&str>(yaml, opts.clone()).unwrap_err();
    assert!(matches!(
        err.budget_breach(),
        Some(BudgetBreach::Documents { documents: 2 })
    ));

    // Reader iterators always use per-document budgets, even with the default scope.
    let mut input = yaml.as_bytes();
    let docs = read_with_options::<_, String>(&mut input, opts.clone())
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(docs, ["a", "b"]);

    opts.budget_scope = EnforcingPolicy::PerDocument;
    let docs = from_multiple_with_options::<&str>(yaml, opts.clone()).unwrap();
    assert_eq!(docs, ["a", "b"]);

    // The single-document API still applies the whole-input budget to trailing input.
    let err = from_str_with_options::<&str>(yaml, opts).unwrap_err();
    assert!(matches!(
        err.budget_breach(),
        Some(BudgetBreach::Documents { documents: 2 })
    ));
}

fn counting(max_documents: usize) -> Options {
    options! {
        budget_scope: EnforcingPolicy::PerDocumentCounting,
        budget: budget! { max_documents: max_documents, max_nodes: 1 },
    }
}

#[test]
fn counting_resets_nodes_and_counts_skipped_documents() {
    let yaml = "red\n---\nnull\n---\n---\nblue";
    let docs = from_multiple_with_options::<&str>(yaml, counting(4)).unwrap();
    assert_eq!(docs, ["red", "blue"]);

    let err = from_slice_multiple_with_options::<&str>(yaml.as_bytes(), counting(3)).unwrap_err();
    assert!(matches!(
        err.budget_breach(),
        Some(BudgetBreach::Documents { documents: 4 })
    ));

    let err = from_multiple_with_options::<&str>("red", counting(0)).unwrap_err();
    assert!(matches!(
        err.budget_breach(),
        Some(BudgetBreach::Documents { documents: 1 })
    ));
}

#[test]
fn counting_reports_the_stream_count_and_last_document_cost() {
    let budget = counting(2).budget.unwrap();
    let scope = EnforcingPolicy::PerDocumentCounting;
    let report = check_yaml_budget("red\n---\nblue", budget, scope).unwrap();
    assert!(report.breached.is_none());
    assert_eq!(report.documents, 2);
    assert_eq!(report.nodes, 1);
    assert_eq!(report.total_scalar_bytes, 4);
}

fn assert_second_document_rejected<T>(mut docs: impl Iterator<Item = Result<T, Error>>) {
    let Some(Err(err)) = docs.next() else {
        panic!("expected a document count breach");
    };
    assert!(matches!(
        err.budget_breach(),
        Some(BudgetBreach::Documents { documents: 2 })
    ));
    assert!(docs.next().is_none());
}

#[test]
fn counting_stops_readers_at_the_first_excess_document_even_after_an_error() {
    for first in ["42", "oops"] {
        let yaml = format!("{first}\n---\n43\n---\n44");
        let mut input = yaml.as_bytes();
        let mut docs = read_with_options::<_, u32>(&mut input, counting(1));
        let value = docs.next().unwrap();
        if first == "42" {
            assert_eq!(value.unwrap(), 42);
        } else {
            assert!(value.unwrap_err().budget_breach().is_none());
        }
        assert_second_document_rejected(docs);
    }
}

#[cfg(any(feature = "garde", feature = "validator"))]
#[test]
fn validation_honors_per_document_budgets() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[cfg_attr(feature = "garde", derive(garde::Validate))]
    #[cfg_attr(feature = "validator", derive(validator::Validate))]
    struct Item {
        #[cfg_attr(feature = "garde", garde(range(min = 1)))]
        #[cfg_attr(feature = "validator", validate(range(min = 1)))]
        id: u32,
    }

    let yaml = "id: 1\n---\nid: 2";
    let opts = options! {
        budget_scope: EnforcingPolicy::PerDocument,
        budget: budget! { max_nodes: 3 },
    };
    let expected = [Item { id: 1 }, Item { id: 2 }];
    #[cfg(feature = "garde")]
    assert_eq!(
        serde_saphyr::from_multiple_with_options_valid::<Item>(yaml, opts.clone()).unwrap(),
        expected
    );
    #[cfg(feature = "validator")]
    assert_eq!(
        serde_saphyr::from_slice_multiple_with_options_validate::<Item>(yaml.as_bytes(), opts)
            .unwrap(),
        expected
    );

    let opts = options! {
        budget_scope: EnforcingPolicy::PerDocumentCounting,
        budget: budget! { max_documents: 1 },
    };
    #[cfg(feature = "garde")]
    {
        let mut input = yaml.as_bytes();
        let mut docs = serde_saphyr::read_with_options_valid::<_, Item>(&mut input, opts.clone());
        assert_eq!(docs.next().unwrap().unwrap(), expected[0]);
        assert_second_document_rejected(docs);
    }
    #[cfg(feature = "validator")]
    {
        let mut input = yaml.as_bytes();
        let mut docs = serde_saphyr::read_with_options_validate::<_, Item>(&mut input, opts);
        assert_eq!(docs.next().unwrap().unwrap(), expected[0]);
        assert_second_document_rejected(docs);
    }
}
