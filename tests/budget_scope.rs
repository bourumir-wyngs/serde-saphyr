#![cfg(feature = "deserialize")]

use serde_saphyr::budget::{BudgetBreach, EnforcingPolicy};
use serde_saphyr::{
    budget, from_multiple_with_options, from_slice_multiple_with_options, from_str_with_options,
    options, read_with_options,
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
fn only_whole_input_budgets_limit_document_count() {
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
}
