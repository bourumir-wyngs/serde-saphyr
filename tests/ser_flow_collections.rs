#![cfg(all(feature = "serialize", feature = "deserialize"))]

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_saphyr::{FlowMap, FlowSeq, RcAnchor, from_str, to_string};

#[test]
fn flow_map_nested_in_seq() {
    let v = vec![FlowMap(BTreeMap::from([("a", 1), ("b", 2)]))];
    let yaml = to_string(&v).unwrap();
    assert!(yaml.contains('{'), "expected flow map: {yaml}");
}

#[test]
fn flow_seq_inside_flow_seq() {
    let v = FlowSeq(vec![FlowSeq(vec![1i32, 2]), FlowSeq(vec![3i32, 4])]);
    let yaml = to_string(&v).unwrap();
    assert!(yaml.contains("[["), "expected nested flow: {yaml}");
}

#[test]
fn flow_map_inside_flow_seq() {
    let v = FlowSeq(vec![FlowMap(BTreeMap::from([("a", 1i32)]))]);
    let yaml = to_string(&v).unwrap();
    assert!(
        yaml.contains("{a: 1}"),
        "expected flow map in flow seq: {yaml}"
    );
}

#[test]
fn seq_inside_flow_uses_flow_style() {
    // When in_flow > 0, take_flow_for_seq returns true (line 818)
    let v = FlowSeq(vec![vec![1i32, 2], vec![3i32, 4]]);
    let yaml = to_string(&v).unwrap();
    assert!(yaml.contains('['), "expected flow: {yaml}");
}

#[test]
fn map_inside_flow_uses_flow_style() {
    // When in_flow > 0, take_flow_for_map returns true (line 828)
    let v = FlowSeq(vec![BTreeMap::from([("a", 1i32)])]);
    let yaml = to_string(&v).unwrap();
    assert!(yaml.contains('{'), "expected flow map: {yaml}");
}

#[test]
fn flow_seq_at_top_level_ends_with_newline() {
    let v = FlowSeq(vec![1i32, 2, 3]);
    let yaml = to_string(&v).unwrap();
    assert!(yaml.trim() == "[1, 2, 3]", "yaml: {yaml}");
}

#[test]
fn flow_map_at_top_level_ends_with_newline() {
    let m = FlowMap(BTreeMap::from([("a", 1i32)]));
    let yaml = to_string(&m).unwrap();
    assert!(yaml.trim() == "{a: 1}", "yaml: {yaml}");
}

#[test]
fn flow_seq_deserialize_roundtrip() {
    let original = FlowSeq(vec![1i32, 2, 3]);
    let yaml = to_string(&original).unwrap();
    let back: FlowSeq<Vec<i32>> = serde_saphyr::from_str(&yaml).unwrap();
    assert_eq!(back.0, vec![1, 2, 3]);
}

#[test]
fn flow_map_deserialize_roundtrip() {
    let original = FlowMap(BTreeMap::from([("a".to_string(), 1i32)]));
    let yaml = to_string(&original).unwrap();
    let back: FlowMap<BTreeMap<String, i32>> = serde_saphyr::from_str(&yaml).unwrap();
    assert_eq!(back.0, BTreeMap::from([("a".to_string(), 1)]));
}

#[test]
fn flow_seq_emits_brackets() {
    let yaml = to_string(&FlowSeq(vec![1, 2, 3])).unwrap();
    assert_eq!(yaml, "[1, 2, 3]\n");
}

#[test]
fn flow_map_emits_braces() {
    let mut m = BTreeMap::new();
    m.insert("a", 1);
    m.insert("b", 2);
    let yaml = to_string(&FlowMap(m)).unwrap();
    assert!(
        yaml.starts_with('{') && yaml.contains('}'),
        "expected flow map: {yaml}"
    );
}

#[test]
fn flow_map_as_struct_field() {
    #[derive(Serialize)]
    struct S {
        m: FlowMap<BTreeMap<String, i32>>,
    }
    let mut inner = BTreeMap::new();
    inner.insert("a".to_string(), 1);
    let s = S { m: FlowMap(inner) };
    let yaml = to_string(&s).unwrap();
    assert!(yaml.contains("m: {"), "expected inline flow map: {yaml}");
}

#[test]
fn flow_seq_as_struct_field() {
    #[derive(Serialize)]
    struct S {
        v: FlowSeq<Vec<i32>>,
    }
    let s = S {
        v: FlowSeq(vec![1, 2]),
    };
    let yaml = to_string(&s).unwrap();
    assert!(
        yaml.contains("v: [1, 2]"),
        "expected inline flow seq: {yaml}"
    );
}

#[test]
fn serialize_flow_seq() {
    use serde_saphyr::FlowSeq;
    #[derive(Serialize)]
    struct Doc {
        items: FlowSeq<Vec<i32>>,
    }
    let s = serde_saphyr::to_string(&Doc {
        items: FlowSeq(vec![1, 2, 3]),
    })
    .unwrap();
    assert!(s.contains('['));
}

#[test]
fn serialize_flow_map() {
    use serde_saphyr::FlowMap;
    use std::collections::BTreeMap;
    #[derive(Serialize)]
    struct Doc {
        data: FlowMap<BTreeMap<String, i32>>,
    }
    let mut m = BTreeMap::new();
    m.insert("a".into(), 1);
    let s = serde_saphyr::to_string(&Doc { data: FlowMap(m) }).unwrap();
    assert!(s.contains('{'));
}

#[test]
fn enum_variants_inside_flow_collections_round_trip() {
    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    enum Shape {
        Unit,
        Newtype(f64),
        Tuple(i32, i32),
        Struct { x: i32, y: Vec<i32> },
        Nested(Box<Shape>),
        Empty {},
    }

    let shapes = || {
        vec![
            Shape::Unit,
            Shape::Newtype(1.5),
            Shape::Tuple(2, 3),
            Shape::Struct {
                x: 1,
                y: vec![2, 3],
            },
            Shape::Nested(Box::new(Shape::Tuple(4, 5))),
            Shape::Empty {},
        ]
    };

    let seq = FlowSeq(shapes());
    let yaml = to_string(&seq).unwrap();
    assert_eq!(
        yaml,
        "[Unit, {Newtype: 1.5}, {Tuple: [2, 3]}, {Struct: {x: 1, \"y\": [2, 3]}}, \
         {Nested: {Tuple: [4, 5]}}, {Empty: {}}]\n"
    );
    assert_eq!(from_str::<FlowSeq<Vec<Shape>>>(&yaml).unwrap(), seq);

    let map = FlowMap(
        ["a", "b", "c", "d", "e", "f"]
            .into_iter()
            .map(str::to_owned)
            .zip(shapes())
            .collect::<BTreeMap<_, _>>(),
    );
    let yaml = to_string(&map).unwrap();
    assert!(
        yaml.contains("b: {Newtype: 1.5}, c: {Tuple: [2, 3]}"),
        "{yaml}"
    );
    assert_eq!(
        from_str::<FlowMap<BTreeMap<String, Shape>>>(&yaml).unwrap(),
        map
    );
}

#[test]
fn anchored_enum_variants_inside_flow_sequences_round_trip() {
    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    enum Shape {
        Newtype(i32),
        Tuple(i32, i32),
        Struct { x: i32 },
    }

    let seq = FlowSeq(vec![
        RcAnchor::wrapping(Shape::Newtype(1)),
        RcAnchor::wrapping(Shape::Tuple(2, 3)),
        RcAnchor::wrapping(Shape::Struct { x: 4 }),
    ]);
    let yaml = to_string(&seq).unwrap();
    assert_eq!(
        yaml,
        "[&a1 {Newtype: 1}, &a2 {Tuple: [2, 3]}, &a3 {Struct: {x: 4}}]\n"
    );
    let decoded: Vec<Shape> = from_str(&yaml).unwrap();
    assert_eq!(
        decoded,
        [
            Shape::Newtype(1),
            Shape::Tuple(2, 3),
            Shape::Struct { x: 4 }
        ]
    );
}

#[test]
fn flow_variant_names_obey_the_implicit_key_limit() {
    struct Named(&'static str);

    impl Serialize for Named {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_newtype_variant("Named", 0, self.0, &7u8)
        }
    }

    let short = std::str::from_utf8(&[b'k'; 1024]).unwrap();
    let long = std::str::from_utf8(&[b'k'; 1025]).unwrap();
    let yaml = to_string(&FlowSeq([Named(short), Named(long)])).unwrap();
    assert_eq!(yaml, format!("[{{{short}: 7}}, {{? {long} : 7}}]\n"));
    let decoded: Vec<BTreeMap<String, u8>> = from_str(&yaml).unwrap();
    assert_eq!(
        decoded,
        [short, long].map(|name| BTreeMap::from([(name.to_owned(), 7)]))
    );
}
