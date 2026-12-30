//! Preserve the map or scalar that Serde buffered. The adapter only intervenes
//! for integer widening and newtypes that can re-enter the same buffered node.

use serde_core::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, Visitor};

/// Serde's buffer has no public type or capability flag. Limit the workaround
/// to its replay deserializers, as we do for ContentVisitor in the YAML reader.
/// Other formats must keep their own newtype syntax and 128-bit number support.
pub(super) fn deserialize<'de, T, D>(de: D) -> Result<T, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    let name = std::any::type_name::<D>();
    let bare = name.split_once('<').map_or(name, |(name, _)| name);
    if bare.contains("::private::de::")
        && (bare.ends_with("::ContentDeserializer")
            || bare.ends_with("::ContentRefDeserializer")
            || bare.ends_with("::FlatMapDeserializer"))
    {
        T::deserialize(Buffered(de))
    } else {
        T::deserialize(de)
    }
}

/// Keep typed requests intact. In particular a flattened struct must call
/// `deserialize_struct` to claim its fields and leave the rest for its siblings.
struct Buffered<D>(D);

macro_rules! delegate {
    ($($method:ident $(($($arg:ident: $ty:ty),+))?),+ $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(
                self,
                $($($arg: $ty,)+)?
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                self.0.$method($($($arg,)+)? visitor)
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
        deserialize_seq, deserialize_tuple(len: usize),
        deserialize_tuple_struct(name: &'static str, len: usize),
        deserialize_struct(name: &'static str, fields: &'static [&'static str]),
        deserialize_enum(name: &'static str, variants: &'static [&'static str]),
        deserialize_identifier, deserialize_ignored_any,
    }

    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }

    // Content stores integers through i64/u64 but its 128-bit methods return
    // "not supported". The original visitor can widen either sign without a cast.
    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_any(visitor)
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_any(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        #[cfg(feature = "deserialize")]
        let _depth = crate::de::buffered_depth::enter_newtype::<D::Error>()?;
        self.0
            .deserialize_newtype_struct(name, Transparent(visitor))
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        // A flattened field takes entries from the active mapping. Only a
        // nested map represents another YAML container.
        #[cfg(feature = "deserialize")]
        let _depth = crate::de::buffered_depth::enter_map::<D>();
        self.0.deserialize_map(Transparent(visitor))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_option(Transparent(visitor))
    }
}

/// Newtypes and Some can both hand back the same node without consuming it.
/// Keep the adapter through those callbacks, including Option under flatten.
struct Transparent<V>(V);

impl<'de, V: Visitor<'de>> Visitor<'de> for Transparent<V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.expecting(f)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.0.visit_newtype_struct(Buffered(de))
    }

    fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.0.visit_some(Buffered(de))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        self.0.visit_map(WithBufferedKeys(map))
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.0.visit_none()
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        self.0.visit_unit()
    }

    fn __private_visit_untagged_option<D>(self, de: D) -> Result<Self::Value, ()>
    where
        D: Deserializer<'de>,
    {
        self.0.__private_visit_untagged_option(Buffered(de))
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
        self.0.next_key_seed(Buffered(seed))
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

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for Buffered<S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        self.0.deserialize(Buffered(de))
    }
}
