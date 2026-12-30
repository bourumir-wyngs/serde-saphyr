#![cfg(feature = "deserialize")]

use serde::Deserialize;
use serde_saphyr::Error;
use serde_saphyr::budget::BudgetBreach;

/// A newtype that holds itself: each level is a newtype struct, which reads no YAML event.
#[derive(Debug, Deserialize)]
struct Chain(#[allow(dead_code)] Option<Box<Chain>>);

#[derive(Debug, Deserialize, PartialEq)]
struct Inner(u32);

#[derive(Debug, Deserialize, PartialEq)]
struct Outer(Inner);

fn with_max_depth(max_depth: usize) -> serde_saphyr::Options {
    serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_depth: max_depth,
        },
    }
}

fn depth_breach(mut err: &Error) -> Option<usize> {
    while let Error::WithSnippet { error, .. } | Error::AliasError { error, .. } = err {
        err = error;
    }
    match err {
        Error::Budget {
            breach: BudgetBreach::Depth { depth },
            ..
        } => Some(*depth),
        _ => None,
    }
}

#[test]
fn a_self_nesting_newtype_stops_at_max_depth() {
    // Without a depth charge this re-enters the same `[]` node until the stack overflows.
    let err = serde_saphyr::from_str::<Chain>("[]").unwrap_err();
    assert!(
        depth_breach(&err).is_some(),
        "want a depth budget error, got {err:?}"
    );

    let err =
        serde_saphyr::from_str_with_options::<Chain>("&a [*a]", with_max_depth(16)).unwrap_err();
    assert_eq!(depth_breach(&err), Some(17), "got {err:?}");
}

/// Transparent chains through the strong anchor wrappers read no YAML event either.
#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct RcChain(#[allow(dead_code)] serde_saphyr::RcAnchor<Option<RcChain>>);

#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct ArcChain(#[allow(dead_code)] serde_saphyr::ArcAnchor<Option<ArcChain>>);

#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct RcRecursiveChain(#[allow(dead_code)] serde_saphyr::RcRecursive<Option<RcRecursiveChain>>);

#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct ArcRecursiveChain(#[allow(dead_code)] serde_saphyr::ArcRecursive<Option<ArcRecursiveChain>>);

fn assert_depth_breach<T: serde::de::DeserializeOwned>(yaml: &str) {
    let (depth, reported) = depth_breach_and_report::<T>(yaml, 16);
    assert_eq!(depth, Some(17), "{yaml}");
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 17 })));
}

#[test]
fn a_self_nesting_anchor_wrapper_stops_at_max_depth() {
    // Without a depth charge these re-enter the same scalar until the stack overflows.
    for yaml in ["1", "&a 1"] {
        assert_depth_breach::<RcChain>(yaml);
        assert_depth_breach::<ArcChain>(yaml);
        assert_depth_breach::<RcRecursiveChain>(yaml);
        assert_depth_breach::<ArcRecursiveChain>(yaml);
    }
}

#[test]
fn nested_newtypes_within_max_depth_still_parse() {
    let value: Outer = serde_saphyr::from_str_with_options("7", with_max_depth(2)).unwrap();
    assert_eq!(value, Outer(Inner(7)));

    let err = serde_saphyr::from_str_with_options::<Outer>("7", with_max_depth(1)).unwrap_err();
    assert_eq!(depth_breach(&err), Some(2), "got {err:?}");
}

/// Deserialize `yaml` as `T` with a budget-report callback; return the error's depth
/// and the breach the report recorded.
fn depth_breach_and_report<T: serde::de::DeserializeOwned>(
    yaml: &str,
    max_depth: usize,
) -> (Option<usize>, Option<BudgetBreach>) {
    let observed = std::rc::Rc::new(std::cell::RefCell::new(None));
    let observed_by_callback = std::rc::Rc::clone(&observed);
    let options = with_max_depth(max_depth).with_budget_report(move |report| {
        *observed_by_callback.borrow_mut() = report.breached;
    });

    let err = match serde_saphyr::from_str_with_options::<T>(yaml, options) {
        Ok(_) => panic!("expected a depth budget error"),
        Err(err) => err,
    };
    let reported = observed.borrow_mut().take();
    (depth_breach(&err), reported)
}

/// The newtype level that the parser never counts.
#[derive(Debug, Deserialize)]
struct W(#[allow(dead_code)] Vec<u8>);

#[derive(Debug, Deserialize)]
struct W2(#[allow(dead_code)] W);

#[derive(Debug, Deserialize)]
struct Item {
    #[allow(dead_code)]
    v: W2,
}

#[derive(Debug, Deserialize)]
struct Doc {
    #[allow(dead_code)]
    item: Item,
}

#[test]
fn newtype_depth_breach_is_in_budget_report() {
    let (depth, reported) = depth_breach_and_report::<Outer>("7", 1);
    assert_eq!(depth, Some(2));
    assert!(
        matches!(reported, Some(BudgetBreach::Depth { depth: 2 })),
        "got {reported:?}"
    );
}

#[test]
fn newtype_carried_sequence_depth_breach_is_in_budget_report() {
    // The parser sees depth 1; the sequence inside `W` is level 2 for the deserializer.
    let (depth, reported) = depth_breach_and_report::<W>("[1]", 1);
    assert_eq!(depth, Some(2));
    assert!(
        matches!(reported, Some(BudgetBreach::Depth { depth: 2 })),
        "got {reported:?}"
    );
}

#[test]
fn merged_newtype_depth_breach_is_in_budget_report() {
    // Doc + Item + W2 + W + Vec reaches deserializer depth 5.
    // The merged value must still deserialize when that depth is permitted.
    let yaml = "base: &b {v: [1]}\nitem:\n  <<: *b\n";
    let doc: Doc = serde_saphyr::from_str_with_options(yaml, with_max_depth(5)).unwrap();
    assert_eq!(doc.item.v.0.0, vec![1]);

    let (depth, reported) = depth_breach_and_report::<Doc>(yaml, 4);
    assert_eq!(depth, Some(5));
    assert!(
        matches!(reported, Some(BudgetBreach::Depth { depth: 5 })),
        "got {reported:?}"
    );
}

#[test]
fn streaming_reader_stops_after_a_depth_breach() {
    // A depth breach is recorded in the budget, so the reader ends instead of
    // recovering at the next document, as it does for parser-level budget breaches.
    let mut reader = std::io::Cursor::new(b"7\n---\n8\n".to_vec());
    let reports = std::rc::Rc::new(std::cell::Cell::new(0));
    let capture = std::rc::Rc::clone(&reports);
    let options = with_max_depth(1).with_budget_report(move |report| {
        assert!(matches!(
            report.breached,
            Some(BudgetBreach::Depth { depth: 2 })
        ));
        capture.set(capture.get() + 1);
    });
    let mut iter = serde_saphyr::read_with_options::<_, Outer>(&mut reader, options);

    let first = iter.next().expect("expected first result");
    let err = first.expect_err("first document should fail");
    assert_eq!(depth_breach(&err), Some(2), "got {err:?}");
    assert_eq!(
        reports.get(),
        1,
        "a terminal breach immediately delivers its report"
    );
    assert!(
        iter.next().is_none(),
        "iterator should stop after the depth breach"
    );
}

#[test]
fn sibling_newtypes_do_not_add_up() {
    let yaml = format!("[{}]", vec!["1"; 100].join(", "));
    let values: Vec<Inner> = serde_saphyr::from_str_with_options(&yaml, with_max_depth(2)).unwrap();
    assert_eq!(values.len(), 100);
}

#[test]
fn flattened_spanned_scalar_charges_each_newtype_against_the_depth_budget() {
    use serde_saphyr::{Spanned, from_str_with_options};

    // One finite link of Chain. A missing depth check fails this test safely.
    #[derive(Debug, Deserialize)]
    struct Link(Option<Box<Inner>>);

    #[derive(Debug, Deserialize)]
    struct Fields {
        item: Spanned<Link>,
    }

    #[derive(Debug, Deserialize)]
    struct Flat {
        #[serde(flatten)]
        fields: Fields,
    }

    // The YAML mapping, Link and Inner each consume one level.
    let yaml = "item: 7\n";
    let flat: Flat = from_str_with_options(yaml, with_max_depth(3)).unwrap();
    assert_eq!(flat.fields.item.value.0.as_deref(), Some(&Inner(7)));

    let (depth, reported) = depth_breach_and_report::<Flat>(yaml, 2);
    assert_eq!(depth, Some(3));
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 3 })));
}

#[test]
fn untagged_fallback_cannot_hide_a_spanned_depth_breach() {
    use serde_saphyr::{Spanned, from_str_with_options};

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum Choice {
        Wrapped(Spanned<Outer>),
        Plain(u32),
    }

    let (depth, reported) = depth_breach_and_report::<Choice>("7", 1);
    assert_eq!(depth, Some(2));
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 2 })));

    // A previous breach must not leak into a later read on the same thread.
    let choice: Choice = from_str_with_options("7", with_max_depth(2)).unwrap();
    assert!(matches!(choice, Choice::Wrapped(value) if value.value == Outer(Inner(7))));
}

#[test]
fn buffered_spanned_map_charges_newtype_keys_in_every_position() {
    use serde_saphyr::{Spanned, from_str_with_options};
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
    struct Key(u32);

    #[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
    struct Wrapped(Key);

    #[derive(Deserialize)]
    struct Flat {
        #[serde(flatten)]
        fields: BTreeMap<String, Spanned<BTreeMap<Wrapped, u8>>>,
    }

    let yaml = "item: {7: 1, 8: 2}\n";
    let flat: Flat = from_str_with_options(yaml, with_max_depth(4)).unwrap();
    let map = &flat.fields["item"].value;
    assert_eq!(map[&Wrapped(Key(7))], 1);
    assert_eq!(map[&Wrapped(Key(8))], 2);

    let (depth, reported) = depth_breach_and_report::<Flat>(yaml, 3);
    assert_eq!(depth, Some(4));
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 4 })));
}

#[test]
fn nested_json_read_does_not_consume_the_yaml_budget() {
    use serde_saphyr::{Spanned, with_deserializer_from_str_with_options};

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Json {
        Number(Spanned<Outer>),
    }

    let result = with_deserializer_from_str_with_options("3", with_max_depth(1), |de| {
        let Json::Number(value) = serde_json::from_str("7").unwrap();
        assert_eq!(value.value, Outer(Inner(7)));
        u32::deserialize(de)
    });
    assert_eq!(result.unwrap(), 3);
}

#[test]
fn buffered_recursive_newtype_can_terminate_at_none() {
    use serde_saphyr::{Spanned, from_str_with_options};

    #[derive(Deserialize)]
    struct Fields {
        item: Spanned<Chain>,
    }

    #[derive(Deserialize)]
    struct Flat {
        #[serde(flatten)]
        fields: Fields,
    }

    // Only the null case is run. It exercises recursive type instantiation
    // without depending on the depth check to terminate recursion.
    let flat: Flat = from_str_with_options("item: ~", with_max_depth(2)).unwrap();
    let Chain(next) = flat.fields.item.value;
    assert!(next.is_none());
}
