//! Span-aware wrapper types.
//!
//! `Spanned<T>` lets you deserialize a value together with the source location
//! (line/column) of the YAML node it came from.
//!
//! This is especially useful for config validation errors, where you want to
//! point at the exact place in the YAML. Many configuration errors are not
//! "invalid YAML", but rather "valid YAML with an invalid value". Using
//! `Spanned` shows where the invalid value came from.
//!
//! ```rust
//! # #[cfg(feature = "deserialize")]
//! # {
//! use serde::Deserialize;
//!
//! #[derive(Debug, Deserialize)]
//! struct Cfg {
//!     timeout: serde_saphyr::Spanned<u64>,
//! }
//!
//! let cfg: Cfg = serde_saphyr::from_str("timeout: 5\n").unwrap();
//! assert_eq!(cfg.timeout.value, 5);
//! assert_eq!(cfg.timeout.referenced.line(), 1);
//! assert_eq!(cfg.timeout.referenced.column(), 10);
//! # }
//! ```

mod buffered;

use serde_core::de::{self, Deserializer};
use serde_core::{Deserialize, Serialize};

use crate::Location;

/// Identifies the synthetic map supplied directly by the YAML deserializer.
pub(crate) const INTERNAL_SPANNED_MARKER: &str = "__serde_saphyr_private_spanned";

/// A value paired with source locations describing where it came from. Spanned locations
/// are specified in character positions and, when possible, in byte offsets as well. Byte offsets
/// are available for string sources but not reader sources.
///
/// # Example
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize)]
/// struct Cfg {
///     timeout: serde_saphyr::Spanned<u64>,
/// }
///
/// let cfg: Cfg = serde_saphyr::from_str("timeout: 5\n").unwrap();
/// assert_eq!(cfg.timeout.value, 5);
/// assert_eq!(cfg.timeout.referenced.line(), 1);
/// assert_eq!(cfg.timeout.referenced.column(), 10);
/// # }
/// ```
///
/// # Location semantics for YAML aliases and merges
///
/// `Spanned<T>` exposes two locations:
///
/// - `referenced`: where the value is referenced/used in the YAML.
///   - For aliases (`*a`): this is the location of the alias token.
///   - For merge-derived values (`<<`): this is the location of the merge entry
///     (typically the `<<: *a` site).
/// - `defined`: where the value is defined in YAML.
///   - For plain values: equals `referenced`.
///   - For aliases: points to the anchored definition.
///   - For merge-derived values: points to the originating scalar in the merged
///     mapping.
///
/// # Limitation with `#[serde(flatten)]`, `#[serde(untagged)]`, and `#[serde(tag = "...")]`
///
/// Serde buffers flattened fields and the contents of untagged and internally
/// tagged enums. For values read from this buffer, both `referenced` and `defined`
/// are `Location::UNKNOWN` (line 0, column 0). Fields read directly from YAML
/// retain their locations even when another field is flattened.
///
/// A buffered map accepts the same key types in the first entry as in later
/// entries, including borrowed strings, numbers and tuples. Keys matching the
/// private span marker are ordinary data. A flattened `Spanned<Struct>` takes
/// the same fields as the plain struct, leaving the rest for later fields.
///
/// Serde's buffer stores integers from `i64::MIN` through `u64::MAX`.
/// `Spanned<i128>` and `Spanned<u128>` can widen buffered integers that fit
/// the target type. This works through options and newtypes and for map keys.
/// Nested map values, struct fields and sequence or tuple elements use
/// Serde's own integer handling without this extra widening.
///
/// ## Workaround for untagged/internally-tagged enums: Wrap the entire enum
///
/// Instead of putting `Spanned<T>` inside each variant, wrap the whole enum:
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// use serde::Deserialize;
/// use serde_saphyr::Spanned;
///
/// #[derive(Debug, Deserialize)]
/// #[serde(untagged)]
/// pub enum Payload {
///     StringVariant { message: String },
///     IntVariant { count: u32 },
/// }
///
/// // Use Spanned<Payload> instead of Spanned<T> inside variants
/// let yaml = "message: hello";
/// let result: Spanned<Payload> = serde_saphyr::from_str(yaml).unwrap();
/// assert_eq!(result.referenced.line(), 1);
/// # }
/// ```
///
/// ## Alternative: Use externally tagged enums (serde default)
///
/// Externally tagged enums (the default) work with `Spanned<T>` inside variants:
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// use serde::Deserialize;
/// use serde_saphyr::Spanned;
///
/// #[derive(Debug, Deserialize)]
/// pub enum Payload {
///     StringVariant { message: Spanned<String> },
///     IntVariant { count: Spanned<u32> },
/// }
///
/// let yaml = "StringVariant:\n  message: hello";
/// let result: Payload = serde_saphyr::from_str(yaml).unwrap();
/// match result {
///     Payload::StringVariant { message } => {
///         assert_eq!(&message.value, "hello");
///         assert_eq!(message.referenced.line(), 2);
///     }
///     _ => panic!("Expected StringVariant"),
/// }
/// # }
/// ```
///
/// ## Alternative: Use adjacently tagged enums
///
/// Put the tag before the content to keep locations inside the variant.
/// If the content comes first, Serde buffers it until it knows the variant.
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// use serde::Deserialize;
/// use serde_saphyr::Spanned;
///
/// #[derive(Debug, Deserialize)]
/// #[serde(tag = "type", content = "data")]
/// pub enum Payload {
///     StringVariant { message: Spanned<String> },
///     IntVariant { count: Spanned<u32> },
/// }
///
/// let yaml = "type: StringVariant\ndata:\n  message: hello";
/// let result: Payload = serde_saphyr::from_str(yaml).unwrap();
/// match result {
///     Payload::StringVariant { message } => {
///         assert_eq!(&message.value, "hello");
///         assert_eq!(message.referenced.line(), 3);
///     }
///     _ => panic!("Expected StringVariant"),
/// }
/// # }
/// ```
///
/// # Depth limits
///
/// During YAML replay, `Budget::max_depth` applies to ordinary newtypes and
/// collections read by `Spanned<T>` unless an adapter replaces the YAML error
/// type. The same internal wrapper exemptions apply as in direct YAML reads.
///
/// When reading from a Serde buffer or another format such as JSON,
/// `Spanned<T>` limits consecutive option and newtype requests to 128 per
/// value. Each buffered map key starts a fresh count. This bounds recursion
/// even through `erased-serde` or with YAML budgets disabled. The limit also
/// applies when the format consumes input for each wrapper. Exceeding it
/// returns an error even if a flattened option would otherwise yield `None`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Spanned<T> {
    pub value: T,
    pub referenced: Location,
    pub defined: Location,
}

impl<T> Spanned<T> {
    #[must_use]
    pub const fn new(value: T, referenced: Location, defined: Location) -> Self {
        Self {
            value,
            referenced,
            defined,
        }
    }
}

impl<'de, T> Deserialize<'de> for Spanned<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct SpannedVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T> de::Visitor<'de> for SpannedVisitor<T>
        where
            T: Deserialize<'de>,
        {
            type Value = Spanned<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a span-aware newtype wrapper")
            }

            fn visit_newtype_struct<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: Deserializer<'de>,
            {
                // Serde buffers and other formats expose the payload here. Asking for a
                // second newtype would consume another wrapper in formats such as RON.
                buffered::deserialize(deserializer)
                    .map(|value| Spanned::new(value, Location::UNKNOWN, Location::UNKNOWN))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: de::MapAccess<'de>,
            {
                /// Checks the name of the next synthesized field in place, so that
                /// recognizing it requires no owned string.
                struct FieldName(&'static str);

                impl<'de> de::DeserializeSeed<'de> for FieldName {
                    type Value = ();

                    fn deserialize<D>(self, deserializer: D) -> Result<(), D::Error>
                    where
                        D: Deserializer<'de>,
                    {
                        deserializer.deserialize_identifier(self)
                    }
                }

                impl de::Visitor<'_> for FieldName {
                    type Value = ();

                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        write!(f, "the Spanned<T> field `{}`", self.0)
                    }

                    fn visit_str<E>(self, name: &str) -> Result<(), E>
                    where
                        E: de::Error,
                    {
                        if name == self.0 {
                            Ok(())
                        } else {
                            Err(E::invalid_value(de::Unexpected::Str(name), &self))
                        }
                    }
                }

                fn field<'de, A>(map: &mut A, name: &'static str) -> Result<(), A::Error>
                where
                    A: de::MapAccess<'de>,
                {
                    map.next_key_seed(FieldName(name))?
                        .ok_or_else(|| de::Error::missing_field(name))
                }

                // The YAML deserializer supplies these fields directly in a fixed order.
                // Reading the marker as a bool keeps it out of serde_ignored callbacks.
                field(&mut map, INTERNAL_SPANNED_MARKER)?;
                if !map.next_value::<bool>()? {
                    return Err(de::Error::custom("invalid Spanned<T> marker"));
                }
                field(&mut map, "value")?;
                let value = map.next_value()?;
                field(&mut map, "referenced")?;
                let referenced = map.next_value()?;
                field(&mut map, "defined")?;
                let defined = map.next_value()?;

                Ok(Spanned::new(value, referenced, defined))
            }
        }

        deserializer
            .deserialize_newtype_struct("__yaml_spanned", SpannedVisitor(std::marker::PhantomData))
    }
}

impl<T> Serialize for Spanned<T>
where
    T: Serialize,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde_core::Serializer,
    {
        // `Spanned<T>` is a deserialization helper that records source locations.
        // When serializing, we emit the wrapped value only.
        self.value.serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Present a synthetic map directly to the newtype visitor, as YAML does.
    struct Representation(&'static str);

    impl<'de> Deserializer<'de> for Representation {
        type Error = serde_json::Error;

        fn deserialize_any<V>(self, visitor: V) -> Result<V::Value, Self::Error>
        where
            V: de::Visitor<'de>,
        {
            serde_json::Deserializer::from_str(self.0).deserialize_any(visitor)
        }

        fn deserialize_newtype_struct<V>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value, Self::Error>
        where
            V: de::Visitor<'de>,
        {
            assert_eq!(name, "__yaml_spanned");
            self.deserialize_any(visitor)
        }

        serde_core::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf option unit unit_struct seq tuple
            tuple_struct map struct enum identifier ignored_any
        }
    }

    fn read(representation: &'static str) -> Result<Spanned<u32>, serde_json::Error> {
        Spanned::deserialize(Representation(representation))
    }

    #[test]
    fn deserialize_spanned_reads_the_synthesized_fields() {
        let spanned = read(
            r#"{
                "__serde_saphyr_private_spanned": true,
                "value": 42,
                "referenced": { "line": 1, "column": 2 },
                "defined": { "line": 3, "column": 4 }
            }"#,
        )
        .unwrap();

        assert_eq!(spanned.value, 42);
        assert_eq!(spanned.referenced.line(), 1);
        assert_eq!(spanned.referenced.column(), 2);
        assert_eq!(spanned.defined.line(), 3);
        assert_eq!(spanned.defined.column(), 4);
    }

    #[test]
    fn deserialize_spanned_checks_the_marker_value() {
        let err = read(r#"{ "__serde_saphyr_private_spanned": false }"#).unwrap_err();
        assert!(err.to_string().contains("invalid Spanned<T> marker"));
    }

    #[test]
    fn deserialize_spanned_rejects_fields_out_of_order() {
        // A map without the marker, an unknown field, a duplicate and a swapped pair.
        for (representation, expected) in [
            (r#"{ "value": 1 }"#, "`__serde_saphyr_private_spanned`"),
            (
                r#"{ "__serde_saphyr_private_spanned": true, "unknown": true }"#,
                "`value`",
            ),
            (
                r#"{ "__serde_saphyr_private_spanned": true, "value": 1, "value": 2 }"#,
                "`referenced`",
            ),
            (
                r#"{
                    "__serde_saphyr_private_spanned": true,
                    "value": 1,
                    "defined": { "line": 3, "column": 4 },
                    "referenced": { "line": 1, "column": 2 }
                }"#,
                "`referenced`",
            ),
        ] {
            let err = read(representation).unwrap_err().to_string();
            let expected = format!("expected the Spanned<T> field {expected}");
            assert!(err.contains(&expected), "{err}");
        }
    }

    #[test]
    fn deserialize_spanned_rejects_missing_fields() {
        for (representation, missing) in [
            ("{}", "__serde_saphyr_private_spanned"),
            (r#"{ "__serde_saphyr_private_spanned": true }"#, "value"),
            (
                r#"{ "__serde_saphyr_private_spanned": true, "value": 1 }"#,
                "referenced",
            ),
            (
                r#"{
                    "__serde_saphyr_private_spanned": true,
                    "value": 1,
                    "referenced": { "line": 1, "column": 2 }
                }"#,
                "defined",
            ),
        ] {
            let err = read(representation).unwrap_err().to_string();
            assert!(err.contains(&format!("missing field `{missing}`")), "{err}");
        }
    }

    #[test]
    fn spanned_preserves_raw_json() {
        use serde_json::value::RawValue;

        // RawValue requests a newtype and receives its raw JSON via visit_map.
        // Reconstructing the value would lose the spacing and exponent spelling.
        let input = r#"{"n": 1.20e+03, "items": [ 1, 2 ]}"#;
        let owned: Spanned<Box<RawValue>> = serde_json::from_str(input).unwrap();
        assert_eq!(owned.value.get(), input);
        assert_eq!(owned.referenced, Location::UNKNOWN);
        assert_eq!(owned.defined, Location::UNKNOWN);

        let borrowed: Spanned<&RawValue> = serde_json::from_str(input).unwrap();
        assert!(std::ptr::eq(borrowed.value.get(), input));
    }

    #[test]
    fn spanned_preserves_json_i128_extremes() {
        for value in [i128::MIN, i128::MAX] {
            let signed: Spanned<i128> = serde_json::from_str(&value.to_string()).unwrap();
            assert_eq!(signed.value, value);
        }
    }

    #[test]
    fn deserialize_spanned_reads_plain_values_from_other_deserializers() {
        // A non-YAML deserializer retains its own typed integer support.
        let wide: Spanned<u128> = serde_json::from_str(&u128::MAX.to_string()).unwrap();
        assert_eq!(wide.value, u128::MAX);
        let some: Spanned<Option<u32>> = serde_json::from_str("42").unwrap();
        assert_eq!(
            some,
            Spanned::new(Some(42), Location::UNKNOWN, Location::UNKNOWN)
        );

        let text: Spanned<&str> = serde_json::from_str(r#""borrowed""#).unwrap();
        assert_eq!(text.value, "borrowed");

        // Spelling the synthesized map in the data does not forge locations.
        let json = r#"{
            "__serde_saphyr_private_spanned": true,
            "value": 42,
            "referenced": { "line": 1, "column": 2 },
            "defined": { "line": 3, "column": 4 }
        }"#;
        assert!(serde_json::from_str::<Spanned<u32>>(json).is_err());
        let map: Spanned<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert_eq!(map.value["value"], 42);
        assert_eq!(map.value.as_object().unwrap().len(), 4);
        assert_eq!(map.referenced, Location::UNKNOWN);
        assert_eq!(map.defined, Location::UNKNOWN);
    }
}
