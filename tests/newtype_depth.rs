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

#[test]
fn flattened_spanned_field_charges_its_newtypes_against_the_depth_budget() {
    use serde_saphyr::{Spanned, from_str_with_options};
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Limits {
        retries: u32,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Wrapped(Limits);

    #[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
    struct Name(String);

    // The flattened field itself is the wrapper, so Serde hands it the deserializer
    // for flattened fields rather than a buffered value.
    #[derive(Debug, Deserialize)]
    struct FlatStruct {
        #[serde(flatten)]
        limits: Spanned<Wrapped>,
    }

    #[derive(Debug, Deserialize)]
    struct FlatOption {
        #[serde(flatten)]
        limits: Spanned<Option<Wrapped>>,
    }

    #[derive(Debug, Deserialize)]
    struct FlatMap {
        #[serde(flatten)]
        rest: Spanned<BTreeMap<Name, u32>>,
    }

    // The YAML mapping and Wrapped each consume one level.
    let yaml = "retries: 3\n";
    let flat: FlatStruct = from_str_with_options(yaml, with_max_depth(2)).unwrap();
    assert_eq!(flat.limits.value, Wrapped(Limits { retries: 3 }));
    let (depth, reported) = depth_breach_and_report::<FlatStruct>(yaml, 1);
    assert_eq!(depth, Some(2));
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 2 })));

    // Serde turns an error under a flattened option into None. The breach must survive.
    let flat: FlatOption = from_str_with_options(yaml, with_max_depth(2)).unwrap();
    assert_eq!(flat.limits.value, Some(Wrapped(Limits { retries: 3 })));
    let (depth, reported) = depth_breach_and_report::<FlatOption>(yaml, 1);
    assert_eq!(depth, Some(2));
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 2 })));

    // A flattened map shares the level of the YAML mapping, so only Name adds one.
    let flat: FlatMap = from_str_with_options(yaml, with_max_depth(2)).unwrap();
    assert_eq!(flat.rest.value[&Name("retries".to_owned())], 3);
    let (depth, reported) = depth_breach_and_report::<FlatMap>(yaml, 1);
    assert_eq!(depth, Some(2));
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 2 })));
}

#[test]
fn buffered_spanned_value_counts_from_its_enclosing_sequence_or_newtype() {
    use serde_saphyr::{Spanned, from_str_with_options};

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Choice {
        Wrapped(Spanned<Outer>),
    }

    #[derive(Debug, Deserialize)]
    struct Top(Choice);

    // The sequence, Outer and Inner each consume one level.
    let yaml = "- 7\n";
    let items: Vec<Choice> = from_str_with_options(yaml, with_max_depth(3)).unwrap();
    assert!(matches!(&items[..], [Choice::Wrapped(value)] if value.value == Outer(Inner(7))));
    let (depth, reported) = depth_breach_and_report::<Vec<Choice>>(yaml, 2);
    assert_eq!(depth, Some(3));
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 3 })));

    // So do Top, Outer and Inner.
    let Top(Choice::Wrapped(value)) = from_str_with_options("7", with_max_depth(3)).unwrap();
    assert_eq!(value.value, Outer(Inner(7)));
    let (depth, reported) = depth_breach_and_report::<Top>("7", 2);
    assert_eq!(depth, Some(3));
    assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 3 })));
}

#[test]
fn nested_yaml_read_starts_from_its_own_depth() {
    use serde::de::Error as _;
    use serde_saphyr::{Spanned, from_str_with_options};

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Choice {
        Wrapped(Spanned<Outer>),
    }

    /// Reads a second YAML document while the first one is inside two sequences.
    struct Embedded(Choice);

    impl<'de> Deserialize<'de> for Embedded {
        fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            let yaml = String::deserialize(de)?;
            // Outer and Inner use up the whole budget of the second document.
            from_str_with_options(&yaml, with_max_depth(2))
                .map(Embedded)
                .map_err(D::Error::custom)
        }
    }

    let items: Vec<Vec<Embedded>> = from_str_with_options("- - '7'\n", with_max_depth(8)).unwrap();
    let Embedded(Choice::Wrapped(value)) = &items[0][0];
    assert_eq!(value.value, Outer(Inner(7)));
}

#[test]
fn buffered_newtype_charges_the_collection_it_contains() {
    use serde_saphyr::{Spanned, from_str_with_options};
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize)]
    struct Map(BTreeMap<u8, u8>);

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Buffered {
        Sequence(Spanned<W>),
        Mapping(Spanned<Map>),
    }

    // Serde finishes buffering the collection before it asks for the newtype.
    // The parser sees one level, but replay enters the collection at level two.
    for yaml in ["[1]", "{1: 2}"] {
        let parsed: Buffered = from_str_with_options(yaml, with_max_depth(2)).unwrap();
        match parsed {
            Buffered::Sequence(value) => assert_eq!(value.value.0, vec![1]),
            Buffered::Mapping(value) => assert_eq!(value.value.0[&1], 2),
        }
        let (depth, reported) = depth_breach_and_report::<Buffered>(yaml, 1);
        assert_eq!(depth, Some(2));
        assert!(matches!(reported, Some(BudgetBreach::Depth { depth: 2 })));
    }
}

#[test]
fn trying_a_collection_against_a_scalar_does_not_spend_depth() {
    use serde_saphyr::{Spanned, from_str_with_options};

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Choice {
        Sequence(Spanned<Vec<u32>>),
        Mapping(Spanned<std::collections::BTreeMap<u32, u32>>),
        Scalar(u32),
    }

    // The enclosing sequence has already used the whole budget.
    let values: Vec<Choice> = from_str_with_options("[7]", with_max_depth(1)).unwrap();
    match &values[0] {
        Choice::Scalar(value) => assert_eq!(*value, 7),
        Choice::Sequence(seq) => panic!("unexpected sequence {seq:?}"),
        Choice::Mapping(map) => panic!("unexpected map {map:?}"),
    }
}

// Model both recursive shapes with a finite visitor. If the check regresses
// the 129th request ends in a successful read instead of a stack overflow.
#[derive(Debug)]
struct Requests<const NEWTYPE: bool, const N: u8>(u8);

impl<const NEWTYPE: bool, const N: u8> Requests<NEWTYPE, N> {
    fn read<'de, D: serde::Deserializer<'de>>(self, de: D) -> Result<Self, D::Error> {
        if self.0 == 0 {
            return u32::deserialize(de).map(|_| self);
        }
        let next = Self(self.0 - 1);
        if NEWTYPE {
            de.deserialize_newtype_struct("Link", next)
        } else {
            de.deserialize_option(next)
        }
    }
}

impl<'de, const NEWTYPE: bool, const N: u8> serde::de::Visitor<'de> for Requests<NEWTYPE, N> {
    type Value = Self;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a wrapped number")
    }

    fn visit_some<D: serde::Deserializer<'de>>(self, de: D) -> Result<Self, D::Error> {
        self.read(de)
    }

    fn visit_newtype_struct<D>(self, de: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        self.read(de)
    }
}

impl<'de, const NEWTYPE: bool, const N: u8> Deserialize<'de> for Requests<NEWTYPE, N> {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        Self(N).read(de)
    }
}

#[test]
fn repeated_wrappers_on_one_buffered_node_are_bounded_even_when_erased() {
    use serde::de::Error as _;
    use serde_saphyr::{Spanned, with_deserializer_from_str};
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize)]
    struct Flat<T> {
        #[serde(flatten)]
        _items: BTreeMap<String, Spanned<T>>,
    }

    let yaml = "item: 7\n";
    serde_saphyr::from_str::<Flat<Requests<false, 128>>>(yaml).unwrap();
    let some = serde_saphyr::from_str::<Flat<Requests<false, 129>>>(yaml).unwrap_err();
    let erased = with_deserializer_from_str(yaml, |de| {
        erased_serde::deserialize::<Flat<Requests<true, 129>>>(
            &mut <dyn erased_serde::Deserializer>::erase(de),
        )
        .map_err(|err| Error::custom(err.to_string()))
    })
    .unwrap_err();
    for error in [some, erased] {
        assert!(error.to_string().contains("too many wrappers"), "{error:?}");
    }
}

#[test]
fn json_newtypes_keep_the_same_wrapper_limit() {
    use serde_saphyr::Spanned;

    serde_json::from_str::<Spanned<Requests<true, 128>>>("7").unwrap();
    let err = serde_json::from_str::<Spanned<Requests<true, 129>>>("7").unwrap_err();
    assert!(err.to_string().contains("too many wrappers"), "{err:?}");

    // Some and newtype hand-backs must share the same counter.
    let err = serde_json::from_str::<Spanned<Option<Requests<true, 128>>>>("7").unwrap_err();
    assert!(err.to_string().contains("too many wrappers"), "{err:?}");

    // A real recursive chain still terminates when the input is null.
    let parsed: Spanned<Chain> = serde_json::from_str("null").unwrap();
    assert!(parsed.value.0.is_none());
}

#[test]
fn a_flattened_option_cannot_hide_wrapper_exhaustion() {
    use serde::de::Error as _;
    use serde_saphyr::{Spanned, from_str_with_options, with_deserializer_from_str};

    // One flattened Option and 128 newtypes exceed the cap by one. Serde
    // normally turns a failed read of the inner value into a successful None.
    #[derive(Debug, Deserialize)]
    #[serde(transparent)]
    struct Nested(#[allow(dead_code)] Option<Requests<true, 128>>);

    #[derive(Debug, Deserialize)]
    struct Flat {
        #[serde(flatten)]
        _item: Spanned<Nested>,
    }

    let yaml = "item: 7\n";
    let unlimited = serde_saphyr::options! { budget: None };
    let erased = with_deserializer_from_str(yaml, |de| {
        erased_serde::deserialize::<Flat>(&mut <dyn erased_serde::Deserializer>::erase(de))
            .map_err(|err| Error::custom(err.to_string()))
    })
    .unwrap_err();
    for err in [
        from_str_with_options::<Flat>(yaml, with_max_depth(256)).unwrap_err(),
        from_str_with_options::<Flat>(yaml, unlimited).unwrap_err(),
        erased,
    ] {
        assert_eq!(depth_breach(&err), None);
        assert!(err.to_string().contains("too many wrappers"), "{err:?}");
    }
    let err = serde_json::from_str::<Flat>(r#"{"item":7}"#).unwrap_err();
    assert!(err.to_string().contains("too many wrappers"), "{err:?}");
}

#[test]
fn buffered_crate_wrappers_do_not_spend_depth() {
    use serde_saphyr::{RcAnchor, Spanned, from_str_with_options};
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize)]
    struct Port(Spanned<u16>);

    #[derive(Debug, Deserialize)]
    struct Shared(RcAnchor<u16>);

    #[derive(Debug, Deserialize)]
    struct Live<T> {
        item: Spanned<T>,
    }

    #[derive(Debug, Deserialize)]
    struct Flat<T> {
        #[serde(flatten)]
        items: BTreeMap<String, Spanned<T>>,
    }

    // The mapping and the newtype take one level each, live as well as buffered.
    let yaml = "item: 7\n";
    let live: Live<Port> = from_str_with_options(yaml, with_max_depth(2)).unwrap();
    assert_eq!(live.item.value.0.value, 7);
    let flat: Flat<Port> = from_str_with_options(yaml, with_max_depth(2)).unwrap();
    assert_eq!(flat.items["item"].value.0.value, 7);
    let live: Live<Shared> = from_str_with_options(yaml, with_max_depth(2)).unwrap();
    assert_eq!(*live.item.value.0.0, 7);
    let flat: Flat<Shared> = from_str_with_options(yaml, with_max_depth(2)).unwrap();
    assert_eq!(*flat.items["item"].value.0.0, 7);

    // Only the first strong anchor of a given kind is free on this node.
    type Repeated = RcAnchor<RcAnchor<u16>>;
    assert_eq!(
        depth_breach_and_report::<Live<Repeated>>(yaml, 1).0,
        Some(2)
    );
    assert_eq!(
        depth_breach_and_report::<Flat<Repeated>>(yaml, 1).0,
        Some(2)
    );

    // A user-defined newtype can share the prefix without being a wrapper.
    #[derive(Debug, Deserialize)]
    #[serde(rename = "__yaml_custom")]
    struct Custom(u16);

    assert_eq!(depth_breach_and_report::<Live<Custom>>(yaml, 1).0, Some(2));
    assert_eq!(depth_breach_and_report::<Flat<Custom>>(yaml, 1).0, Some(2));
    let flat: Flat<Custom> = from_str_with_options(yaml, with_max_depth(2)).unwrap();
    assert_eq!(flat.items["item"].value.0, 7);
}
