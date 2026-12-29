use serde_core::de::{self, Deserialize, Deserializer, Visitor};

use super::INTERNAL_SPANNED_MARKER;

/// The first key tells `Spanned<T>` how to interpret a nonempty map.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FirstKey {
    /// The internal marker introduces the `value`, `referenced` and `defined`
    /// fields. Recognizing it requires no owned string.
    Marker,
    /// The map belongs to `T`. Serde buffered it without source locations.
    User(
        /// The original key, owned so `PrependMapAccess` can replay it to
        /// `T` after the visitor returns. Its value is still in the map.
        String,
    ),
}

/// Distinguishes the synthetic `Spanned<T>` map from a user map buffered by Serde.
///
/// Asking for a `String` copies the static marker once per spanned node. Asking
/// for `&'de str` would reject the transient `visit_str` used by `SpannedMapAccess`.
/// Compare the marker while the string is available. Only a real key needs to
/// survive this call so `PrependMapAccess` can replay it to `T` after flattening.
struct FirstKeyVisitor;

impl<'de> Deserialize<'de> for FirstKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_string(FirstKeyVisitor)
    }
}

impl Visitor<'_> for FirstKeyVisitor {
    type Value = FirstKey;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E: de::Error>(self, key: &str) -> Result<FirstKey, E> {
        Ok(match key {
            INTERNAL_SPANNED_MARKER => FirstKey::Marker,
            _ => FirstKey::User(key.to_owned()),
        })
    }

    fn visit_string<E: de::Error>(self, key: String) -> Result<FirstKey, E> {
        Ok(match key.as_str() {
            INTERNAL_SPANNED_MARKER => FirstKey::Marker,
            _ => FirstKey::User(key),
        })
    }

    // Preserve the UTF-8 byte inputs accepted by String::deserialize.
    fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<FirstKey, E> {
        let key = std::str::from_utf8(bytes)
            .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))?;
        self.visit_str(key)
    }

    fn visit_byte_buf<E: de::Error>(self, bytes: Vec<u8>) -> Result<FirstKey, E> {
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
        let FirstKey::User(saved) = FirstKeyVisitor.visit_string::<Error>(key).unwrap() else {
            panic!("expected a user key");
        };
        assert_eq!(saved.as_ptr(), ptr);
    }

    #[test]
    fn byte_keys_follow_string_semantics() {
        let marker = INTERNAL_SPANNED_MARKER.as_bytes();
        let borrowed = |bytes: &[u8]| FirstKeyVisitor.visit_bytes::<Error>(bytes);
        let owned = |bytes: &[u8]| FirstKeyVisitor.visit_byte_buf::<Error>(bytes.to_vec());

        assert_eq!(borrowed(marker).unwrap(), FirstKey::Marker);
        assert_eq!(owned(marker).unwrap(), FirstKey::Marker);
        let user = FirstKey::User("value".into());
        assert_eq!(borrowed(b"value").unwrap(), user);
        assert_eq!(owned(b"value").unwrap(), user);
        assert!(borrowed(&[0xff]).is_err());
        assert!(owned(&[0xff]).is_err());
    }
}
