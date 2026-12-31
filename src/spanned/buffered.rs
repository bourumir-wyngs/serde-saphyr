//! Bound transparent wrappers around one value. Serde's own replay types
//! additionally need integer widening and the live YAML depth budget.

use std::cell::Cell;

use serde_core::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, Visitor};

#[cfg(feature = "deserialize")]
use crate::de::{NewtypeKind, buffered_depth};

const WRAPPER_LIMIT: &str = "too many wrappers around one buffered value";

/// A flattened option can turn a deserialization error into a successful
/// `None`. Remember exhaustion until the wrapped value has finished, even
/// when there is no YAML document scope or an adapter changes the error type.
pub(super) fn deserialize<'de, T, D>(de: D) -> Result<T, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    let exhausted = Cell::new(false);
    let value = T::deserialize(Buffered::new(de, &exhausted))?;
    if exhausted.get() {
        return Err(de::Error::custom(WRAPPER_LIMIT));
    }
    Ok(value)
}

/// The replay deserializers that Serde's derive code hands out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Replay {
    /// A buffered value: ContentDeserializer or ContentRefDeserializer.
    Value,
    /// The entries left for a flattened field: FlatMapDeserializer.
    Flattened,
}

/// Recognize a replay deserializer by its type name.
///
/// Match the outer type only. An adapter may mention a replay deserializer
/// in its generic arguments while providing different behavior itself.
#[inline]
fn serde_replay(name: &str) -> Option<Replay> {
    let rest = name.strip_prefix("serde::private::de::")?;
    if rest.starts_with("FlatMapDeserializer<") {
        Some(Replay::Flattened)
    } else if rest.starts_with("content::ContentDeserializer<")
        || rest.starts_with("content::ContentRefDeserializer<")
    {
        Some(Replay::Value)
    } else {
        None
    }
}

/// Keep typed requests intact. In particular a flattened struct must call
/// `deserialize_struct` to claim its fields and leave the rest for its siblings.
struct Buffered<'a, D> {
    de: D,
    chain: Chain<'a>,
}

// Allow 64 newtypes separated by Some, independently of YAML's depth budget.
// Other formats can also hand the same non-null node back indefinitely.
const MAX_WRAPPERS: u8 = 128;

#[derive(Clone, Copy)]
struct Chain<'a> {
    remaining: u8,
    exhausted: &'a Cell<bool>,
    replay: Option<Replay>,
    #[cfg(feature = "deserialize")]
    claims: crate::de::AnchorClaims,
}

impl<'a, D> Buffered<'a, D> {
    fn new(de: D, exhausted: &'a Cell<bool>) -> Self {
        Self {
            de,
            chain: Chain {
                remaining: MAX_WRAPPERS,
                exhausted,
                replay: serde_replay(std::any::type_name::<D>()),
                #[cfg(feature = "deserialize")]
                claims: crate::de::AnchorClaims::default(),
            },
        }
    }

    fn wrapper<V, E: de::Error>(&mut self, visitor: V) -> Result<Transparent<'a, V>, E> {
        let Some(remaining) = self.chain.remaining.checked_sub(1) else {
            self.chain.exhausted.set(true);
            return Err(E::custom(WRAPPER_LIMIT));
        };
        self.chain.remaining = remaining;
        Ok(Transparent {
            visitor,
            chain: self.chain,
        })
    }
}

macro_rules! delegate {
    ($($method:ident $(($($arg:ident: $ty:ty),+))?),+ $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(
                self,
                $($($arg: $ty,)+)?
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                self.de.$method($($($arg,)+)? visitor)
            }
        )+
    };
}

// Only Serde replay needs collection depth tracking and guarded map keys.
// Other formats receive the original visitor and all typed hints.
macro_rules! collection {
    ($($method:ident $(($($arg:ident: $ty:ty),+))?),+ $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(
                self,
                $($($arg: $ty,)+)?
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                let Some(replay) = self.chain.replay else {
                    return self.de.$method($($($arg,)+)? visitor);
                };
                let visitor = Collection {
                    visitor,
                    replay,
                    exhausted: self.chain.exhausted,
                };
                self.de.$method($($($arg,)+)? visitor)
            }
        )+
    };
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Buffered<'_, D> {
    type Error = D::Error;

    delegate! {
        deserialize_any, deserialize_bool, deserialize_char,
        deserialize_i8, deserialize_i16, deserialize_i32, deserialize_i64,
        deserialize_u8, deserialize_u16, deserialize_u32, deserialize_u64,
        deserialize_f32, deserialize_f64, deserialize_str, deserialize_string,
        deserialize_bytes, deserialize_byte_buf, deserialize_unit,
        deserialize_unit_struct(name: &'static str),
        deserialize_enum(name: &'static str, variants: &'static [&'static str]),
        deserialize_identifier, deserialize_ignored_any,
    }

    fn is_human_readable(&self) -> bool {
        self.de.is_human_readable()
    }

    // Content stores integers through i64/u64 but its 128-bit methods return
    // "not supported". The original visitor can widen either sign without a cast.
    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.chain.replay.is_some() {
            self.de.deserialize_any(visitor)
        } else {
            self.de.deserialize_i128(visitor)
        }
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.chain.replay.is_some() {
            self.de.deserialize_any(visitor)
        } else {
            self.de.deserialize_u128(visitor)
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        mut self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        #[cfg(feature = "deserialize")]
        let _depth = if self.chain.replay.is_some()
            && matches!(self.chain.claims.classify(name), NewtypeKind::Ordinary)
        {
            buffered_depth::enter_level::<D::Error>()?
        } else {
            None
        };
        let visitor = self.wrapper::<_, D::Error>(visitor)?;
        self.de.deserialize_newtype_struct(name, visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let visitor = self.wrapper::<_, D::Error>(visitor)?;
        self.de.deserialize_option(visitor)
    }

    collection! {
        deserialize_seq,
        deserialize_tuple(len: usize),
        deserialize_tuple_struct(name: &'static str, len: usize),
        deserialize_map,
        deserialize_struct(name: &'static str, fields: &'static [&'static str]),
    }
}

/// Keep the same node's remaining allowance through newtypes and Some.
struct Transparent<'a, V> {
    visitor: V,
    chain: Chain<'a>,
}

// Some formats supply a scalar or collection directly for a newtype.
// Preserve all callbacks, including borrowed text and bytes.
macro_rules! scalar_visits {
    ($($method:ident: $ty:ty),+ $(,)?) => {
        $(
            fn $method<E: de::Error>(self, value: $ty) -> Result<Self::Value, E> {
                self.visitor.$method(value)
            }
        )+
    };
}

impl<'de, V: Visitor<'de>> Visitor<'de> for Transparent<'_, V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.visitor.expecting(f)
    }

    scalar_visits! {
        visit_bool: bool, visit_char: char,
        visit_i8: i8, visit_i16: i16, visit_i32: i32, visit_i64: i64, visit_i128: i128,
        visit_u8: u8, visit_u16: u16, visit_u32: u32, visit_u64: u64, visit_u128: u128,
        visit_f32: f32, visit_f64: f64,
        visit_str: &str, visit_borrowed_str: &'de str, visit_string: String,
        visit_bytes: &[u8], visit_borrowed_bytes: &'de [u8], visit_byte_buf: Vec<u8>,
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        self.visitor.visit_map(map)
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        self.visitor.visit_seq(seq)
    }

    fn visit_enum<A: de::EnumAccess<'de>>(self, data: A) -> Result<Self::Value, A::Error> {
        self.visitor.visit_enum(data)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.visitor.visit_newtype_struct(Buffered {
            de,
            chain: self.chain,
        })
    }

    fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.visitor.visit_some(Buffered {
            de,
            chain: self.chain,
        })
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.visitor.visit_none()
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        self.visitor.visit_unit()
    }

    // Serde's FlatMapDeserializer uses this hidden hook instead of visit_some.
    // Forward it deliberately so a flattened Spanned<Option<T>> can claim its
    // fields. Check this hook when updating Serde, as it is outside its public API.
    fn __private_visit_untagged_option<D>(self, de: D) -> Result<Self::Value, ()>
    where
        D: Deserializer<'de>,
    {
        self.visitor.__private_visit_untagged_option(Buffered {
            de,
            chain: self.chain,
        })
    }
}

/// Wait for Serde to confirm the collection. Merely trying a sequence variant
/// against a scalar must not record a breach and invalidate a later variant.
struct Collection<'a, V> {
    visitor: V,
    replay: Replay,
    exhausted: &'a Cell<bool>,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for Collection<'_, V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.visitor.expecting(f)
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        #[cfg(feature = "deserialize")]
        let _depth = buffered_depth::enter_level::<A::Error>()?;
        self.visitor.visit_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        // A flattened field reads entries from the already active mapping.
        let map = WithBufferedKeys(map, self.exhausted);
        if self.replay == Replay::Flattened {
            return self.visitor.visit_map(map);
        }
        #[cfg(feature = "deserialize")]
        let _depth = buffered_depth::enter_level::<A::Error>()?;
        self.visitor.visit_map(map)
    }
}

/// A key can itself be a newtype that re-enters the same scalar. Pass the
/// original seed a guarded deserializer for every key, without inspecting it.
struct WithBufferedKeys<'a, A>(A, &'a Cell<bool>);

impl<'de, A: MapAccess<'de>> MapAccess<'de> for WithBufferedKeys<'_, A> {
    type Error = A::Error;

    fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error>
    where
        K: DeserializeSeed<'de>,
    {
        self.0.next_key_seed(KeySeed(seed, self.1))
    }

    fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value, A::Error>
    where
        V: DeserializeSeed<'de>,
    {
        self.0.next_value_seed(seed)
    }

    fn size_hint(&self) -> Option<usize> {
        self.0.size_hint()
    }
}

/// Each key starts a fresh chain of wrappers.
struct KeySeed<'a, S>(S, &'a Cell<bool>);

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for KeySeed<'_, S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.0.deserialize(Buffered::new(de, self.1))
    }
}

#[cfg(test)]
mod tests {
    use super::{Buffered, Replay, serde_replay};
    use serde_core::de::value::Error;
    use serde_core::de::{self, Visitor};
    use std::cell::Cell;

    #[test]
    fn serde_replay_deserializers_are_recognized() {
        for (name, kind) in [
            ("content::ContentDeserializer<E>", Replay::Value),
            ("content::ContentRefDeserializer<E>", Replay::Value),
            ("FlatMapDeserializer<E>", Replay::Flattened),
        ] {
            let name = format!("serde::private::de::{name}");
            assert_eq!(serde_replay(&name), Some(kind), "{name}");
        }
    }

    #[test]
    fn other_deserializers_are_not_mistaken_for_serde_replay() {
        for name in [
            "serde_saphyr::de::deserializer::YamlDeserializer",
            "&mut serde_json::de::Deserializer<serde_json::read::StrRead>",
            "serde_core::de::value::MapAccessDeserializer<A>",
            "serde::private::de::content::ContentVisitor",
            "other::private::de::content::ContentDeserializer<E>",
            "wrapper::Deserializer<serde::private::de::content::ContentDeserializer<E>>",
        ] {
            assert_eq!(serde_replay(name), None, "{name}");
        }
    }

    /// Report a type mismatch using the visitor supplied by the caller.
    #[derive(Clone, Copy)]
    struct RejectingFormat {
        human_readable: bool,
    }

    impl<'de> de::Deserializer<'de> for RejectingFormat {
        type Error = Error;

        fn is_human_readable(&self) -> bool {
            self.human_readable
        }

        fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            Err(de::Error::invalid_type(de::Unexpected::Unit, &visitor))
        }

        serde_core::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map struct enum identifier ignored_any
        }
    }

    #[test]
    fn buffered_forwards_is_human_readable() {
        use serde_core::de::Deserializer;

        let exhausted = Cell::new(false);
        for human_readable in [false, true] {
            let format = RejectingFormat { human_readable };
            let buffered = Buffered::new(format, &exhausted);
            assert_eq!(buffered.is_human_readable(), human_readable);
        }
    }

    #[test]
    fn transparent_forwards_expecting_in_type_errors() {
        use serde_core::de::Deserialize;

        let format = RejectingFormat {
            human_readable: true,
        };
        // deserialize_option wraps the original visitor in Transparent.
        let plain = Option::<u16>::deserialize(format).unwrap_err();
        let buffered = super::deserialize::<Option<u16>, _>(format).unwrap_err();
        assert_eq!(buffered.to_string(), plain.to_string());
    }

    #[test]
    fn transparent_preserves_each_scalar_callback() {
        // Check the callback as well as the payload. Serde's defaults can widen
        // integers or fall back from borrowed and owned strings to visit_str.
        macro_rules! check {
            ($($method:ident($ty:ty) => $sample:expr,)+) => {
                struct Probe;

                impl Visitor<'static> for Probe {
                    type Value = &'static str;

                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        f.write_str("a scalar")
                    }

                    $(
                        fn $method<E: de::Error>(self, actual: $ty) -> Result<Self::Value, E> {
                            let expected: $ty = $sample;
                            assert_eq!(actual, expected);
                            Ok(stringify!($method))
                        }
                    )+
                }

                let exhausted = Cell::new(false);
                $(
                    let mut de = Buffered::new((), &exhausted);
                    let visitor = de.wrapper::<_, Error>(Probe).unwrap();
                    let received = visitor.$method::<Error>($sample).unwrap();
                    assert_eq!(received, stringify!($method));
                )+
            };
        }

        check! {
            visit_bool(bool) => true,
            visit_char(char) => 'λ',
            visit_i8(i8) => i8::MIN,
            visit_i16(i16) => i16::MIN,
            visit_i32(i32) => i32::MIN,
            visit_i64(i64) => i64::MIN,
            visit_i128(i128) => i128::MIN,
            visit_u8(u8) => u8::MAX,
            visit_u16(u16) => u16::MAX,
            visit_u32(u32) => u32::MAX,
            visit_u64(u64) => u64::MAX,
            visit_u128(u128) => u128::MAX,
            visit_f32(f32) => 1.25,
            visit_f64(f64) => -2.5,
            visit_str(&str) => "temporary",
            visit_borrowed_str(&'static str) => "borrowed",
            visit_string(String) => String::from("owned"),
            visit_bytes(&[u8]) => b"\x00\xff",
            visit_borrowed_bytes(&'static [u8]) => b"\x80\x01",
            visit_byte_buf(Vec<u8>) => vec![0, 255],
        }
    }

    #[test]
    fn transparent_forwards_sequences_and_enums_from_newtypes() {
        use serde_core::de::value::{EnumAccessDeserializer, SeqDeserializer, StrDeserializer};
        use serde_core::de::{Deserializer, VariantAccess};

        struct Payload;

        impl<'de> Visitor<'de> for Payload {
            type Value = ();

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a sequence or enum")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                assert_eq!(seq.next_element::<u8>()?, Some(7));
                assert_eq!(seq.next_element::<u8>()?, None);
                Ok(())
            }

            fn visit_enum<A: de::EnumAccess<'de>>(self, data: A) -> Result<(), A::Error> {
                let (name, variant) = data.variant::<String>()?;
                assert_eq!(name, "Ready");
                variant.unit_variant()
            }
        }

        let exhausted = Cell::new(false);
        let seq = SeqDeserializer::<_, Error>::new([7u8].into_iter());
        Buffered::new(seq, &exhausted)
            .deserialize_newtype_struct("List", Payload)
            .unwrap();

        let variant = StrDeserializer::<Error>::new("Ready");
        let data = EnumAccessDeserializer::new(variant);
        Buffered::new(data, &exhausted)
            .deserialize_newtype_struct("State", Payload)
            .unwrap();
    }
}
