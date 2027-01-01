#![cfg(all(feature = "serialize", feature = "deserialize"))]
//! Native and buffered deserialization of `Spanned<T>`.

use serde::Deserialize;
use serde::de::{self, Deserializer, Visitor};
use serde_saphyr::Spanned;

// ── Helper: flatten wrapper ──────────────────────────────────────────────────

macro_rules! flat_struct {
    ($name:ident, $ty:ty) => {
        #[derive(Debug, Deserialize)]
        struct $name {
            #[serde(flatten)]
            inner: std::collections::HashMap<String, Spanned<$ty>>,
        }
    };
}

flat_struct!(FlatBool, bool);
flat_struct!(FlatI32, i32);
flat_struct!(FlatI64, i64);
flat_struct!(FlatU32, u32);
flat_struct!(FlatF32, f32);
flat_struct!(FlatF64, f64);
flat_struct!(FlatUnit, ());
flat_struct!(FlatOption, Option<i32>);
flat_struct!(FlatVec, Vec<i32>);

// ── Tests ────────────────────────────────────────────────────────────────────

#[test]
fn flatten_spanned_bool() {
    let v: FlatBool = serde_saphyr::from_str("val: true\n").unwrap();
    assert!(v.inner["val"].value);
}

#[test]
fn flatten_spanned_i32() {
    let v: FlatI32 = serde_saphyr::from_str("val: -42\n").unwrap();
    assert_eq!(v.inner["val"].value, -42);
}

#[test]
fn flatten_spanned_i64() {
    let v: FlatI64 = serde_saphyr::from_str("val: -9999999999\n").unwrap();
    assert_eq!(v.inner["val"].value, -9_999_999_999i64);
}

#[test]
fn flatten_spanned_u32() {
    let v: FlatU32 = serde_saphyr::from_str("val: 42\n").unwrap();
    assert_eq!(v.inner["val"].value, 42);
}

#[test]
fn flatten_spanned_f32() {
    let yaml = format!("val: {}\n", std::f32::consts::PI);
    let v: FlatF32 = serde_saphyr::from_str(&yaml).unwrap();
    assert!((v.inner["val"].value - std::f32::consts::PI).abs() < 0.01);
}

#[test]
fn flatten_spanned_f64() {
    let yaml = format!("val: {}\n", std::f64::consts::E);
    let v: FlatF64 = serde_saphyr::from_str(&yaml).unwrap();
    assert!((v.inner["val"].value - std::f64::consts::E).abs() < 0.001);
}

#[test]
fn flatten_spanned_unit() {
    let v: FlatUnit = serde_saphyr::from_str("val: ~\n").unwrap();
    assert_eq!(v.inner["val"].value, ());
}

#[test]
fn flatten_spanned_none() {
    let v: FlatOption = serde_saphyr::from_str("val: ~\n").unwrap();
    assert_eq!(v.inner["val"].value, None);
}

#[test]
fn flatten_spanned_seq() {
    let v: FlatVec = serde_saphyr::from_str("val:\n  - 1\n  - 2\n  - 3\n").unwrap();
    assert_eq!(v.inner["val"].value, vec![1, 2, 3]);
}

/// Accept a single newtype request, then give the wrapped type the scalar.
/// A second wrapper would consume extra syntax in formats such as RON.
#[derive(Clone)]
enum ScalarDeser {
    I8(i8),
    I16(i16),
    I32(i32),
    U8(u8),
    U16(u16),
    U32(u32),
    F32(f32),
    Char(char),
    Bytes(Vec<u8>),
    ByteBuf(Vec<u8>),
    None,
}

impl<'de> Deserializer<'de> for ScalarDeser {
    type Error = serde::de::value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self {
            ScalarDeser::I8(v) => visitor.visit_i8(v),
            ScalarDeser::I16(v) => visitor.visit_i16(v),
            ScalarDeser::I32(v) => visitor.visit_i32(v),
            ScalarDeser::U8(v) => visitor.visit_u8(v),
            ScalarDeser::U16(v) => visitor.visit_u16(v),
            ScalarDeser::U32(v) => visitor.visit_u32(v),
            ScalarDeser::F32(v) => visitor.visit_f32(v),
            ScalarDeser::Char(v) => visitor.visit_char(v),
            ScalarDeser::Bytes(v) => visitor.visit_bytes(&v),
            ScalarDeser::ByteBuf(v) => visitor.visit_byte_buf(v),
            ScalarDeser::None => visitor.visit_none(),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        if name != "__yaml_spanned" {
            return Err(de::Error::custom("unexpected second newtype request"));
        }
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string
        bytes byte_buf option unit unit_struct seq tuple tuple_struct
        map struct enum identifier ignored_any
    }
}

/// A type that deserializes from bytes.
#[derive(Debug, PartialEq)]
struct ByteVec(Vec<u8>);

impl<'de> Deserialize<'de> for ByteVec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = ByteVec;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                Ok(ByteVec(v.to_vec()))
            }
            fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<Self::Value, E> {
                Ok(ByteVec(v))
            }
        }
        deserializer.deserialize_bytes(V)
    }
}

/// Read `T` through `Spanned<T>` and check that no location was invented.
fn plain<'de, T: Deserialize<'de>>(deserializer: ScalarDeser) -> T {
    let spanned = Spanned::<T>::deserialize(deserializer).unwrap();
    assert_eq!(spanned.referenced, serde_saphyr::Location::UNKNOWN);
    assert_eq!(spanned.defined, serde_saphyr::Location::UNKNOWN);
    spanned.value
}

#[test]
fn deserializer_without_locations_hands_integers_to_the_wrapped_type() {
    assert_eq!(plain::<i8>(ScalarDeser::I8(-3)), -3);
    assert_eq!(plain::<i16>(ScalarDeser::I16(-300)), -300);
    assert_eq!(plain::<i32>(ScalarDeser::I32(-70000)), -70000);
    assert_eq!(plain::<u8>(ScalarDeser::U8(200)), 200);
    assert_eq!(plain::<u16>(ScalarDeser::U16(60000)), 60000);
    assert_eq!(plain::<u32>(ScalarDeser::U32(100_000)), 100_000);
    // The wrapped type applies its own checks, exactly as it would without the wrapper.
    assert!(Spanned::<u8>::deserialize(ScalarDeser::U32(100_000)).is_err());
}

#[test]
fn deserializer_without_locations_hands_other_scalars_to_the_wrapped_type() {
    assert!((plain::<f32>(ScalarDeser::F32(1.5)) - 1.5).abs() < f32::EPSILON);
    assert_eq!(plain::<char>(ScalarDeser::Char('Z')), 'Z');
    assert_eq!(
        plain::<ByteVec>(ScalarDeser::Bytes(vec![1, 2, 3])),
        ByteVec(vec![1, 2, 3])
    );
    assert_eq!(
        plain::<ByteVec>(ScalarDeser::ByteBuf(vec![4, 5])),
        ByteVec(vec![4, 5])
    );
}

#[test]
fn deserializer_without_locations_keeps_the_option_hint() {
    // `visit_none` reaches `Option<T>` itself. The unit type does not accept it.
    assert_eq!(plain::<Option<u8>>(ScalarDeser::None), None);
    assert!(Spanned::<()>::deserialize(ScalarDeser::None).is_err());
}

// ── expecting coverage via type mismatch ─────────────────────────────────────

/// Pass an enum to the wrapped type, which expects a string.
struct BadDeser;

impl<'de> Deserializer<'de> for BadDeser {
    type Error = serde::de::value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_enum(serde::de::value::MapAccessDeserializer::new(
            serde::de::value::MapDeserializer::new(std::iter::empty::<(String, String)>()),
        ))
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string
        bytes byte_buf option unit unit_struct seq tuple tuple_struct
        map struct enum identifier ignored_any
    }
}

#[test]
fn expecting_is_called_on_type_mismatch() {
    let result = Spanned::<String>::deserialize(BadDeser);
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("expected a string"), "{msg}");
}

/// Give the outer visitor a scalar where it expects a wrapper.
struct BadOuterDeser;

impl<'de> Deserializer<'de> for BadOuterDeser {
    type Error = serde::de::value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Self::Error> {
        unreachable!()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_u32(42)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string
        bytes byte_buf option unit unit_struct seq tuple tuple_struct
        map struct enum identifier ignored_any
    }
}

#[test]
fn spanned_visitor_expecting_is_called() {
    let result = Spanned::<String>::deserialize(BadOuterDeser);
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(
        msg.contains("span-aware newtype wrapper"),
        "expected SpannedVisitor expecting message, got: {msg}"
    );
}

// ── Deserializer adapters ────────────────────────────────────────────────────

/// Adapters forward the newtype request to the YAML deserializer, so `Spanned<T>`
/// still receives the synthesized map and keeps its locations.
#[test]
fn spanned_keeps_locations_behind_deserializer_adapters() {
    #[derive(Debug, Deserialize)]
    struct Cfg {
        port: Spanned<u16>,
    }

    let yaml = "port: 8080\n";
    let tracked: Cfg = serde_saphyr::with_deserializer_from_str(yaml, |de| {
        serde_path_to_error::deserialize(de).map_err(|err| err.into_inner())
    })
    .unwrap();
    let mut paths = Vec::new();
    let ignored: Cfg = serde_saphyr::with_deserializer_from_str(yaml, |de| {
        serde_ignored::deserialize(de, |path| paths.push(path.to_string()))
    })
    .unwrap();
    assert!(paths.is_empty(), "{paths:?}");
    let erased: Cfg = serde_saphyr::with_deserializer_from_str(yaml, |de| {
        erased_serde::deserialize(&mut <dyn erased_serde::Deserializer>::erase(de))
            .map_err(|err| de::Error::custom(err.to_string()))
    })
    .unwrap();

    for cfg in [tracked, ignored, erased] {
        assert_eq!(cfg.port.value, 8080);
        assert_eq!(cfg.port.referenced.line(), 1);
        assert_eq!(cfg.port.referenced.column(), 7);
        assert_eq!(cfg.port.defined, cfg.port.referenced);
    }
}

// ── Serialization round-trip ─────────────────────────────────────────────────

#[test]
fn spanned_serialize_roundtrip() {
    use serde::Serialize;

    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct Cfg {
        timeout: Spanned<u64>,
    }

    let cfg: Cfg = serde_saphyr::from_str("timeout: 5\n").unwrap();
    let yaml = serde_saphyr::to_string(&cfg).unwrap();
    assert_eq!(yaml, "timeout: 5\n");
}

// ── Spanned::new constructor ─────────────────────────────────────────────────

#[test]
fn spanned_new_constructor() {
    let s = Spanned::new(
        42u32,
        serde_saphyr::Location::UNKNOWN,
        serde_saphyr::Location::UNKNOWN,
    );
    assert_eq!(s.value, 42);
}

// ── Clone + Debug + PartialEq ────────────────────────────────────────────────

#[test]
fn spanned_clone_debug_eq() {
    let a = Spanned::new(
        "hello".to_string(),
        serde_saphyr::Location::UNKNOWN,
        serde_saphyr::Location::UNKNOWN,
    );
    let b = a.clone();
    assert_eq!(a, b);
    let dbg = format!("{:?}", a);
    assert!(dbg.contains("hello"));
}
