#![cfg(all(feature = "serialize", feature = "deserialize"))]
//! Locations from native YAML and value semantics after Serde buffering.

use serde::Deserialize;
use serde_saphyr::Spanned;

// ---------------------------------------------------------------------------
// Basic Spanned deserialization — exercises the main happy path through
// SpannedMapAccess, LocationDeser, LocationMapAccess,
// SpanDeser, SpanMapAccess, ByteInfoTupleDeser, ByteInfoSeqAccess.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_basic_scalar() {
    #[derive(Debug, Deserialize)]
    struct S {
        v: Spanned<u32>,
    }
    let s: S = serde_saphyr::from_str("v: 42\n").unwrap();
    assert_eq!(s.v.value, 42);
    assert_eq!(s.v.referenced.line(), 1);
    assert_eq!(s.v.referenced.column(), 4);
    // defined == referenced for a plain scalar
    assert_eq!(s.v.defined, s.v.referenced);
    // span fields are accessible
    let span = s.v.referenced.span();
    assert!(!span.is_empty());
}

#[test]
fn spanned_deser_string_value() {
    #[derive(Debug, Deserialize)]
    struct S {
        name: Spanned<String>,
    }
    let s: S = serde_saphyr::from_str("name: hello\n").unwrap();
    assert_eq!(s.name.value, "hello");
    assert_eq!(s.name.referenced.line(), 1);
}

// ---------------------------------------------------------------------------
// Spanned<T> at the top level — exercises the None branch of peek() (line 38)
// when the deserializer is positioned at the very last node.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_top_level_scalar() {
    // Deserializing a bare scalar as Spanned<T> at the top level means
    // peek() will see the scalar event (Some branch). After consuming it,
    // the next peek() returns None — exercising the None arm on subsequent
    // Spanned fields.
    let v: Spanned<u64> = serde_saphyr::from_str("99\n").unwrap();
    assert_eq!(v.value, 99);
    assert_eq!(v.referenced.line(), 1);
}

#[test]
fn spanned_deser_top_level_string() {
    let v: Spanned<String> = serde_saphyr::from_str("hello\n").unwrap();
    assert_eq!(v.value, "hello");
}

#[test]
fn spanned_deser_top_level_bool() {
    let v: Spanned<bool> = serde_saphyr::from_str("true\n").unwrap();
    assert!(v.value);
}

// ---------------------------------------------------------------------------
// Spanned<T> inside a sequence — exercises multiple Spanned instances,
// each going through SpannedMapAccess.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_sequence_of_spanned() {
    let v: Vec<Spanned<i32>> = serde_saphyr::from_str("[1, 2, 3]\n").unwrap();
    assert_eq!(v.len(), 3);
    assert_eq!(v[0].value, 1);
    assert_eq!(v[1].value, 2);
    assert_eq!(v[2].value, 3);
}

// ---------------------------------------------------------------------------
// Spanned<T> with alias — exercises referenced != defined path.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_alias_referenced_vs_defined() {
    #[derive(Debug, Deserialize)]
    struct S {
        a: Spanned<u32>,
        b: Spanned<u32>,
    }
    let yaml = "a: &anchor 10\nb: *anchor\n";
    let s: S = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(s.a.value, 10);
    assert_eq!(s.b.value, 10);
    // b is an alias: referenced points to *anchor, defined points to &anchor
    assert_ne!(s.b.referenced, s.b.defined);
    assert_eq!(s.b.referenced.line(), 2); // *anchor is on line 2
    assert_eq!(s.b.defined.line(), 1); // &anchor is on line 1
}

// ---------------------------------------------------------------------------
// Spanned<T> with nested struct — exercises LocationDeser and SpanDeser
// through multiple levels.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_nested_struct() {
    #[derive(Debug, Deserialize)]
    struct Inner {
        x: Spanned<i32>,
        y: Spanned<i32>,
    }
    #[derive(Debug, Deserialize)]
    struct Outer {
        inner: Inner,
    }
    let yaml = "inner:\n  x: 1\n  y: 2\n";
    let o: Outer = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(o.inner.x.value, 1);
    assert_eq!(o.inner.y.value, 2);
    assert_eq!(o.inner.x.referenced.line(), 2);
    assert_eq!(o.inner.y.referenced.line(), 3);
}

// ---------------------------------------------------------------------------
// Spanned<Option<T>> — exercises the None/null path through SpannedMapAccess.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_option_none() {
    #[derive(Debug, Deserialize)]
    struct S {
        v: Spanned<Option<u32>>,
    }
    let s: S = serde_saphyr::from_str("v: null\n").unwrap();
    assert_eq!(s.v.value, None);
    assert_eq!(s.v.referenced.line(), 1);
}

#[test]
fn spanned_deser_option_some() {
    #[derive(Debug, Deserialize)]
    struct S {
        v: Spanned<Option<u32>>,
    }
    let s: S = serde_saphyr::from_str("v: 7\n").unwrap();
    assert_eq!(s.v.value, Some(7));
}

// ---------------------------------------------------------------------------
// Spanned<Vec<T>> — exercises Spanned<T> wrapping a sequence value.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_vec_value() {
    #[derive(Debug, Deserialize)]
    struct S {
        items: Spanned<Vec<u32>>,
    }
    let s: S = serde_saphyr::from_str("items: [1, 2, 3]\n").unwrap();
    assert_eq!(s.items.value, vec![1, 2, 3]);
    assert_eq!(s.items.referenced.line(), 1);
}

// ---------------------------------------------------------------------------
// Span field accessors — exercises offset, len, byte_offset, byte_len
// through the public API (which drives SpanMapAccess and ByteInfoTupleDeser).
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_span_accessors() {
    #[derive(Debug, Deserialize)]
    struct S {
        v: Spanned<String>,
    }
    let yaml = "v: hello\n";
    let s: S = serde_saphyr::from_str(yaml).unwrap();
    let span = s.v.referenced.span();
    assert_eq!(span.offset() as usize, yaml.find("hello").unwrap());
    assert!(!span.is_empty());
    // byte_offset and byte_len are available for string sources
    assert!(span.byte_offset().is_some());
    assert!(span.byte_len().is_some());
}

// ---------------------------------------------------------------------------
// Multiple Spanned fields in one struct — exercises all three key/value
// pairs of SpannedMapAccess (value, referenced, defined) for each field.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_multiple_fields() {
    #[derive(Debug, Deserialize)]
    struct S {
        a: Spanned<u32>,
        b: Spanned<String>,
        c: Spanned<bool>,
    }
    let yaml = "a: 1\nb: foo\nc: true\n";
    let s: S = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(s.a.value, 1);
    assert_eq!(s.b.value, "foo");
    assert!(s.c.value);
    assert_eq!(s.a.referenced.line(), 1);
    assert_eq!(s.b.referenced.line(), 2);
    assert_eq!(s.c.referenced.line(), 3);
}

// ---------------------------------------------------------------------------
// Spanned<f64> — exercises float scalar path through SpannedMapAccess.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_float() {
    #[derive(Debug, Deserialize)]
    struct S {
        v: Spanned<f64>,
    }
    let yaml = format!("v: {}\n", std::f64::consts::PI);
    let s: S = serde_saphyr::from_str(&yaml).unwrap();
    assert!((s.v.value - std::f64::consts::PI).abs() < 1e-10);
    assert_eq!(s.v.referenced.line(), 1);
}

// ---------------------------------------------------------------------------
// Spanned<HashMap<K,V>> — exercises map value path through SpannedMapAccess.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_map_value() {
    use std::collections::HashMap;
    #[derive(Debug, Deserialize)]
    struct S {
        m: Spanned<HashMap<String, u32>>,
    }
    let yaml = "m:\n  x: 1\n  y: 2\n";
    let s: S = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(s.m.value["x"], 1);
    assert_eq!(s.m.value["y"], 2);
    // the map value starts on line 2 (after "m:" on line 1)
    assert_eq!(s.m.referenced.line(), 2);
}

// ---------------------------------------------------------------------------
// Spanned<T> in a block sequence — exercises sequence element path.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_block_sequence() {
    let yaml = "- 10\n- 20\n- 30\n";
    let v: Vec<Spanned<u32>> = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(v.len(), 3);
    assert_eq!(v[0].value, 10);
    assert_eq!(v[1].value, 20);
    assert_eq!(v[2].value, 30);
    assert_eq!(v[0].referenced.line(), 1);
    assert_eq!(v[1].referenced.line(), 2);
    assert_eq!(v[2].referenced.line(), 3);
}

// ---------------------------------------------------------------------------
// Spanned<T> with enum value — exercises enum deserialization path.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_enum_value() {
    #[derive(Debug, Deserialize, PartialEq)]
    enum Color {
        Red,
        Green,
        Blue,
    }
    #[derive(Debug, Deserialize)]
    struct S {
        color: Spanned<Color>,
    }
    let s: S = serde_saphyr::from_str("color: Red\n").unwrap();
    assert_eq!(s.color.value, Color::Red);
    assert_eq!(s.color.referenced.line(), 1);
}

// ---------------------------------------------------------------------------
// Spanned<T> with i64/u64 boundary values — exercises integer parsing.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_integer_boundaries() {
    #[derive(Debug, Deserialize)]
    struct S {
        a: Spanned<i64>,
        b: Spanned<u64>,
    }
    let yaml = "a: -9223372036854775808\nb: 18446744073709551615\n";
    let s: S = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(s.a.value, i64::MIN);
    assert_eq!(s.b.value, u64::MAX);
}

// ---------------------------------------------------------------------------
// Reader-based Spanned<T> — exercises peek() → None path (line 38) since
// reader-based deserialization uses LiveEvents which may return None at
// end-of-stream when deserialize_yaml_spanned is called.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_from_reader_scalar() {
    #[derive(Debug, Deserialize)]
    struct S {
        v: Spanned<u32>,
    }
    let yaml = b"v: 42\n";
    let s: S = serde_saphyr::from_reader(yaml.as_ref()).unwrap();
    assert_eq!(s.v.value, 42);
    assert_eq!(s.v.referenced.line(), 1);
    // byte_offset is None for reader-based deserialization
    assert!(s.v.referenced.span().byte_offset().is_none());
}

#[test]
fn spanned_deser_from_reader_top_level() {
    let yaml = b"99\n";
    let v: Spanned<u64> = serde_saphyr::from_reader(yaml.as_ref()).unwrap();
    assert_eq!(v.value, 99);
}

#[test]
fn spanned_deser_from_reader_alias() {
    #[derive(Debug, Deserialize)]
    struct S {
        a: Spanned<u32>,
        b: Spanned<u32>,
    }
    let yaml = b"a: &anchor 10\nb: *anchor\n";
    let s: S = serde_saphyr::from_reader(yaml.as_ref()).unwrap();
    assert_eq!(s.a.value, 10);
    assert_eq!(s.b.value, 10);
    assert_ne!(s.b.referenced, s.b.defined);
}

#[cfg(feature = "include")]
#[test]
fn spanned_deser_included_value_preserves_source_id() {
    #[derive(Debug, Deserialize)]
    struct S {
        v: Spanned<String>,
    }

    let options = serde_saphyr::options! {}.with_include_resolver(
        |req: serde_saphyr::IncludeRequest| -> Result<
            serde_saphyr::ResolvedInclude,
            serde_saphyr::IncludeResolveError,
        > {
            assert_eq!(req.spec, "child.yaml");
            Ok(serde_saphyr::ResolvedInclude::new(
                "child.yaml",
                "child.yaml",
                serde_saphyr::InputSource::from_string("included\n".to_string()),
            ))
        },
    );

    let s: S = serde_saphyr::from_str_with_options("v: !include child.yaml\n", options).unwrap();

    assert_eq!(s.v.value, "included");
    assert_ne!(s.v.referenced.source_id(), 0);
    assert_eq!(s.v.defined.source_id(), s.v.referenced.source_id());
    assert_eq!(s.v.referenced.line(), 1);
    assert_eq!(s.v.referenced.column(), 1);
}

// ---------------------------------------------------------------------------
// Spanned<T> column tracking — verifies column numbers are 1-based.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_column_tracking() {
    #[derive(Debug, Deserialize)]
    struct S {
        short: Spanned<u32>,
        longer_key: Spanned<u32>,
    }
    let yaml = "short: 1\nlonger_key: 2\n";
    let s: S = serde_saphyr::from_str(yaml).unwrap();
    // "short: " is 7 chars, value starts at column 8
    assert_eq!(s.short.referenced.column(), 8);
    // "longer_key: " is 12 chars, value starts at column 13
    assert_eq!(s.longer_key.referenced.column(), 13);
}

// ---------------------------------------------------------------------------
// #[serde(flatten)] with Spanned<T> — deserialization succeeds but location
// info is unavailable (Location::UNKNOWN) because serde buffers values through
// ContentDeserializer which discards the YAML deserializer context.
// ---------------------------------------------------------------------------

#[test]
fn spanned_deser_flatten_has_unknown_location() {
    #[derive(Debug, Deserialize)]
    struct Inner {
        v: Spanned<u32>,
    }
    #[derive(Debug, Deserialize)]
    struct Outer {
        #[serde(flatten)]
        inner: Inner,
    }
    let o: Outer = serde_saphyr::from_str("v: 42\n").unwrap();
    assert_eq!(o.inner.v.value, 42);
    // Location is unavailable through #[serde(flatten)] buffering.
    assert_eq!(o.inner.v.referenced.line(), 0);
}

#[test]
fn spanned_deser_flatten_multiple() {
    #[derive(Debug, Deserialize)]
    struct Inner {
        a: Spanned<u32>,
        b: Spanned<String>,
    }
    #[derive(Debug, Deserialize)]
    struct Outer {
        #[serde(flatten)]
        inner: Inner,
    }
    let o: Outer = serde_saphyr::from_str("a: 1\nb: hello\n").unwrap();
    assert_eq!(o.inner.a.value, 1);
    assert_eq!(o.inner.b.value, "hello");
    // Location is unavailable through #[serde(flatten)] buffering.
    assert_eq!(o.inner.a.referenced.line(), 0);
    assert_eq!(o.inner.b.referenced.line(), 0);
}

#[test]
fn spanned_deser_flatten_map_shaped_value() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Payload {
        name: String,
        count: u32,
    }
    #[derive(Debug, Deserialize)]
    struct Inner {
        item: Spanned<Payload>,
    }
    #[derive(Debug, Deserialize)]
    struct Outer {
        #[serde(flatten)]
        inner: Inner,
    }

    let o: Outer = serde_saphyr::from_str("item:\n  name: alpha\n  count: 2\n").unwrap();

    assert_eq!(
        o.inner.item.value,
        Payload {
            name: "alpha".to_owned(),
            count: 2
        }
    );
    assert_eq!(o.inner.item.referenced.line(), 0);
    assert_eq!(o.inner.item.defined.line(), 0);
}

#[test]
fn spanned_deser_flatten_map_shaped_value_keeps_value_key_as_user_data() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Payload {
        value: u32,
    }
    #[derive(Debug, Deserialize)]
    struct Inner {
        item: Spanned<Payload>,
    }
    #[derive(Debug, Deserialize)]
    struct Outer {
        #[serde(flatten)]
        inner: Inner,
    }

    let o: Outer = serde_saphyr::from_str("item:\n  value: 7\n").unwrap();

    assert_eq!(o.inner.item.value, Payload { value: 7 });
    assert_eq!(o.inner.item.referenced.line(), 0);
    assert_eq!(o.inner.item.defined.line(), 0);
}

#[test]
fn spanned_deser_flatten_keeps_marker_keys_as_user_data_and_handles_empty_map() {
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct Outer {
        #[serde(flatten)]
        items: BTreeMap<String, Spanned<BTreeMap<String, u32>>>,
    }

    // `exact` spells the map that the YAML deserializer synthesizes for `Spanned<T>`.
    // Written in a document, it is an ordinary map and cannot forge locations.
    let yaml = r#"
item: {"__serde_saphyr_private_spanned\u0021": 7, value: 2}
exact: {__serde_saphyr_private_spanned: 1, value: 2, referenced: 3, defined: 4}
empty: {}
"#;
    let outer: Outer = serde_saphyr::from_str(yaml).unwrap();
    let item = &outer.items["item"];
    assert_eq!(item.value.len(), 2);
    assert_eq!(item.value["__serde_saphyr_private_spanned!"], 7);
    assert_eq!(item.value["value"], 2);
    assert_eq!(item.referenced, serde_saphyr::Location::UNKNOWN);
    assert_eq!(item.defined, serde_saphyr::Location::UNKNOWN);
    let exact = &outer.items["exact"];
    assert_eq!(exact.value.len(), 4);
    assert_eq!(exact.value["__serde_saphyr_private_spanned"], 1);
    assert_eq!(exact.value["defined"], 4);
    assert_eq!(exact.referenced, serde_saphyr::Location::UNKNOWN);
    assert_eq!(exact.defined, serde_saphyr::Location::UNKNOWN);
    assert!(outer.items["empty"].value.is_empty());
}

#[test]
fn buffered_spanned_maps_preserve_scalar_keys_and_borrows() {
    use serde_saphyr::{Location, from_str};
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct Maps<'a> {
        ports: Spanned<BTreeMap<u16, String>>,
        flags: Spanned<BTreeMap<bool, u32>>,
        #[serde(borrow)]
        names: Spanned<BTreeMap<&'a str, u32>>,
    }

    #[derive(Deserialize)]
    struct Flat<'a> {
        #[serde(flatten, borrow)]
        inner: Maps<'a>,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Untagged<'a> {
        Config(#[serde(borrow)] Maps<'a>),
    }

    #[derive(Deserialize)]
    #[serde(tag = "kind")]
    enum Tagged<'a> {
        Config(#[serde(borrow)] Maps<'a>),
    }

    let yaml = concat!(
        "ports: {80: http, 443: https}\n",
        "flags: {true: 1, false: 0}\n",
        "names: {cat: 1, dog: 2}\n",
    );
    let tagged_yaml = format!("kind: Config\n{yaml}");
    let Flat { inner: flat } = from_str(yaml).unwrap();
    let Untagged::Config(untagged) = from_str(yaml).unwrap();
    let Tagged::Config(tagged) = from_str(&tagged_yaml).unwrap();

    for maps in [flat, untagged, tagged] {
        assert_eq!(
            maps.ports.value,
            BTreeMap::from([(80, "http".to_owned()), (443, "https".to_owned())])
        );
        assert_eq!(maps.flags.value, BTreeMap::from([(true, 1), (false, 0)]));
        assert_eq!(maps.names.value, BTreeMap::from([("cat", 1), ("dog", 2)]));
        assert_eq!(maps.ports.referenced, Location::UNKNOWN);
        assert_eq!(maps.ports.defined, Location::UNKNOWN);
    }
}

#[test]
fn buffered_spanned_map_checks_the_first_integer_key_like_later_keys() {
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct Outer {
        #[serde(flatten)]
        items: BTreeMap<String, Spanned<BTreeMap<i8, String>>>,
    }

    let parsed: Outer = serde_saphyr::from_str("item: {-128: low, 127: high}\n").unwrap();
    assert_eq!(parsed.items["item"].value[&-128], "low");
    assert_eq!(parsed.items["item"].value[&127], "high");

    for yaml in ["item: {-129: low, 1: ok}", "item: {1: ok, -129: low}"] {
        assert!(serde_saphyr::from_str::<Outer>(yaml).is_err());
    }
}

#[test]
fn buffered_spanned_maps_accept_the_keys_of_the_wrapped_map() {
    use serde_saphyr::{Location, from_str};
    use std::collections::{BTreeMap, HashMap};

    #[derive(Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
    struct Port(u16);

    #[derive(Deserialize)]
    struct Maps {
        newtype: Spanned<BTreeMap<Port, String>>,
        optional: Spanned<BTreeMap<Option<String>, u32>>,
        tuple: Spanned<BTreeMap<(u8, u8), String>>,
        unsigned: Spanned<BTreeMap<u64, u32>>,
        spanned: Spanned<HashMap<Spanned<String>, u32>>,
    }

    #[derive(Deserialize)]
    struct Flat {
        #[serde(flatten)]
        inner: Maps,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Untagged {
        Config(Maps),
    }

    #[derive(Deserialize)]
    #[serde(tag = "kind")]
    enum Tagged {
        Config(Maps),
    }

    // Each map starts with a key that is not a plain string for its key type.
    let yaml = concat!(
        "newtype: {80: http, 443: https}\n",
        "optional: {web: 1, ~: 0}\n",
        "tuple: {? [1, 2] : low, ? [3, 4] : high}\n",
        "unsigned: {18446744073709551615: 1, 0: 0}\n",
        "spanned: {cat: 1}\n",
    );
    let tagged_yaml = format!("kind: Config\n{yaml}");
    let Flat { inner: flat } = from_str(yaml).unwrap();
    let Untagged::Config(untagged) = from_str(yaml).unwrap();
    let Tagged::Config(tagged) = from_str(&tagged_yaml).unwrap();

    for maps in [flat, untagged, tagged] {
        assert_eq!(
            maps.newtype.value,
            BTreeMap::from([
                (Port(80), "http".to_owned()),
                (Port(443), "https".to_owned())
            ])
        );
        assert_eq!(
            maps.optional.value,
            BTreeMap::from([(Some("web".to_owned()), 1), (None, 0)])
        );
        assert_eq!(
            maps.tuple.value,
            BTreeMap::from([((1, 2), "low".to_owned()), ((3, 4), "high".to_owned())])
        );
        assert_eq!(maps.unsigned.value, BTreeMap::from([(u64::MAX, 1), (0, 0)]));
        // A key wrapped in `Spanned` is buffered too, so its location is unknown as well.
        let (key, value) = maps.spanned.value.iter().next().unwrap();
        assert_eq!((key.value.as_str(), *value), ("cat", 1));
        assert_eq!(key.referenced, Location::UNKNOWN);
        assert_eq!(maps.newtype.referenced, Location::UNKNOWN);
        assert_eq!(maps.newtype.defined, Location::UNKNOWN);
    }
}

#[test]
fn buffered_spanned_values_are_read_like_the_wrapped_type() {
    use serde_saphyr::{Location, Tagged, from_str};

    #[derive(Debug, Deserialize, PartialEq)]
    struct Port(u16);

    #[derive(Debug, Deserialize, PartialEq)]
    enum Shape {
        Dot,
        Square(u32),
    }

    #[derive(Deserialize)]
    struct Values<'a> {
        present: Spanned<Option<u64>>,
        null_value: Spanned<Option<u64>>,
        newtype: Spanned<Port>,
        #[serde(borrow)]
        borrowed: Spanned<&'a str>,
        nested: Spanned<Spanned<u32>>,
        tagged: Spanned<Tagged<String>>,
        unit_variant: Spanned<Shape>,
        newtype_variant: Spanned<Shape>,
    }

    #[derive(Deserialize)]
    struct Flat<'a> {
        #[serde(flatten, borrow)]
        inner: Values<'a>,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Untagged<'a> {
        Config(#[serde(borrow)] Values<'a>),
    }

    #[derive(Deserialize)]
    #[serde(tag = "kind")]
    enum InternallyTagged<'a> {
        Config(#[serde(borrow)] Values<'a>),
    }

    let yaml = concat!(
        "present: 5\n",
        "null_value: ~\n",
        "newtype: 80\n",
        "borrowed: text\n",
        "nested: 7\n",
        "tagged: plain\n",
        "unit_variant: Dot\n",
        "newtype_variant: {Square: 3}\n",
    );
    let tagged_yaml = format!("kind: Config\n{yaml}");
    let Flat { inner: flat } = from_str(yaml).unwrap();
    let Untagged::Config(untagged) = from_str(yaml).unwrap();
    let InternallyTagged::Config(tagged) = from_str(&tagged_yaml).unwrap();

    for values in [flat, untagged, tagged] {
        assert_eq!(values.present.value, Some(5));
        assert_eq!(values.null_value.value, None);
        assert_eq!(values.newtype.value, Port(80));
        assert_eq!(values.borrowed.value, "text");
        assert_eq!(values.nested.value.value, 7);
        assert_eq!(values.nested.value.referenced, Location::UNKNOWN);
        // Serde's buffer holds no YAML tag, as for `Tagged<T>` without the wrapper.
        assert_eq!(values.tagged.value, Tagged("plain".to_owned(), None));
        assert_eq!(values.unit_variant.value, Shape::Dot);
        assert_eq!(values.newtype_variant.value, Shape::Square(3));
        assert_eq!(values.present.referenced, Location::UNKNOWN);
        assert_eq!(values.present.defined, Location::UNKNOWN);
    }
}

#[test]
fn flattened_spanned_field_takes_its_fields_like_the_wrapped_type() {
    use serde_saphyr::{Location, from_str};
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Limits {
        retries: u32,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Proxy {
        host: String,
    }

    #[derive(Deserialize)]
    struct Config {
        #[serde(flatten)]
        limits: Spanned<Limits>,
        #[serde(flatten)]
        proxy: Spanned<Option<Proxy>>,
        #[serde(flatten)]
        rest: BTreeMap<String, String>,
    }

    let config: Config = from_str("retries: 3\nextra: seven\n").unwrap();
    assert_eq!(config.limits.value, Limits { retries: 3 });
    assert_eq!(config.proxy.value, None);
    // `Limits` took `retries`, so the catch-all map holds only what is left.
    assert_eq!(
        config.rest,
        BTreeMap::from([("extra".to_owned(), "seven".to_owned())])
    );
    assert_eq!(config.limits.referenced, Location::UNKNOWN);
    assert_eq!(config.limits.defined, Location::UNKNOWN);

    let config: Config = from_str("host: example.org\nretries: 3\n").unwrap();
    let host = "example.org".to_owned();
    assert_eq!(config.proxy.value, Some(Proxy { host }));
    assert!(config.rest.is_empty());
}

#[test]
fn buffered_spanned_errors_are_those_of_the_wrapped_type() {
    use std::collections::BTreeMap;

    type Ports = BTreeMap<Option<u8>, Option<u8>>;

    #[derive(Debug, Deserialize)]
    struct Plain {
        #[serde(flatten)]
        _items: BTreeMap<String, Ports>,
    }

    #[derive(Debug, Deserialize)]
    struct Wrapped {
        #[serde(flatten)]
        _items: BTreeMap<String, Spanned<Ports>>,
    }

    // The wrapped type reports the error, so the message names what it expected.
    for (yaml, expected) in [
        (
            "item: {256: 1}\n",
            "invalid value: integer `256`, expected u8",
        ),
        (
            "item: {1: 256}\n",
            "invalid value: integer `256`, expected u8",
        ),
        (
            "item: {text: 1}\n",
            "invalid type: string \"text\", expected u8",
        ),
        (
            "item: {1: text}\n",
            "invalid type: string \"text\", expected u8",
        ),
        ("item: [1, 2]\n", "invalid type: sequence, expected a map"),
        ("item: 7\n", "invalid type: integer `7`, expected a map"),
    ] {
        let plain = serde_saphyr::from_str::<Plain>(yaml)
            .unwrap_err()
            .to_string();
        let wrapped = serde_saphyr::from_str::<Wrapped>(yaml)
            .unwrap_err()
            .to_string();
        assert!(plain.contains(expected), "{yaml}: {plain}");
        assert_eq!(wrapped, plain, "{yaml}");
    }
}

#[test]
fn buffered_user_map_cannot_supply_spanned_locations() {
    use serde_saphyr::{Location, from_str};
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    struct Flat<T> {
        #[serde(flatten)]
        items: BTreeMap<String, Spanned<T>>,
    }

    let yaml = r#"
item:
  __serde_saphyr_private_spanned: true
  value: 42
  referenced: {line: 1, column: 2}
  defined: {line: 3, column: 4}
"#;
    assert!(from_str::<Flat<u32>>(yaml).is_err());
    let flat: Flat<serde_json::Value> = from_str(yaml).unwrap();
    let item = &flat.items["item"];
    assert_eq!(item.value["value"], 42);
    assert_eq!(item.value.as_object().unwrap().len(), 4);
    assert_eq!(item.referenced, Location::UNKNOWN);
    assert_eq!(item.defined, Location::UNKNOWN);
}

#[test]
fn buffered_spanned_u128_keeps_the_first_matching_untagged_variant() {
    use serde_saphyr::{Location, from_str};

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum Number {
        Wide(Spanned<u128>),
        Narrow(u64),
    }

    // Both variants fit. Losing u128 support silently selects Narrow.
    for input in ["7", "18446744073709551615"] {
        let value = input.parse::<u128>().unwrap();
        assert_eq!(
            from_str::<Number>(input).unwrap(),
            Number::Wide(Spanned::new(value, Location::UNKNOWN, Location::UNKNOWN))
        );
    }
}

#[test]
fn buffered_spanned_integers_widen_without_losing_precision() {
    use serde_saphyr::from_str;

    #[derive(Deserialize)]
    struct Numbers {
        signed: Spanned<i128>,
        unsigned: Spanned<u128>,
    }

    #[derive(Deserialize)]
    struct Flat {
        #[serde(flatten)]
        numbers: Numbers,
    }

    #[derive(Deserialize)]
    #[serde(tag = "kind")]
    enum Tagged {
        Values(Numbers),
    }

    let yaml = "signed: -9223372036854775808\nunsigned: 18446744073709551615\n";
    let Flat { numbers } = from_str(yaml).unwrap();
    let Tagged::Values(tagged) = from_str(&format!("kind: Values\n{yaml}")).unwrap();
    for pair in [numbers, tagged] {
        assert_eq!(pair.signed.value, i128::from(i64::MIN));
        assert_eq!(pair.unsigned.value, u128::from(u64::MAX));
    }

    // The buffer itself cannot hold a value above u64::MAX.
    let too_large = "signed: 0\nunsigned: 18446744073709551616\n";
    assert!(from_str::<Flat>(too_large).is_err());
    assert_eq!(
        from_str::<Numbers>(too_large).unwrap().unsigned.value,
        u128::from(u64::MAX) + 1
    );
}
