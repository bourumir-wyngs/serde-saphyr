#![cfg(all(feature = "serialize", feature = "deserialize"))]
#![cfg(feature = "comments")]
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

use serde_saphyr::{
    CommentPosition, Commented, FlowMap, FlowSeq, RcAnchor, Serializer, Spanned, ser_options,
    to_string, to_string_with_options,
};

#[test]
fn commented_scalar_block_style() {
    let y = to_string(&Commented(42, "answer".to_string())).unwrap();
    assert_eq!(y, "42 # answer\n");
}

#[test]
fn commented_scalar_as_map_value_inline() {
    #[derive(Serialize)]
    struct Wrap {
        k: Commented<i32>,
    }
    let v = Wrap {
        k: Commented(5, "hi".into()),
    };
    let y = to_string(&v).unwrap();
    assert_eq!(y, "k: 5 # hi\n");
}

#[test]
fn commented_scalar_suppressed_in_flow_seq() {
    let seq = FlowSeq(vec![
        Commented(1, "a".to_string()),
        Commented(2, String::new()),
    ]);
    let y = to_string(&seq).unwrap();
    // Comments are suppressed in flow contexts
    assert_eq!(y, "[1, 2]\n");
}

#[test]
fn commented_scalar_suppressed_in_flow_map_value() {
    let mut m: HashMap<&str, Commented<i32>> = HashMap::new();
    m.insert("a", Commented(1, "x".into()));
    m.insert("b", Commented(2, "y".into()));
    let y = to_string(&FlowMap(m)).unwrap();
    // No comments inside flow mapping
    // HashMap iteration order is undefined; parse back to verify structurally and check absence of '#'
    assert!(y.starts_with('{') && y.ends_with("}\n"));
    assert!(!y.contains('#'));
}

#[test]
fn commented_complex_values() {
    let y = to_string(&Commented(vec![1, 2], "ignored".into())).unwrap();
    assert_eq!(y, "- 1\n- 2\n");
}

#[test]
fn commented_block_map_ignores_comment() {
    let mut map = BTreeMap::new();
    map.insert("a", 1);
    map.insert("b", 2);

    let y = to_string(&Commented(map, "note".into())).unwrap();

    assert_eq!(y, "a: 1\nb: 2\n");
}

#[test]
fn commented_scalar_block_style_above() {
    let y = to_string_with_options(
        &Commented(42, "answer".to_string()),
        ser_options! { comment_position: CommentPosition::Above },
    )
    .unwrap();
    assert_eq!(y, "# answer\n42\n");
}

#[test]
fn commented_scalar_as_map_value_above() {
    #[derive(Serialize)]
    struct Wrap {
        k: Commented<i32>,
    }

    let y = to_string_with_options(
        &Wrap {
            k: Commented(5, "hi".into()),
        },
        ser_options! { comment_position: CommentPosition::Above },
    )
    .unwrap();
    assert_eq!(y, "k:\n  # hi\n  5\n");
}

#[test]
fn commented_scalar_as_seq_item_above() {
    let y = to_string_with_options(
        &vec![Commented(5, "hi".into())],
        ser_options! { comment_position: CommentPosition::Above },
    )
    .unwrap();
    assert_eq!(y, "- \n  # hi\n  5\n");
}

#[test]
fn commented_complex_value_above() {
    let y = to_string_with_options(
        &Commented(vec![1, 2], "items".into()),
        ser_options! { comment_position: CommentPosition::Above },
    )
    .unwrap();
    assert_eq!(y, "# items\n- 1\n- 2\n");
}

#[test]
fn commented_block_scalars_as_seq_items_above() {
    let long = "word ".repeat(20) + "end";
    let items = vec![
        Commented("first\nsecond".to_string(), "multiline".into()),
        Commented("  indented\nsecond\n".to_string(), "leading spaces".into()),
        Commented(long.clone(), "long".into()),
        Commented("short".to_string(), "plain".into()),
    ];
    let y = to_string_with_options(
        &items,
        ser_options! { comment_position: CommentPosition::Above },
    )
    .unwrap();
    assert!(
        y.starts_with(
            "- \n  # multiline\n  |-\n    first\n    second\n\
             - \n  # leading spaces\n  |4\n      indented\n    second\n\
             - \n  # long\n  >-\n    word word"
        ),
        "{y}"
    );
    let back: Vec<String> = serde_saphyr::from_str(&y).unwrap();
    let expected: Vec<String> = items.into_iter().map(|item| item.0).collect();
    assert_eq!(back, expected, "{y}");
}

#[test]
fn commented_block_scalar_as_map_value_above() {
    let above = |text: &str| {
        let map = BTreeMap::from([("k", Commented(text.to_string(), "note".into()))]);
        to_string_with_options(
            &map,
            ser_options! { comment_position: CommentPosition::Above },
        )
        .unwrap()
    };
    assert_eq!(above("a\nb"), "k:\n  # note\n  |-\n    a\n    b\n");
    // The indicator counts from the column of `k`, not from the column of `|`.
    assert_eq!(above("  a\nb"), "k:\n  # note\n  |4-\n      a\n    b\n");
}

#[test]
fn commented_nested_enum_variants_above() {
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    enum Shape {
        Named(String),
        Sized { width: u32 },
        Inner(Box<Shape>),
    }

    let shapes = [
        Shape::Named("  a\nb".into()),
        Shape::Sized { width: 1 },
        Shape::Inner(Box::new(Shape::Inner(Box::new(Shape::Named("x".into()))))),
    ];
    for indent_step in [1, 2, 3, 4, 8] {
        for shape in &shapes {
            let options = ser_options! {
                comment_position: CommentPosition::Above,
                indent_step: indent_step,
            };
            let commented = Commented(shape.clone(), "note".to_string());

            let map = BTreeMap::from([("k".to_string(), commented.clone())]);
            let y = to_string_with_options(&map, options.clone()).unwrap();
            let back: BTreeMap<String, Shape> = serde_saphyr::from_str(&y).unwrap();
            assert_eq!(&back["k"], shape, "{y}");

            let y = to_string_with_options(&vec![commented], options).unwrap();
            let back: Vec<Shape> = serde_saphyr::from_str(&y).unwrap();
            assert_eq!(&back[0], shape, "{y}");
        }
    }
}

#[test]
fn commented_strings_above_round_trip_in_nested_collections() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Entry<T> {
        first: T,
        second: T,
        nested: BTreeMap<String, Vec<T>>,
    }
    fn entry<T: Clone>(value: &T) -> Entry<T> {
        Entry {
            first: value.clone(),
            second: value.clone(),
            nested: BTreeMap::from([("list".to_string(), vec![value.clone(), value.clone()])]),
        }
    }

    for text in ["plain", "a\nb", "  a\nb\n", "a\n\n", "\n a"] {
        for indent_step in [1, 2, 3, 4, 5, 8, 10] {
            for compact_list_indent in [true, false] {
                let options = ser_options! {
                    comment_position: CommentPosition::Above,
                    indent_step: indent_step,
                    compact_list_indent: compact_list_indent,
                };
                // Two comments in a row belong to the same value.
                let commented = Commented(
                    Commented(text.to_string(), "inner".to_string()),
                    "outer".to_string(),
                );
                let y = to_string_with_options(&vec![entry(&commented)], options).unwrap();
                let back: Vec<Entry<String>> =
                    serde_saphyr::from_str(&y).unwrap_or_else(|err| panic!("{err}\n{y}"));
                assert_eq!(back, [entry(&text.to_string())], "{y}");
            }
        }
    }
}

#[test]
fn commented_value_of_composite_key_above() {
    let map = BTreeMap::from([(vec![1, 2], Commented(vec![3, 4], "note".to_string()))]);
    let y = to_string_with_options(
        &map,
        ser_options! { comment_position: CommentPosition::Above },
    )
    .unwrap();
    assert_eq!(y, "? - 1\n  - 2\n:\n  # note\n  - 3\n  - 4\n");
    let back: BTreeMap<Vec<i32>, Vec<i32>> = serde_saphyr::from_str(&y).unwrap();
    assert_eq!(back, BTreeMap::from([(vec![1, 2], vec![3, 4])]));
}

// A value can end without writing anything after its comment. The column saved for that value must
// not affect the next value written with the same serializer.
#[test]
fn comment_above_failed_value_does_not_affect_next_value() {
    struct Failing;
    impl Serialize for Failing {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("value failed"))
        }
    }

    let mut out = String::new();
    let options = ser_options! { comment_position: CommentPosition::Above };
    let mut serializer = Serializer::with_options(&mut out, options).unwrap();
    let nested = vec![vec![vec![Commented(Failing, "note".to_string())]]];
    let err = nested.serialize(&mut serializer).unwrap_err();
    assert!(err.to_string().contains("value failed"), "{err}");
    "  a\nb".serialize(&mut serializer).unwrap();
    assert_eq!(out, "- - - \n      # note\n|2-\n    a\n  b\n");
}

#[test]
#[allow(deprecated)]
fn comment_above_empty_collection_does_not_affect_next_value() {
    let mut out = String::new();
    let options = ser_options! {
        comment_position: CommentPosition::Above,
        empty_as_braces: false,
    };
    let mut serializer = Serializer::with_options(&mut out, options).unwrap();
    let nested = vec![vec![vec![Commented(Vec::<i32>::new(), "note".to_string())]]];
    nested.serialize(&mut serializer).unwrap();
    "  a\nb".serialize(&mut serializer).unwrap();
    assert_eq!(out, "- - - \n      # note\n\n|2-\n    a\n  b\n");
}

#[test]
fn commented_newlines_are_sanitized() {
    let y = to_string(&Commented(7, "line1\nline2".into())).unwrap();
    assert_eq!(y, "7 # line1 line2\n");
}

#[test]
fn commented_carriage_returns_are_sanitized() {
    let y = to_string(&Commented(7, "line1\rline2".into())).unwrap();
    assert_eq!(y, "7 # line1 line2\n");
}

#[test]
fn commented_above_sanitizes_newlines() {
    let y = to_string_with_options(
        &Commented(7, "line1\nline2".into()),
        ser_options! { comment_position: CommentPosition::Above },
    )
    .unwrap();
    assert_eq!(y, "# line1 line2\n7\n");
}

/// Comments cannot be escaped: characters a YAML comment may not contain (control characters,
/// BOM, U+FFFE/U+FFFF) are replaced like line breaks, so the output always parses.
#[test]
fn commented_non_printable_characters_are_sanitized() {
    let specials = [
        '\0', '\u{1}', '\u{7}', '\u{1b}', '\u{7f}', '\u{9f}', '\u{feff}', '\u{ffff}',
    ];
    for position in [CommentPosition::Inline, CommentPosition::Above] {
        for ch in specials {
            let options = ser_options! { comment_position: position };
            let y = to_string_with_options(&Commented(7, format!("a{ch}b")), options).unwrap();
            assert!(y.contains("a b"), "{ch:?}: {y:?}");
            let back: i32 = serde_saphyr::from_str(&y).unwrap();
            assert_eq!(back, 7, "{ch:?}: {y:?}");
        }
    }
    // Tab is printable and stays.
    let y = to_string(&Commented(7, "a\tb".into())).unwrap();
    assert_eq!(y, "7 # a\tb\n");
}

#[test]
fn commented_scalar_suppressed_in_flow_seq_above() {
    let seq = FlowSeq(vec![
        Commented(1, "a".to_string()),
        Commented(2, String::new()),
    ]);
    let y = to_string_with_options(
        &seq,
        ser_options! { comment_position: CommentPosition::Above },
    )
    .unwrap();
    assert_eq!(y, "[1, 2]\n");
}

#[test]
fn commented_deserialize_captures_inline_comment_and_keeps_value() {
    let input = "5 # whatever\n";
    let v: Commented<i32> = serde_saphyr::from_str(input).unwrap();
    assert_eq!(v.0, 5);
    assert_eq!(v.1, "whatever");

    let v3: Commented<i32> = serde_saphyr::from_str("# root\n5\n").unwrap();
    assert_eq!(v3, Commented(5, "root".to_string()));

    // Also round-trip without comment in input
    let v2: Commented<i32> = serde_saphyr::from_str("5\n").unwrap();
    assert_eq!(v2.0, 5);
    assert!(v2.1.is_empty());
}

#[test]
fn commented_deserialize_preserves_empty_comment_lines() {
    let input = "\
# First paragraph.
#
# Second paragraph.
#
#
# Third paragraph.
k: 5
";
    let value: BTreeMap<String, Commented<i32>> = serde_saphyr::from_str(input).unwrap();
    assert_eq!(
        value["k"],
        Commented(
            5,
            "First paragraph.\n\nSecond paragraph.\n\n\nThird paragraph.".into()
        )
    );
}

#[test]
fn commented_deserialize_from_reader_trims_owned_comment_text() {
    let input = b"5 #   whatever   \n";
    let value: Commented<i32> =
        serde_saphyr::from_reader(std::io::Cursor::new(&input[..])).unwrap();

    assert_eq!(value, Commented(5, "whatever".to_owned()));
}

#[test]
fn emit_comments_false_disables_capture_for_string_and_reader_inputs() {
    let input = "# leading\n5 # trailing\n";

    let from_string: Commented<i32> =
        serde_saphyr::from_str_with_options(input, serde_saphyr::options! { emit_comments: false })
            .unwrap();
    assert_eq!(from_string, Commented(5, String::new()));

    let from_reader: Commented<i32> = serde_saphyr::from_reader_with_options(
        std::io::Cursor::new(input.as_bytes()),
        serde_saphyr::options! { emit_comments: false },
    )
    .unwrap();
    assert_eq!(from_reader, Commented(5, String::new()));
}

#[test]
fn commented_deserialize_captures_comments_around_mapping_fields() {
    use serde_saphyr::{DuplicateKeyPolicy, from_str_with_options, options};

    #[derive(Debug, Deserialize, PartialEq)]
    struct Wrap {
        first: Commented<i32>,
        second: Commented<i32>,
        third: Commented<i32>,
    }

    let input = "\
# first field
first: 1
second:
  # second value
  2
third: # third separator
  3
";
    // LastWins replays struct fields instead of reading their values live.
    for policy in [DuplicateKeyPolicy::Error, DuplicateKeyPolicy::LastWins] {
        let value: Wrap =
            from_str_with_options(input, options! { duplicate_keys: policy }).unwrap();
        assert_eq!(value.first, Commented(1, "first field".to_string()));
        assert_eq!(value.second, Commented(2, "second value".to_string()));
        assert_eq!(value.third, Commented(3, "third separator".to_string()));
    }
}

#[test]
fn alias_comments_and_locations_survive_live_and_buffered_mapping_values() {
    use serde_saphyr::{DuplicateKeyPolicy, from_str_with_options, options};

    #[derive(Deserialize)]
    struct Doc {
        base: u8,
        copy: Spanned<Commented<u8>>,
        next: Commented<u8>,
    }

    let yaml = "base: &n 7\n# key\ncopy: # separator\n  # value\n  *n\nnext: 9\n";
    for policy in [DuplicateKeyPolicy::Error, DuplicateKeyPolicy::LastWins] {
        let opts = || options! { duplicate_keys: policy };
        let direct: Doc = from_str_with_options(yaml, opts()).unwrap();
        let reader: Doc = serde_saphyr::from_reader_with_options(yaml.as_bytes(), opts()).unwrap();
        for doc in [direct, reader] {
            assert_eq!(doc.base, 7);
            assert_eq!(doc.copy.value, Commented(7, "key\nseparator\nvalue".into()));
            assert_eq!(doc.copy.defined.line(), 1);
            assert_eq!(doc.copy.referenced.line(), 5);
            assert_eq!(doc.next, Commented(9, String::new()));
        }
    }
}

#[test]
fn unwrapped_flow_map_appends_first_key_comments_to_inherited_comments() {
    let yaml = "# above map\n{\n  # above key\n  a: 1, b: 2\n}\n";
    let map: BTreeMap<String, Commented<u8>> = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(map["a"], Commented(1, "above map\nabove key".into()));
    assert_eq!(map["b"], Commented(2, String::new()));
}

#[test]
fn skipping_a_duplicate_keeps_comments_after_implicit_collection_ends() {
    use serde_saphyr::{DuplicateKeyPolicy, from_str_with_options, options};

    let yaml = "a: 1\na: # skipped\n  - x: 2\n    # discarded\n    y: 3\n# keep\nb: 4\nc: 5\n";
    let opts = options! { duplicate_keys: DuplicateKeyPolicy::FirstWins };
    let map: BTreeMap<String, Commented<u8>> = from_str_with_options(yaml, opts).unwrap();
    assert_eq!(map["a"], Commented(1, String::new()));
    assert_eq!(map["b"], Commented(4, "keep".into()));
    assert_eq!(map["c"], Commented(5, String::new()));
}

#[test]
fn commented_deserialize_inside_spanned_preserves_field_comment() {
    #[derive(Debug, Deserialize)]
    struct Wrap {
        x: Spanned<Commented<i32>>,
    }

    for yaml in ["# note\nx: 1\n", "x: # note\n  1\n", "x:\n  # note\n  1\n"] {
        let value: Wrap = serde_saphyr::from_str(yaml).unwrap();

        assert_eq!(value.x.value, Commented(1, "note".to_string()));
    }
}

#[test]
fn commented_deserialize_captures_sequence_item_comments_without_leaking() {
    let input = "- 1 # one\n- 2 # two\n- 3\n";
    let value: Vec<Commented<i32>> = serde_saphyr::from_str(input).unwrap();

    assert_eq!(value[0], Commented(1, "one".to_string()));
    assert_eq!(value[1], Commented(2, "two".to_string()));
    assert_eq!(value[2], Commented(3, String::new()));
}

#[test]
fn commented_deserialize_captures_sequence_dash_comment_before_value() {
    let input = "- # one\n  1\n- # two\n  2\n";
    let value: Vec<Commented<i32>> = serde_saphyr::from_str(input).unwrap();

    assert_eq!(value[0], Commented(1, "one".to_string()));
    assert_eq!(value[1], Commented(2, "two".to_string()));
}

#[test]
fn commented_sequence_preserves_empty_comment_position() {
    let input = "- # First\n  #\n  5 # Second\n";
    let values: Vec<Commented<i32>> = serde_saphyr::from_str(input).unwrap();

    assert_eq!(values, vec![Commented(5, "First\n\nSecond".into())]);
}

#[test]
fn commented_sequence_keeps_comments_on_both_sides_of_the_dash_in_order() {
    let input = "\
- 1 # previous
# above
- # dash
  #
  #
  # below
  5 # tail
- 6
";
    let expected = vec![
        Commented(1, "previous".into()),
        Commented(5, "above\ndash\n\n\nbelow\ntail".into()),
        Commented(6, String::new()),
    ];

    let values: Vec<Commented<i32>> = serde_saphyr::from_str(input).unwrap();
    assert_eq!(values, expected);
    let values: Vec<Commented<i32>> = serde_saphyr::from_reader(input.as_bytes()).unwrap();
    assert_eq!(values, expected);
}

#[test]
fn commented_deserialize_keeps_trailing_and_dash_comments_separate() {
    let input = "- 1 # one\n- # two\n  2\n";
    let value: Vec<Commented<i32>> = serde_saphyr::from_str(input).unwrap();

    assert_eq!(value[0], Commented(1, "one".to_string()));
    assert_eq!(value[1], Commented(2, "two".to_string()));
}

mod local_tag_comments {
    use super::*;
    use serde::de::{Deserializer, MapAccess, Visitor};
    use serde_saphyr::{from_str_with_options, options};
    use std::fmt;

    struct TaggedItems(String, Commented<Vec<Commented<u8>>>);

    impl<'de> Deserialize<'de> for TaggedItems {
        fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            struct Entry;

            impl<'de> Visitor<'de> for Entry {
                type Value = TaggedItems;

                fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str("a tagged list")
                }

                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                    let (tag, items) = map
                        .next_entry()?
                        .ok_or_else(|| serde::de::Error::custom("missing tag"))?;
                    Ok(TaggedItems(tag, items))
                }
            }

            de.deserialize_any(Entry)
        }
    }

    #[test]
    fn root_comment_belongs_to_tagged_collection() {
        let opts = options! { local_tags_as_maps: true };
        let TaggedItems(tag, items) = from_str_with_options("# root\n!Box [1]", opts).unwrap();
        assert_eq!(tag, "Box");
        assert_eq!(
            items,
            Commented(vec![Commented(1, String::new())], "root".into())
        );
    }

    #[test]
    fn tagged_item_keeps_only_its_own_dash_comment() {
        let opts = options! { local_tags_as_maps: true };
        let (_, TaggedItems(tag, items)): (u8, TaggedItems) =
            from_str_with_options("- 1 # first\n- # second\n  !Box [2]", opts).unwrap();
        assert_eq!(tag, "Box");
        assert_eq!(
            items,
            Commented(vec![Commented(2, String::new())], "second".into())
        );
    }
}

#[test]
fn commented_deserialize_does_not_leak_parent_comments_into_nested_values() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        inner: Inner,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        field: Commented<i32>,
    }

    let value: Outer = serde_saphyr::from_str("# inner object\ninner:\n  field: 1\n").unwrap();
    assert_eq!(value.inner.field, Commented(1, String::new()));

    let value: Outer = serde_saphyr::from_str("inner:\n  # actual field\n  field: 1\n").unwrap();
    assert_eq!(value.inner.field, Commented(1, "actual field".to_string()));
}

#[test]
fn commented_deserialize_does_not_leak_parent_separator_comment_into_nested_map_field() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        inner: Inner,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        field: Commented<i32>,
    }

    let value: Outer = serde_saphyr::from_str("inner: # inner object\n  field: 1\n").unwrap();

    assert_eq!(value.inner.field, Commented(1, String::new()));
}

#[test]
fn commented_deserialize_container_comment_is_not_inherited_by_first_child_key() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        root: Commented<Inner>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        child: Commented<i32>,
    }

    let value: Outer = serde_saphyr::from_str("root: # root container\n  child: 1\n").unwrap();

    assert_eq!(value.root.1, "root container");
    assert_eq!(value.root.0.child, Commented(1, String::new()));
}

#[test]
fn commented_deserialize_child_key_comment_is_captured_by_child() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        root: Commented<Inner>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        child: Commented<i32>,
    }

    let value: Outer = serde_saphyr::from_str("root:\n  # child\n  child: 1\n").unwrap();

    assert_eq!(value.root.1, "");
    assert_eq!(value.root.0.child, Commented(1, "child".to_string()));
}

#[test]
fn commented_deserialize_sequence_container_comment_is_not_inherited_by_first_element() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        root: Commented<Vec<Commented<i32>>>,
    }

    let value: Outer = serde_saphyr::from_str("root: # root container\n  - 1\n").unwrap();

    assert_eq!(value.root.1, "root container");
    assert_eq!(value.root.0[0], Commented(1, String::new()));
}

#[test]
fn commented_deserialize_sequence_element_comment_is_captured_by_element() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        root: Commented<Vec<Commented<i32>>>,
    }

    let value: Outer = serde_saphyr::from_str("root:\n  # item\n  - 1\n").unwrap();

    assert_eq!(value.root.1, "");
    assert_eq!(value.root.0[0], Commented(1, "item".to_string()));
}

#[test]
fn commented_deserialize_first_sequence_container_item_comment_belongs_to_item_not_first_child() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        root: Vec<Commented<Inner>>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        child: Commented<i32>,
    }

    let value: Outer = serde_saphyr::from_str(
        "\
root:
  # item
  - child: 1
",
    )
    .unwrap();

    assert_eq!(value.root[0].1, "item");
    assert_eq!(value.root[0].0.child, Commented(1, String::new()));
}

#[test]
fn commented_deserialize_sequence_container_item_comments_are_consistent() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        root: Vec<Commented<Inner>>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        child: Commented<i32>,
    }

    let value: Outer = serde_saphyr::from_str(
        "\
root:
  # first item
  - child: 1
  # second item
  - child: 2
",
    )
    .unwrap();

    assert_eq!(value.root[0].1, "first item");
    assert_eq!(value.root[0].0.child, Commented(1, String::new()));

    assert_eq!(value.root[1].1, "second item");
    assert_eq!(value.root[1].0.child, Commented(2, String::new()));
}

#[test]
fn commented_deserialize_unwrapped_sequence_container_item_comment_does_not_leak_to_first_child() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        root: Vec<Inner>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        child: Commented<i32>,
    }

    let value: Outer = serde_saphyr::from_str(
        "\
root:
  # item
  - child: 1
",
    )
    .unwrap();

    assert_eq!(value.root[0].child, Commented(1, String::new()));
}

#[test]
fn commented_deserialize_unwrapped_sequence_container_comments_do_not_leak_to_children() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        root: Vec<Inner>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        child: Commented<i32>,
    }

    let value: Outer = serde_saphyr::from_str(
        "\
root:
  # first item
  - child: 1
  # second item
  - child: 2
",
    )
    .unwrap();

    assert_eq!(value.root[0].child, Commented(1, String::new()));
    assert_eq!(value.root[1].child, Commented(2, String::new()));
}

#[test]
fn commented_deserialize_root_sequence_leading_comment_belongs_to_container() {
    let value: Commented<Vec<i32>> = serde_saphyr::from_str(
        "\
# root list
- 1
",
    )
    .unwrap();

    assert_eq!(value, Commented(vec![1], "root list".to_string()));
}

#[test]
fn nested_commented_root_leaves_next_documents_error_for_next_read() {
    let mut input = "first # tail\n---\n*missing\n".as_bytes();
    let mut docs = serde_saphyr::read::<_, Commented<Commented<String>>>(&mut input);

    assert_eq!(
        docs.next().unwrap().unwrap(),
        Commented(Commented("first".into(), "tail".into()), String::new())
    );
    assert!(docs.next().unwrap().is_err());
    assert!(docs.next().is_none());
}

#[test]
fn rejected_commented_root_preserves_the_next_documents_syntax_error() {
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(try_from = "Commented<String>")]
    struct Number(u8);

    impl TryFrom<Commented<String>> for Number {
        type Error = std::num::ParseIntError;

        fn try_from(value: Commented<String>) -> Result<Self, Self::Error> {
            value.0.parse().map(Self)
        }
    }

    // Collecting the trailing comment consumes the first document's end marker
    // before Number rejects its value. The next error belongs to another document.
    let mut input = b"invalid # tail\n...\n@bad\n---\n42\n".as_slice();
    let mut docs = serde_saphyr::read::<_, Number>(&mut input);
    assert!(docs.next().unwrap().is_err());
    let syntax = docs.next().unwrap().unwrap_err();
    assert_eq!(syntax.location().unwrap().line(), 3);
    assert_eq!(docs.next().unwrap().unwrap(), Number(42));
    assert!(docs.next().is_none());
}

#[test]
fn commented_deserialize_root_map_leading_comment_belongs_to_container() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        child: i32,
    }

    let value: Commented<Inner> = serde_saphyr::from_str(
        "\
# root object
child: 1
",
    )
    .unwrap();

    assert_eq!(
        value,
        Commented(Inner { child: 1 }, "root object".to_string())
    );
}

#[test]
fn commented_deserialize_captures_alias_use_site_trailing_comment() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Wrap {
        a: i32,
        b: Commented<i32>,
    }

    let value: Wrap = serde_saphyr::from_str(
        "\
a: &a 1
b: *a # use site
",
    )
    .unwrap();

    assert_eq!(value.b, Commented(1, "use site".to_string()));
}

#[test]
fn commented_deserialize_alias_trailing_comment_does_not_leak_to_next_sequence_item() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Wrap {
        a: i32,
        items: Vec<Commented<i32>>,
    }

    let value: Wrap = serde_saphyr::from_str(
        "\
a: &a 1
items:
  - *a # first alias use
  - 2
",
    )
    .unwrap();

    assert_eq!(value.items[0], Commented(1, "first alias use".to_string()));
    assert_eq!(value.items[1], Commented(2, String::new()));
}

#[test]
fn test_commented_rc() -> anyhow::Result<()> {
    #[derive(Serialize)]
    struct Notable {
        value: usize,
        notable_value: Commented<RcAnchor<usize>>,
    }

    let notable = Notable {
        value: 127,
        notable_value: Commented(RcAnchor::wrapping(541), "comment".to_string()),
    };

    let yaml = serde_saphyr::to_string(&notable)?;
    assert!(yaml.contains("127"));
    assert!(yaml.contains("541"));
    assert!(yaml.contains("comment"));
    Ok(())
}
