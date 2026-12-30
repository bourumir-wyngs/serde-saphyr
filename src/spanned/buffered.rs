//! Keep Serde's typed requests while restoring integer widening and checking
//! the depth of wrappers, collections and map keys at the replay boundary.

use serde_core::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, Visitor};

/// Serde's buffer has no public type or capability flag. Limit the workaround
/// to its replay deserializers, as we do for ContentVisitor in the YAML reader.
/// Other formats must keep their own newtype syntax and 128-bit number support.
pub(super) fn deserialize<'de, T, D>(de: D) -> Result<T, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    if serde_replay(std::any::type_name::<D>()).is_some() {
        T::deserialize(Buffered::new(de))
    } else {
        T::deserialize(de)
    }
}

/// The replay deserializers that Serde's derive code hands out.
#[derive(Debug, PartialEq, Eq)]
enum Replay {
    /// A buffered value: ContentDeserializer or ContentRefDeserializer.
    Value,
    /// The entries left for a flattened field: FlatMapDeserializer.
    Flattened,
}

/// Recognize a replay deserializer by its type name.
///
/// Serde 1.0.220–224 use `__private`, later releases use `private`.
/// Match the outer type only. An adapter may mention a replay deserializer
/// in its generic arguments while providing different behavior itself.
#[inline]
fn serde_replay(name: &str) -> Option<Replay> {
    let rest = name
        .strip_prefix("serde::private::de::")
        .or_else(|| name.strip_prefix("serde::__private::de::"))?;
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
struct Buffered<D> {
    de: D,
    remaining: u8,
}

// An Option or newtype can hand the same non-null node back indefinitely.
// Allow 64 newtypes separated by Some, independently of YAML's depth budget.
// This limit also applies when an adapter such as erased-serde changes the
// error type or the document's YAML budget is disabled.
const MAX_WRAPPERS: u8 = 128;

impl<D> Buffered<D> {
    fn new(de: D) -> Self {
        Self {
            de,
            remaining: MAX_WRAPPERS,
        }
    }

    fn wrapper<V, E: de::Error>(&self, visitor: V) -> Result<Transparent<V>, E> {
        let remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| E::custom("too many wrappers around one buffered value"))?;
        Ok(Transparent { visitor, remaining })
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

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Buffered<D> {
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
        self.de.deserialize_any(visitor)
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.de.deserialize_any(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        #[cfg(feature = "deserialize")]
        let _depth = crate::de::buffered_depth::enter_level::<D::Error>()?;
        let visitor = self.wrapper::<_, D::Error>(visitor)?;
        self.de.deserialize_newtype_struct(name, visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        let visitor = self.wrapper::<_, D::Error>(visitor)?;
        self.de.deserialize_option(visitor)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.de.deserialize_seq(Collection::new::<D>(visitor))
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.de
            .deserialize_tuple(len, Collection::new::<D>(visitor))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.de
            .deserialize_tuple_struct(name, len, Collection::new::<D>(visitor))
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.de.deserialize_map(Collection::new::<D>(visitor))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.de
            .deserialize_struct(name, fields, Collection::new::<D>(visitor))
    }
}

/// Keep the same node's remaining allowance through newtypes and Some.
struct Transparent<V> {
    visitor: V,
    remaining: u8,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for Transparent<V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.visitor.expecting(f)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.visitor.visit_newtype_struct(Buffered {
            de,
            remaining: self.remaining,
        })
    }

    fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.visitor.visit_some(Buffered {
            de,
            remaining: self.remaining,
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
            remaining: self.remaining,
        })
    }
}

/// Wait for Serde to confirm the collection. Merely trying a sequence variant
/// against a scalar must not record a breach and invalidate a later variant.
struct Collection<V> {
    visitor: V,
    #[cfg(feature = "deserialize")]
    flattened: bool,
}

impl<V> Collection<V> {
    fn new<D>(visitor: V) -> Self {
        Self {
            visitor,
            #[cfg(feature = "deserialize")]
            flattened: serde_replay(std::any::type_name::<D>()) == Some(Replay::Flattened),
        }
    }
}

impl<'de, V: Visitor<'de>> Visitor<'de> for Collection<V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.visitor.expecting(f)
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        #[cfg(feature = "deserialize")]
        let _depth = crate::de::buffered_depth::enter_level::<A::Error>()?;
        self.visitor.visit_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        // A flattened field reads entries from the already active mapping.
        #[cfg(feature = "deserialize")]
        let _depth = if self.flattened {
            None
        } else {
            crate::de::buffered_depth::enter_level::<A::Error>()?
        };
        self.visitor.visit_map(WithBufferedKeys(map))
    }
}

/// A key can itself be a newtype that re-enters the same scalar. Pass the
/// original seed a guarded deserializer for every key, without inspecting it.
struct WithBufferedKeys<A>(A);

impl<'de, A: MapAccess<'de>> MapAccess<'de> for WithBufferedKeys<A> {
    type Error = A::Error;

    fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error>
    where
        K: DeserializeSeed<'de>,
    {
        self.0.next_key_seed(KeySeed(seed))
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
struct KeySeed<S>(S);

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for KeySeed<S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.0.deserialize(Buffered::new(de))
    }
}

#[cfg(test)]
mod tests {
    use super::{Replay, serde_replay};

    #[test]
    fn serde_replay_deserializers_are_recognized_under_both_module_names() {
        for module in ["serde::private::de::", "serde::__private::de::"] {
            for (name, kind) in [
                ("content::ContentDeserializer<E>", Replay::Value),
                ("content::ContentRefDeserializer<E>", Replay::Value),
                ("FlatMapDeserializer<E>", Replay::Flattened),
            ] {
                let name = format!("{module}{name}");
                assert_eq!(serde_replay(&name), Some(kind), "{name}");
            }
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
}
