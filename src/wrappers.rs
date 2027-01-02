use serde_core::de::{self, Deserialize, Deserializer, Visitor};
use std::fmt;
use std::marker::PhantomData;

/// Force a sequence to be emitted in flow style: `[a, b, c]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowSeq<T>(pub T);

/// Force a mapping to be emitted in flow style: `{k1: v1, k2: v2}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowMap<T>(pub T);

pub(crate) const NAME_BINARY: &str = "__yaml_binary";
pub(crate) const EXPECTED_BINARY: &str = "a !!binary scalar";
pub(crate) const BINARY_AS_TEXT: &str = "a string";

/// Emit and require a base64 scalar with the YAML `!!binary` tag.
///
/// Serialization accepts any `T: AsRef<[u8]>`, including borrowed slices.
/// Deserialization passes the decoded buffer to `T: TryFrom<Vec<u8>>`.
/// For example, `[u8; N]` requires exactly `N` bytes and `String` requires UTF-8.
///
/// The resolved tag must be `tag:yaml.org,2002:binary`. Untagged strings,
/// integer sequences and the local tag `!binary` are rejected. A tag policy
/// that forbids `!!binary` rejects the input before decoding.
///
/// Direct fields need no special options. For flattened fields and enum
/// payloads that Serde buffers before choosing a type, pass
/// `options! { preserve_binary_in_enums_and_flatten: true }` or
/// `serde_yaml! { preserve_binary_in_enums_and_flatten: true }`. By default the buffer
/// contains text, which cannot prove the tag was present.
/// `serde_path_to_error` and `serde_ignored` preserve the buffer visitor's type.
/// `erased-serde` hides it, so buffered fields cannot recover the binary tag.
///
/// Other binary formats can use their native Serde byte buffers. JSON emits
/// an array of numbers, which this wrapper rejects on input along with strings.
///
/// ```rust
/// # #[cfg(all(feature = "serialize", feature = "deserialize"))]
/// # {
/// use serde_saphyr::{Binary, from_str, to_string};
///
/// let yaml = to_string(&Binary(b"hello")).unwrap();
/// assert_eq!(yaml, "!!binary aGVsbG8=\n");
/// let Binary(bytes): Binary<[u8; 5]> = from_str(&yaml).unwrap();
/// assert_eq!(&bytes, b"hello");
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Binary<T>(pub T);

// Keep the set of supported types closed without exposing a numeric dependency.
pub(crate) trait RadixInteger: Copy + TryInto<u128> + serde_core::Serialize {}

macro_rules! impl_radix_integer {
    ($($ty:ty),+) => {
        $(impl RadixInteger for $ty {})+
    };
}
impl_radix_integer!(
    u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize
);

/// Write a primitive integer in octal, for example `0o700` for Unix permissions.
///
/// Reads integers like `T`. Unprefixed digits are decimal, so `440` becomes
/// `0o670`. For Unix mode 440, write `0o440`. Enable `legacy_octal_numbers`
/// to read `0700` as octal. Negative values are written in decimal.
/// Use `Tagged<Octal<T>>` to preserve the tag in `!mode 0o700`.
///
/// The `0o` prefix is YAML 1.2 syntax. Some YAML 1.1 readers, including
/// PyYAML's `safe_load`, read `0o700` as a string and `0xff` as an integer.
/// Use a plain integer field for decimal output when targeting these readers.
///
/// ```rust
/// # #[cfg(all(feature = "serialize", feature = "deserialize"))]
/// # {
/// use serde_saphyr::{Octal, from_str, to_string};
///
/// let mode = from_str::<Octal<u32>>("448").unwrap();
/// assert_eq!(mode.0, 0o700);
/// assert_eq!(to_string(&mode).unwrap(), "0o700\n");
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Octal<T>(pub T);

/// Write a primitive integer in lowercase hexadecimal, for example `0xff`.
///
/// Like [`Octal`], this reads unprefixed digits as decimal and writes negative
/// values in decimal. Use `Tagged<Hex<T>>` to preserve the tag in `!mask 0xff`.
///
/// ```rust
/// # #[cfg(all(feature = "serialize", feature = "deserialize"))]
/// # {
/// use serde_saphyr::{Hex, from_str, to_string};
///
/// let mask = from_str::<Hex<u16>>("0o377").unwrap();
/// assert_eq!(mask.0, 255);
/// assert_eq!(to_string(&mask).unwrap(), "0xff\n");
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hex<T>(pub T);

/// Force a string value to be emitted in double-quoted style.
///
/// This wrapper is transparent during deserialization: the inner value is
/// deserialized normally and placed into `DoubleQuoted<T>`. `DoubleQuoted<T>` implements
/// Serde traits only for string-like `T` values.
///
/// ```rust
/// # #[cfg(feature = "serialize")]
/// # {
/// use serde::Serialize;
/// use serde_saphyr::DoubleQuoted;
///
/// #[derive(Serialize)]
/// struct Config {
///     value: DoubleQuoted<String>,
/// }
///
/// let cfg = Config { value: DoubleQuoted("plain text".to_string()) };
/// let yaml = serde_saphyr::to_string(&cfg).unwrap();
/// assert_eq!(yaml, "value: \"plain text\"\n");
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoubleQuoted<T>(pub T);

/// Force a string value to be emitted in a single-quoted style. This provides additional
/// safety constraints, as serializer rejects control characters and other values that require
/// double-quoted string escaping.
///
/// This wrapper is transparent during deserialization: the inner value is
/// deserialized normally and placed into `SingleQuoted<T>`. `SingleQuoted<T>` implements
/// Serde traits only for string-like `T` values.
///
/// Serialization fails if the value cannot be represented
/// safely in YAML single-quoted style.
///
/// ```rust
/// # #[cfg(feature = "serialize")]
/// # {
/// use serde::Serialize;
/// use serde_saphyr::SingleQuoted;
///
/// #[derive(Serialize)]
/// struct Config {
///     value: SingleQuoted<String>,
/// }
///
/// let cfg = Config { value: SingleQuoted("plain text".to_string()) };
/// let yaml = serde_saphyr::to_string(&cfg).unwrap();
/// assert_eq!(yaml, "value: 'plain text'\n");
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SingleQuoted<T>(pub T);

/// Add an empty line after the wrapped value when serializing.
///
/// This wrapper is transparent during deserialization and can be nested with
/// other wrappers like `Commented`, `FlowSeq`, etc.
/// ```rust
/// # #[cfg(feature = "serialize")]
/// # {
/// use serde::Serialize;
/// use serde_saphyr::SpaceAfter;
///
/// #[derive(Serialize)]
/// struct Config {
///     first: SpaceAfter<i32>,
///     second: i32,
/// }
///
/// let cfg = Config { first: SpaceAfter(1), second: 2 };
/// let yaml = serde_saphyr::to_string(&cfg).unwrap();
/// // The output will have an empty line after "first: 1"
/// # }
/// ```
/// The empty line is cosmetic and never becomes part of the value: it is omitted after a block
/// scalar that keeps its trailing line breaks (`|+`), where it would extend the string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceAfter<T>(pub T);

/// Serialize `None` as YAML tilde (`~`) while otherwise behaving like `Option<T>`.
///
/// `Some(value)` is serialized transparently as `value`. `None` is serialized
/// as `~` instead of the serializer's regular null spelling. Deserialization
/// delegates to `Option<T>`, so `~`, `null`, and empty YAML values all become
/// `NullableTilde(None)`.
///
/// ```rust
/// # #[cfg(feature = "serialize")]
/// # {
/// use serde::Serialize;
/// use serde_saphyr::NullableTilde;
///
/// #[derive(Serialize)]
/// struct Config {
///     maybe: NullableTilde<String>,
/// }
///
/// let cfg = Config { maybe: NullableTilde(None) };
/// let yaml = serde_saphyr::to_string(&cfg).unwrap();
/// assert_eq!(yaml, "maybe: ~\n");
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NullableTilde<T>(pub Option<T>);

/// Attach an inline YAML comment to a value when serializing.
///
/// Requires the `comments` feature, which is enabled by default.
///
/// This wrapper lets you annotate a scalar with an inline YAML comment that is
/// emitted after the value when using block style. The typical form is:
/// `value # comment`. This is the most useful when deserializing the anchor
/// reference (so a human reader can see what a referenced value represents).
///
/// Comment is also captured into its field when deserializing YAML.
///
/// Behavior
/// - Block style (default): the comment appears after the scalar on the same line.
/// - Flow style (inside `[ ... ]` or `{ ... }`): comments are suppressed to keep
///   the flow representation compact and unambiguous.
/// - Complex values (sequences/maps/structs): the comment is ignored; only the
///   inner value is serialized to preserve indentation and layout.
/// - Empty blank lines in comments are preserved. Captured comment lines are joined
///   with `\n`, including empty `#` lines.
/// - Deserialization of `Commented<T>` captures nearby source comments when the
///   `serde-saphyr` deserializer can provide them. Other deserializers treat it
///   transparently and produce an empty comment string.
/// - Comment capture is use-site oriented for replayed YAML. Comments from an
///   anchor definition are not copied through aliases or merge keys; a field
///   materialized by `<<: *defaults` does not inherit comments that were written
///   above the field inside `&defaults`.
/// - For container values, comments attached to the parent value itself are
///   captured only by `Commented<Container>` and are not inherited by the first
///   child field or element. A comment inside the container, directly above a
///   child key or element, is captured by that child.
/// - When an alias to a container is used as a nested value, leading comments
///   above the alias follow the same inside-container rule. For example,
///   `root:\n  # comment\n  *defaults` leaves the comment available to the
///   expanded container's first child rather than capturing it on the alias use.
///
/// Examples
///
/// Basic scalar with a comment in block style:
/// ```rust
/// # #[cfg(feature = "serialize")]
/// # {
/// use serde::Serialize;
///
/// // Re-exported from the crate root
/// use serde_saphyr::Commented;
///
/// let out = serde_saphyr::to_string(&Commented(42, "answer".to_string())).unwrap();
/// assert_eq!(out, "42 # answer\n");
/// # }
/// ```
///
/// As a mapping value, still inline:
/// ```rust
/// # #[cfg(feature = "serialize")]
/// # {
/// use serde::Serialize;
/// use serde_saphyr::Commented;
///
/// #[derive(Serialize)]
/// struct S { xn: Commented<i32> }
///
/// let s = S { xn: Commented(5, "send five starships first".into()) };
/// let out = serde_saphyr::to_string(&s).unwrap();
/// assert_eq!(out, "xn: 5 # send five starships first\n");
/// # }
/// ```
///
/// *Important*: Comments are suppressed in flow contexts (no `#` appears), and
/// ignored for complex inner values during serialization. During deserialization,
/// parent-side comments on a container such as `root: # comment` are captured by
/// `Commented<Container>` only; comments inside the container, directly above the
/// first child key or element, remain available to that child. The same applies
/// to leading comments above a nested alias whose target is a container.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg(feature = "comments")]
pub struct Commented<T>(pub T, pub String);

/// Capture and emit the resolved YAML tag attached to a value.
///
/// The first field contains the value and the second contains its resolved tag.
/// `Some(tag)` is how an arbitrary tag is put on a node: the serializer emits it
/// as that node's explicit tag. `None` requests no tag and serializes exactly as
/// the unwrapped `T` would, which is also what deserializing an untagged node
/// produces.
///
/// Resolution deliberately discards source spelling: for example, `!!str` is
/// captured as `Some("tag:yaml.org,2002:str")`, while a local tag such as
/// `!widget` is captured as `Some("!widget")`. A `%TAG` directive can expand
/// a handle to a local tag or a global tag URI. A present tag always has a
/// non-empty resolved identity; `Some("")` is invalid when serializing rather
/// than an alternative spelling of `None`.
///
/// During serialization, a resolved global tag URI is emitted using YAML's
/// verbatim form (`!<...>`). This preserves the resolved tag identity across a
/// round trip, but does not reproduce tag handles or `%TAG` directives. Local
/// tags are emitted directly. A non-local identity must have valid absolute-URI
/// structure; characters requiring URI escaping are percent-encoded on output.
///
/// With the `comments` feature, `Tagged<Commented<T>>` and
/// `Commented<Tagged<T>>` are both supported. Tag capture remains subject to the
/// deserializer's normal tag semantics and `tag_policy` option.
///
/// # Clashing tags
///
/// A YAML node carries at most one tag, and serializing certain values produces
/// a tag without being asked: `!!binary` for a byte buffer, or the variant tag
/// emitted under the `tagged_enums` option. Where such a generated tag meets the
/// wrapper's own on one node, they must match or wrappers' own tag must
/// be `None`. Otherwise, error is reported.
///
/// Deserializers other than serde-saphyr do not provide YAML tag metadata; when
/// used with one of them, `Tagged<T>` behaves transparently and gets `None` as
/// its tag.
///
/// ```rust
/// # #[cfg(all(feature = "serialize", feature = "deserialize"))]
/// # {
/// use serde_saphyr::{Tagged, from_str, to_string};
///
/// let value: Tagged<String> = from_str("!!str value").unwrap();
/// assert_eq!(
///     value,
///     Tagged("value".into(), Some("tag:yaml.org,2002:str".into())),
/// );
/// assert_eq!(
///     to_string(&value).unwrap(),
///     "!<tag:yaml.org,2002:str> value\n",
/// );
///
/// # #[cfg(feature = "comments")]
/// # {
/// use serde_saphyr::Commented;
///
/// let tagged_comment: Tagged<Commented<String>> =
///     from_str("!widget value # note").unwrap();
/// assert_eq!(
///     tagged_comment,
///     Tagged(
///         Commented("value".into(), "note".into()),
///         Some("!widget".into()),
///     ),
/// );
///
/// let commented_tag: Commented<Tagged<String>> =
///     from_str("!widget value # note").unwrap();
/// assert_eq!(
///     commented_tag,
///     Commented(
///         Tagged("value".into(), Some("!widget".into())),
///         "note".into(),
///     ),
/// );
/// # }
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tagged<T>(pub T, pub Option<String>);

#[cfg(all(feature = "garde", feature = "comments"))]
impl<T: garde::Validate> garde::Validate for Commented<T> {
    type Context = T::Context;

    fn validate_into(
        &self,
        ctx: &Self::Context,
        parent: &mut dyn FnMut() -> garde::Path,
        report: &mut garde::Report,
    ) {
        self.0.validate_into(ctx, parent, report);
    }
}

#[cfg(feature = "garde")]
impl<T: garde::Validate> garde::Validate for Tagged<T> {
    type Context = T::Context;

    fn validate_into(
        &self,
        ctx: &Self::Context,
        parent: &mut dyn FnMut() -> garde::Path,
        report: &mut garde::Report,
    ) {
        self.0.validate_into(ctx, parent, report);
    }
}

#[cfg(all(feature = "validator", feature = "comments"))]
impl<T: validator::Validate> validator::Validate for Commented<T> {
    fn validate(&self) -> Result<(), validator::ValidationErrors> {
        self.0.validate()
    }
}

#[cfg(feature = "validator")]
impl<T: validator::Validate> validator::Validate for Tagged<T> {
    fn validate(&self) -> Result<(), validator::ValidationErrors> {
        self.0.validate()
    }
}

#[cfg(all(feature = "validator", feature = "comments"))]
impl<'v_a, T: validator::ValidateArgs<'v_a>> validator::ValidateArgs<'v_a> for Commented<T> {
    type Args = T::Args;

    fn validate_with_args(&self, args: Self::Args) -> Result<(), validator::ValidationErrors> {
        self.0.validate_with_args(args)
    }
}

#[cfg(feature = "validator")]
impl<'v_a, T: validator::ValidateArgs<'v_a>> validator::ValidateArgs<'v_a> for Tagged<T> {
    type Args = T::Args;

    fn validate_with_args(&self, args: Self::Args) -> Result<(), validator::ValidationErrors> {
        self.0.validate_with_args(args)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for FlowSeq<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        T::deserialize(deserializer).map(FlowSeq)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for FlowMap<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        T::deserialize(deserializer).map(FlowMap)
    }
}

impl<'de, T: TryFrom<Vec<u8>>> Deserialize<'de> for Binary<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BinaryVisitor<T>(PhantomData<T>);

        impl<'de, T: TryFrom<Vec<u8>>> Visitor<'de> for BinaryVisitor<T> {
            type Value = Binary<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(EXPECTED_BINARY)
            }

            fn visit_newtype_struct<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                // Some text formats coerce strings to bytes on request. Keep
                // the original kind on replay while supporting binary formats
                // that require an explicit type hint.
                if deserializer.is_human_readable() {
                    deserializer.deserialize_any(self)
                } else {
                    deserializer.deserialize_byte_buf(self)
                }
            }

            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                // A string may contain a decoded payload. Keep it out of errors.
                Err(E::invalid_type(
                    de::Unexpected::Other(BINARY_AS_TEXT),
                    &self,
                ))
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
                // Untagged enums borrow the buffer while trying each variant.
                self.visit_byte_buf(bytes.to_vec())
            }

            fn visit_byte_buf<E: de::Error>(self, bytes: Vec<u8>) -> Result<Self::Value, E> {
                let len = bytes.len();
                T::try_from(bytes).map(Binary).map_err(|_| {
                    // An array conversion returns the original buffer on failure.
                    // Report the size and target without exposing the payload.
                    let unit = if len == 1 { "byte" } else { "bytes" };
                    let ty = std::any::type_name::<T>();
                    let expected = if ty == std::any::type_name::<String>() {
                        "a UTF-8 string"
                    } else {
                        ty
                    };
                    let size = format!("{len} {unit}");
                    E::invalid_value(de::Unexpected::Other(&size), &expected)
                })
            }
        }

        deserializer.deserialize_newtype_struct(NAME_BINARY, BinaryVisitor(PhantomData))
    }
}

impl<'de, T: RadixInteger + Deserialize<'de>> Deserialize<'de> for Octal<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self)
    }
}

impl<'de, T: RadixInteger + Deserialize<'de>> Deserialize<'de> for Hex<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self)
    }
}

impl<'de, T> Deserialize<'de> for DoubleQuoted<T>
where
    T: Deserialize<'de> + AsRef<str>,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        T::deserialize(deserializer).map(DoubleQuoted)
    }
}

impl<'de, T> Deserialize<'de> for SingleQuoted<T>
where
    T: Deserialize<'de> + AsRef<str>,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        T::deserialize(deserializer).map(SingleQuoted)
    }
}

#[cfg(feature = "comments")]
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Commented<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct CommentedVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for CommentedVisitor<T> {
            type Value = Commented<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a commented YAML value")
            }

            fn visit_newtype_struct<D>(
                self,
                deserializer: D,
            ) -> std::result::Result<Self::Value, D::Error>
            where
                D: Deserializer<'de>,
            {
                T::deserialize(deserializer).map(|value| Commented(value, String::new()))
            }

            fn visit_seq<A>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error>
            where
                A: de::SeqAccess<'de>,
            {
                let value = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let comment = seq.next_element()?.unwrap_or_default();
                Ok(Commented(value, comment))
            }
        }

        deserializer.deserialize_newtype_struct("__yaml_commented", CommentedVisitor(PhantomData))
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Tagged<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct TaggedVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for TaggedVisitor<T> {
            type Value = Tagged<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged YAML value")
            }

            fn visit_newtype_struct<D>(
                self,
                deserializer: D,
            ) -> std::result::Result<Self::Value, D::Error>
            where
                D: Deserializer<'de>,
            {
                T::deserialize(deserializer).map(|value| Tagged(value, None))
            }

            fn visit_seq<A>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error>
            where
                A: de::SeqAccess<'de>,
            {
                let value = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let tag: Option<String> = seq.next_element()?;
                Ok(Tagged(value, tag))
            }
        }

        deserializer.deserialize_newtype_struct("__yaml_tagged", TaggedVisitor(PhantomData))
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for SpaceAfter<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        T::deserialize(deserializer).map(SpaceAfter)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for NullableTilde<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        Option::<T>::deserialize(deserializer).map(NullableTilde)
    }
}

#[cfg(all(test, feature = "deserialize"))]
mod tests {
    use serde::Deserialize;

    #[cfg(feature = "comments")]
    use crate::Commented;
    use crate::{DoubleQuoted, FlowMap, FlowSeq, NullableTilde, SingleQuoted, SpaceAfter, Tagged};

    #[derive(Debug, Deserialize, PartialEq)]
    struct WrappersDoc {
        seq: FlowSeq<Vec<u32>>,
        map: FlowMap<std::collections::BTreeMap<String, u32>>,
        after: SpaceAfter<String>,
        nullable_tilde_none: NullableTilde<String>,
        nullable_tilde_some: NullableTilde<String>,
        #[cfg(feature = "comments")]
        commented: Commented<bool>,
        double_quoted: DoubleQuoted<String>,
        single_quoted: SingleQuoted<String>,
    }

    #[test]
    fn wrappers_remain_deserializable_without_serialize() {
        let value: WrappersDoc = crate::from_str(
            "seq: [1, 2]\nmap: {a: 1}\nafter: hello\nnullable_tilde_none: ~\nnullable_tilde_some: value\ncommented: true\ndouble_quoted: value\nsingle_quoted: value\n",
        )
        .unwrap();

        assert_eq!(value.seq, FlowSeq(vec![1, 2]));
        assert_eq!(value.after, SpaceAfter("hello".to_string()));
        assert_eq!(value.nullable_tilde_none, NullableTilde(None));
        assert_eq!(
            value.nullable_tilde_some,
            NullableTilde(Some("value".to_string()))
        );
        #[cfg(feature = "comments")]
        assert_eq!(value.commented, Commented(true, String::new()));
        assert_eq!(value.double_quoted, DoubleQuoted("value".to_string()));
        assert_eq!(value.single_quoted, SingleQuoted("value".to_string()));
        assert_eq!(value.map.0.get("a"), Some(&1));
    }

    #[test]
    fn tagged_is_transparent_for_non_yaml_deserializers() {
        let value: Tagged<u32> = serde_json::from_str("5").unwrap();

        assert_eq!(value, Tagged(5, None));
    }
}
