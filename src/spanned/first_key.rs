use serde_core::de::value::BorrowedStrDeserializer;
use serde_core::de::{self, Deserialize, DeserializeSeed, Deserializer, IntoDeserializer, Visitor};

use super::INTERNAL_SPANNED_MARKER;

/// The first key tells `Spanned<T>` how to interpret a nonempty map.
#[derive(Debug, PartialEq)]
pub(super) enum FirstKey<'de> {
    /// The internal marker introduces the `value`, `referenced` and `defined`
    /// fields. Recognizing it requires no owned string.
    Marker,
    /// Serde buffered a user map without locations. Its first value is still pending.
    User(UserKey<'de>),
}

/// A scalar key consumed while checking for the marker, before we know which
/// key type `T` will request. Only the first key needs to be saved for replay.
#[derive(Debug, PartialEq)]
pub(super) enum UserKey<'de> {
    /// The input outlives the visitor, so the target can borrow the key.
    Borrowed(&'de str),
    /// Transient text must be copied. Owned text can reuse its buffer.
    Owned(String),
    Bool(bool),
    Signed(i64),
    Unsigned(u64),
    Float(f64),
    Null,
}

impl<'de> UserKey<'de> {
    /// Give the target's key seed the scalar kind supplied by Serde.
    pub(super) fn replay<K, E>(self, seed: K) -> Result<K::Value, E>
    where
        K: DeserializeSeed<'de>,
        E: de::Error,
    {
        match self {
            // IntoDeserializer for &str calls visit_str and loses the input lifetime.
            Self::Borrowed(s) => seed.deserialize(BorrowedStrDeserializer::new(s)),
            Self::Owned(s) => seed.deserialize(s.into_deserializer()),
            Self::Bool(v) => seed.deserialize(v.into_deserializer()),
            Self::Signed(v) => seed.deserialize(v.into_deserializer()),
            Self::Unsigned(v) => seed.deserialize(v.into_deserializer()),
            Self::Float(v) => seed.deserialize(v.into_deserializer()),
            Self::Null => seed.deserialize(().into_deserializer()),
        }
    }
}

/// Distinguishes the synthetic `Spanned<T>` map from a user map buffered by Serde.
///
/// Asking for a string would reject numeric and Boolean keys before the target
/// map sees them. Compare text in place so the transient marker emitted by
/// `SpannedMapAccess` needs no allocation, and retain borrows from the input.
struct FirstKeyVisitor;

impl<'de> Deserialize<'de> for FirstKey<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(FirstKeyVisitor)
    }
}

impl<'de> Visitor<'de> for FirstKeyVisitor {
    type Value = FirstKey<'de>;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a scalar mapping key")
    }

    fn visit_borrowed_str<E: de::Error>(self, key: &'de str) -> Result<Self::Value, E> {
        Ok(match key {
            INTERNAL_SPANNED_MARKER => FirstKey::Marker,
            _ => FirstKey::User(UserKey::Borrowed(key)),
        })
    }

    fn visit_str<E: de::Error>(self, key: &str) -> Result<Self::Value, E> {
        Ok(match key {
            INTERNAL_SPANNED_MARKER => FirstKey::Marker,
            _ => FirstKey::User(UserKey::Owned(key.to_owned())),
        })
    }

    fn visit_string<E: de::Error>(self, key: String) -> Result<Self::Value, E> {
        Ok(match key.as_str() {
            INTERNAL_SPANNED_MARKER => FirstKey::Marker,
            _ => FirstKey::User(UserKey::Owned(key)),
        })
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
        Ok(FirstKey::User(UserKey::Bool(v)))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        Ok(FirstKey::User(UserKey::Signed(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(FirstKey::User(UserKey::Unsigned(v)))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        Ok(FirstKey::User(UserKey::Float(v)))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(FirstKey::User(UserKey::Null))
    }

    // Preserve the UTF-8 byte inputs accepted by String::deserialize.
    fn visit_borrowed_bytes<E: de::Error>(self, bytes: &'de [u8]) -> Result<Self::Value, E> {
        let key = std::str::from_utf8(bytes)
            .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
        self.visit_borrowed_str(key)
    }

    fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
        let key = std::str::from_utf8(bytes)
            .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
        self.visit_str(key)
    }

    fn visit_byte_buf<E: de::Error>(self, bytes: Vec<u8>) -> Result<Self::Value, E> {
        let key = String::from_utf8(bytes)
            .map_err(|e| E::invalid_value(de::Unexpected::Bytes(e.as_bytes()), &self))?;
        self.visit_string(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_core::de::value::Error;

    #[test]
    fn owned_user_key_reuses_its_buffer() {
        let key = String::from("settings");
        let ptr = key.as_ptr();
        let saved = FirstKeyVisitor.visit_string::<Error>(key).unwrap();
        let FirstKey::User(UserKey::Owned(saved)) = saved else {
            panic!("expected a user key");
        };
        assert_eq!(saved.as_ptr(), ptr);
    }

    #[test]
    fn float_and_null_keys_retain_their_scalar_kind() {
        let seed = std::marker::PhantomData::<serde_json::Value>;
        for literal in ["1.5", "null"] {
            let FirstKey::User(key) = serde_json::from_str(literal).unwrap() else {
                panic!("expected a scalar key");
            };
            let value = key.replay::<_, Error>(seed).unwrap();
            assert_eq!(value.to_string(), literal);
        }
    }

    #[test]
    fn byte_keys_follow_string_semantics() {
        let marker = INTERNAL_SPANNED_MARKER.as_bytes();
        let transient = |bytes: &[u8]| FirstKeyVisitor.visit_bytes::<Error>(bytes);
        let owned = |bytes: &[u8]| FirstKeyVisitor.visit_byte_buf::<Error>(bytes.to_vec());

        assert_eq!(transient(marker).unwrap(), FirstKey::Marker);
        assert_eq!(owned(marker).unwrap(), FirstKey::Marker);
        let user = FirstKey::User(UserKey::Owned("value".into()));
        assert_eq!(transient(b"value").unwrap(), user);
        assert_eq!(owned(b"value").unwrap(), user);
        assert!(transient(&[0xff]).is_err());
        assert!(owned(&[0xff]).is_err());

        let borrowed = |bytes| FirstKeyVisitor.visit_borrowed_bytes::<Error>(bytes);
        assert_eq!(borrowed(marker).unwrap(), FirstKey::Marker);
        assert_eq!(
            borrowed(b"value").unwrap(),
            FirstKey::User(UserKey::Borrowed("value"))
        );
        assert!(borrowed(&[0xff]).is_err());
    }
}
