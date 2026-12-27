use std::collections::{HashSet, VecDeque};
use std::{borrow::Cow, fmt};

use granit_parser::ScalarStyle;
use serde_core::de::{self, Deserializer as _, IntoDeserializer, Visitor};

use super::base64::decode_base64_yaml;
use super::cfg::Cfg;
#[cfg(feature = "comments")]
use super::commented_deser;
use super::error::{
    Error, MappingStartGuard, MissingFieldLocationGuard, TransformReason, clear_ended_mapping_start,
};
#[cfg(feature = "properties")]
use super::events::PropertyInterpolation;
use super::events::{
    Ev, Events, RecordedEvents, ReplayEvents, attach_alias_locations_if_missing, eof_with_loc,
    with_deferred_recursive_aliases,
};
use super::key_nodes::{
    KeyFingerprint, KeyNode, PendingEntry, apply_duplicate_key_policy_to_entries, capture_key_node,
    capture_simple_tagged_node_as_map_events, capture_value_events,
    is_empty_mapping_key_fingerprint, is_merge_key, pending_entries_from_live_events,
    tag_name_key_event, tagged_enum_variant_name, validate_no_merge_keys_in_node_events,
};
use super::live_events::validate_node_tag_kind;
#[cfg(feature = "properties")]
use super::options::PropertySyntax;
use super::options::{DuplicateKeyPolicy, MergeKeyPolicy, NonFiniteFloatPolicy};
#[cfg(feature = "path_map")]
use super::path_map::{PathRecorder, PathSegment};
#[cfg(feature = "properties")]
use super::properties::{interpolate_compose_style_with_limits, is_sole_unset_reference};
use super::properties_redaction::{
    ScalarRedactionCtx, record_scalar_redaction, with_interp_redaction_scope,
};
use super::spanned_deser;
use super::tagged_deser;
use super::tags::SfTag;
use crate::anchor_store::{self, AnchorKind};
#[cfg(feature = "properties")]
use crate::budget::BudgetBreach;
#[cfg(feature = "properties")]
use crate::de_error::budget_error;
use crate::location::{Location, Locations};
use crate::parse_scalars::{
    NumericSyntax, decimal_literal_is_nonzero, is_signed_nan, maybe_not_string, parse_int_signed,
    parse_int_unsigned, parse_true_false_ignore_case, parse_yaml11_bool, parse_yaml12_bool,
    parse_yaml12_float, scalar_is_null, scalar_is_nullish, try_parse_float_incl_overflow,
    yaml_trim,
};

struct TupleLenExpected {
    len: usize,
}

impl fmt::Display for TupleLenExpected {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "a tuple of size {}", self.len)
    }
}

impl de::Expected for TupleLenExpected {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

struct TupleLenVisitor<V> {
    inner: V,
    len: usize,
}

impl<'de, V> Visitor<'de> for TupleLenVisitor<V>
where
    V: Visitor<'de>,
{
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(formatter)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: de::SeqAccess<'de>,
    {
        let mut consumed = 0usize;
        let value = self.inner.visit_seq(CountingSeqAccess {
            inner: &mut seq,
            consumed: &mut consumed,
        })?;

        if seq.next_element::<de::IgnoredAny>()?.is_some() {
            return Err(<A::Error as de::Error>::invalid_length(
                consumed + 1,
                &TupleLenExpected { len: self.len },
            ));
        }

        Ok(value)
    }
}

struct CountingSeqAccess<'a, A> {
    inner: &'a mut A,
    consumed: &'a mut usize,
}

impl<'de, A> de::SeqAccess<'de> for CountingSeqAccess<'_, A>
where
    A: de::SeqAccess<'de>,
{
    type Error = A::Error;

    fn next_element_seed<T>(&mut self, seed: T) -> Result<Option<T::Value>, Self::Error>
    where
        T: de::DeserializeSeed<'de>,
    {
        let value = self.inner.next_element_seed(seed)?;
        if value.is_some() {
            *self.consumed += 1;
        }
        Ok(value)
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

fn skip_one_node_from_events(ev: &mut dyn Events<'_>) -> Result<(), Error> {
    let mut depth;
    match ev.next()? {
        Some(Ev::RecursiveAlias { location, .. }) => {
            return Err(Error::RecursiveReferencesRequireWeakTypes { location });
        }
        Some(Ev::Scalar { .. }) => return Ok(()),
        Some(Ev::SeqStart { .. } | Ev::MapStart { .. }) => depth = 1usize,
        Some(Ev::SeqEnd { location } | Ev::MapEnd { location }) => {
            return Err(Error::UnexpectedContainerEndWhileSkippingNode { location });
        }
        Some(Ev::Taken { location }) => {
            return Err(Error::unexpected("consumed event").with_location(location));
        }
        None => return Err(eof_with_loc(ev)),
    }

    while depth != 0 {
        match ev.next()? {
            Some(Ev::RecursiveAlias { location, .. }) => {
                return Err(Error::RecursiveReferencesRequireWeakTypes { location });
            }
            Some(Ev::SeqStart { .. } | Ev::MapStart { .. }) => depth += 1,
            Some(Ev::SeqEnd { .. } | Ev::MapEnd { .. }) => depth -= 1,
            Some(Ev::Scalar { .. }) => {}
            Some(Ev::Taken { location }) => {
                return Err(Error::unexpected("consumed event").with_location(location));
            }
            None => return Err(eof_with_loc(ev)),
        }
    }

    Ok(())
}

fn drain_remaining_sequence(ev: &mut dyn Events<'_>) -> Result<(), Error> {
    loop {
        match ev.peek()? {
            Some(Ev::SeqEnd { .. }) => {
                let _ = ev.next()?;
                return Ok(());
            }
            Some(_) => skip_one_node_from_events(ev)?,
            None => return Err(eof_with_loc(ev)),
        }
    }
}

/// Whether a mapping must remember the keys it has seen: duplicate-key policies and merge
/// expansion read them back, but passing duplicates through without merging never does.
fn remembers_seen_keys(cfg: &Cfg) -> bool {
    !matches!(cfg.dup_policy, DuplicateKeyPolicy::PassThrough)
        || cfg.merge_keys == MergeKeyPolicy::Merge
}

/// Whether `V` is Serde's private visitor for buffering an arbitrary value as
/// `Content`, as used by `#[serde(untagged)]` and `#[serde(flatten)]`.
///
/// This intentionally does not match every visitor in Serde's private
/// deserialization module. In particular, internally tagged enums use
/// `TaggedContentVisitor`, whose input mapping must remain unchanged.
fn is_serde_content_buffer<V>() -> bool {
    let name = std::any::type_name::<V>();
    // Recent rustc versions include the visitor's unused lifetime as `<'_>`;
    // older versions omit it from `type_name`.
    let bare_name = name
        .split_once('<')
        .map_or(name, |(bare_name, _)| bare_name);
    name.contains("::private::de::") && bare_name.ends_with("::ContentVisitor")
}

/// Byte buffering also works through adapters such as `serde_path_to_error`
/// and `serde_ignored`. Keep the local-tag dispatch above independent of this
/// opt-in check because it only recognizes an unwrapped visitor.
fn is_binary_content_buffer<V>() -> bool {
    std::any::type_name::<V>().contains("::private::de::content::ContentVisitor")
}

/// Recognize Serde's internally tagged enum visitor in the concrete type name.
/// Adapters such as `serde_path_to_error` retain the visitor as a type argument.
pub(super) fn is_serde_internal_tag_visitor<V>() -> bool {
    std::any::type_name::<V>().contains("::private::de::content::TaggedContentVisitor<")
}

/// The single map entry that stands in for a local tag.
struct TagEntry {
    /// The tag name, until the visitor reads it as the key.
    name: Option<String>,
    location: Location,
    /// The payload retains the original YAML node's key position.
    in_key: bool,
}

/// Selects how the deserializer presents map entries to a Serde visitor.
enum MapKind {
    /// Read key/value pairs from an ordinary YAML mapping.
    Map,
    /// Read struct fields, collapsing duplicates before visiting when `LastWins` is set.
    Struct,
    /// Use the resolved local tag name without its leading `!` as the only key.
    /// For `!Add 5`, the string holds `"Add"` and the event stream supplies `5`.
    Tagged(String),
    /// A local tag already buffered as a one-entry map for Serde.
    #[cfg(feature = "path_map")]
    BufferedTag,
}

#[cfg(feature = "path_map")]
struct PendingPathSegment {
    segment: PathSegment,
    // Only physical YAML keys have a key location. Local tags and
    // synthetic tuple indices can still introduce path segments.
    key: Option<Locations>,
}

/// Only the outermost strong wrapper of each kind owns a YAML node's identity.
/// Transparent wrappers and YAML tags preserve these claims. Children start fresh.
#[derive(Clone, Copy, Default)]
struct AnchorClaims {
    rc: bool,
    arc: bool,
    rc_recursive: bool,
    arc_recursive: bool,
}

/// The streaming Serde deserializer.
///
/// ## Important: this deserializer *borrows* and is only available in a closure
///
/// `YamlDeserializer` borrows from the YAML input processing state, so you generally
/// cannot construct and return it as a standalone value.
///
/// Instead, obtain it through the `with_deserializer_from_*` helpers, which provide a
/// [`crate::Deserializer`] (an alias for `YamlDeserializer`) **inside a closure**.
///
/// This is useful when you want to wrap the deserializer (for example, to collect
/// ignored fields or to add error context) while still deserializing into your target type.
///
/// ## Example
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize)]
/// struct Config {
///     host: String,
///     port: u16,
/// }
///
/// let yaml = "host: localhost\nport: 8080\n";
///
/// let cfg: Config = serde_saphyr::with_deserializer_from_str(yaml,
///     |de: serde_saphyr::Deserializer| {
///         Config::deserialize(de)
/// })?;
///
/// assert_eq!(cfg.port, 8080);
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
///
/// This type is *stateless* with respect to ownership: it borrows the underlying input
/// state (`'e`) and forwards Serde requests into it, translating YAML shapes into Serde calls.
// Where do values come from: From an `Events` stream (typically [`LiveEvents`])
// that yields simplified YAML events.
// Where do values go: Into a Serde `Visitor` provided by the caller's
// `T: Deserialize`, which drives how we walk the event stream and construct `T`.
pub struct YamlDeserializer<'de, 'e> {
    pub(super) ev: &'e mut dyn Events<'de>,
    pub(super) cfg: Cfg,
    /// True when deserializing a map key.
    in_key: bool,
    map_kind: MapKind,
    /// True when the recorded key node was exactly an empty mapping (`MapStart` followed by `MapEnd`).
    key_empty_map_node: bool,
    anchor_claims: AnchorClaims,
    /// Comments associated with a mapping key or sequence item.
    pub(super) pending_comments: Vec<Cow<'de, str>>,
    /// Same-line comments after a mapping key separator (`key:`).
    pub(super) pending_value_separator_comments: Vec<Cow<'de, str>>,
    /// Comments that appeared above the value node itself.
    pub(super) pending_value_comments: Vec<Cow<'de, str>>,

    #[cfg(feature = "path_map")]
    path_recorder: Option<&'e mut PathRecorder>,
}

struct ScalarView<'de> {
    /// Source spelling retained only when it differs from the effective value.
    original: Option<Cow<'de, str>>,
    effective: Cow<'de, str>,
    tag: SfTag,
    style: ScalarStyle,
    location: Location,
}

#[cfg(feature = "properties")]
impl PropertyInterpolation {
    fn accepts_scalar(&self, tag: SfTag, style: ScalarStyle) -> bool {
        tag != SfTag::Binary
            && if self.syntax().is_docker_compose() {
                tag.can_parse_into_string()
            } else {
                style.is_plain()
            }
    }

    /// How an interpolated scalar is resolved under the Compose syntaxes.
    ///
    /// Compose parses YAML before interpolation. An expanded string stays a string even
    /// when its contents look like null, a boolean, or a number. The non-specific tag
    /// preserves this for generic visitors while still allowing explicitly requested
    /// numeric types to parse the result.
    ///
    /// [`PropertySyntax::DockerComposeWithNulls`] instead tags a value that should be null
    /// (see its docs) as `!!null`, so every target treats it exactly like a literal null.
    /// Explicit and string-forcing tags are left alone by both modes.
    fn compose_expansion_tag(&self, raw: &str, effective: &str, tag: SfTag) -> SfTag {
        let syntax = self.syntax();
        if !syntax.is_docker_compose() || !tag.can_parse_into_string() || tag.forces_string() {
            return tag;
        }
        let becomes_null = syntax == PropertySyntax::DockerComposeWithNulls
            && (matches!(effective, "~" | "null" | "Null" | "NULL")
                || self
                    .property_map()
                    .is_some_and(|vars| is_sole_unset_reference(raw, vars, syntax)));
        if becomes_null {
            SfTag::Null
        } else {
            SfTag::NonSpecific
        }
    }

    /// Expand properties after the caller has checked scalar interpolation eligibility.
    fn expand<'s>(&self, value: Cow<'s, str>, location: Location) -> Result<Cow<'s, str>, Error> {
        let Some(vars) = self.property_map() else {
            return Ok(value);
        };
        let vars = vars.as_ref();
        let syntax = self.syntax();

        match interpolate_compose_style_with_limits(
            value,
            vars,
            syntax,
            self.max_expansion_depth(),
            self.max_total_work(),
            self.total_work(),
        ) {
            Ok(value) => Ok(value),
            Err(crate::properties::PropertyError::Unresolved(name)) => {
                Err(Error::UnresolvedProperty { name, location })
            }
            Err(crate::properties::PropertyError::InvalidName(name)) => {
                Err(Error::InvalidPropertyName { name, location })
            }
            Err(crate::properties::PropertyError::RequiredButUnset { name, message }) => {
                Err(Error::PropertyRequiredButUnset {
                    name,
                    message,
                    location,
                })
            }
            Err(crate::properties::PropertyError::RequiredButEmpty { name, message }) => {
                Err(Error::PropertyRequiredButEmpty {
                    name,
                    message,
                    location,
                })
            }
            Err(crate::properties::PropertyError::ExpansionDepthLimitExceeded {
                depth,
                max_depth,
            }) => {
                let breach = BudgetBreach::PropertyExpansionDepth { depth, max_depth };
                self.record_breach(breach.clone());
                Err(budget_error(breach).with_location(location))
            }
            Err(crate::properties::PropertyError::ExpansionWorkLimitExceeded {
                work,
                max_work,
            }) => {
                let breach = BudgetBreach::PropertyInterpolationWork { work, max_work };
                self.record_breach(breach.clone());
                Err(budget_error(breach).with_location(location))
            }
        }
    }
}

impl<'de> ScalarView<'de> {
    fn new(effective: Cow<'de, str>, tag: SfTag, style: ScalarStyle, location: Location) -> Self {
        Self {
            original: None,
            effective,
            tag,
            style,
            location,
        }
    }

    #[cfg(feature = "properties")]
    fn with_expansion(mut self, expanded: String, properties: &PropertyInterpolation) -> Self {
        let raw = std::mem::replace(&mut self.effective, Cow::Owned(expanded));
        if raw != self.effective {
            self.tag = properties.compose_expansion_tag(&raw, &self.effective, self.tag);
            self.original = Some(raw);
        }
        self
    }

    #[cfg(feature = "properties")]
    fn is_tagged_null(&self) -> bool {
        self.tag == SfTag::Null && crate::parse_scalars::is_null_spelling(&self.effective)
    }

    fn redaction_ctx(&self) -> Option<ScalarRedactionCtx> {
        self.original.as_ref().map(|raw| ScalarRedactionCtx {
            raw: raw.as_ref().to_owned(),
            effective: self.effective.as_ref().to_owned(),
        })
    }

    /// Recover omitted scalar text for string targets without changing the
    /// recorded events used for null inference and mapping-key comparison.
    fn into_string_value(self, null_as_string: bool) -> Cow<'de, str> {
        // Omission is preserved in the scalar style, including through alias replay.
        if null_as_string && self.original.is_none() && self.style.is_omitted() {
            Cow::Borrowed("")
        } else {
            self.effective
        }
    }
}

/// An integer resolved for a visitor that has not requested a specific Rust type.
enum ParsedInteger {
    Signed(i128),
    Unsigned(u128),
}

impl ParsedInteger {
    /// Parse trimmed `text` using `syntax`, returning an integer or an error at `location`.
    fn parse(text: &str, location: Location, syntax: NumericSyntax) -> Result<Self, Error> {
        if text.starts_with('-') {
            parse_int_signed(text, "i128", location, syntax).map(Self::Signed)
        } else {
            parse_int_unsigned(text, "u128", location, syntax).map(Self::Unsigned)
        }
    }

    /// Keep the 64-bit visitor for values it can represent.
    fn visit<'de, V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Self::Signed(value) => match i64::try_from(value) {
                Ok(value) => visitor.visit_i64(value),
                Err(_) => visitor.visit_i128(value),
            },
            Self::Unsigned(value) => match u64::try_from(value) {
                Ok(value) => visitor.visit_u64(value),
                Err(_) => visitor.visit_u128(value),
            },
        }
    }
}

fn decode_binary_string(value: &str, location: Location) -> Result<String, Error> {
    let bytes = decode_base64_yaml(value).map_err(|err| err.with_location(location))?;
    String::from_utf8(bytes).map_err(|_| Error::BinaryNotUtf8 { location })
}

/// Return the path spelling and definition site of a scalar mapping key.
/// Inspect the recorded events without asking the key seed to deserialize twice.
#[cfg(feature = "path_map")]
fn scalar_path_key(events: &[Ev<'_>], cfg: &Cfg) -> Option<(String, Location)> {
    let [
        Ev::Scalar {
            value,
            tag,
            style,
            location,
            ..
        },
    ] = events
    else {
        return None;
    };
    let name = if *tag == SfTag::Binary && !cfg.ignore_binary_tag_for_string {
        // String visitors receive decoded text. A byte visitor may accept a
        // non-UTF-8 key, in which case its base64 spelling remains usable.
        decode_binary_string(value, *location).unwrap_or_else(|_| value.to_string())
    } else if cfg.null_as_string && style.is_omitted() {
        String::new()
    } else {
        value.to_string()
    };
    Some((name, *location))
}

fn with_scalar_redaction<T>(
    ctx: Option<ScalarRedactionCtx>,
    f: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    if let Some(ctx) = ctx {
        record_scalar_redaction(ctx);
    }
    f()
}

/// Runs one nested deserialize boundary inside its own subtree redaction scope while also
/// seeding that scope with the immediate scalar context when available.
///
/// Called from sequence/map seed boundaries and enum newtype payload accessors so any error
/// raised after child deserialization can still redact interpolated values seen within that
/// subtree.
fn with_subtree_redaction<T>(
    ctx: Option<ScalarRedactionCtx>,
    f: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    with_interp_redaction_scope(|| with_scalar_redaction(ctx, f))
}

#[cfg(feature = "properties")]
pub(crate) fn with_root_redaction<'de, 'e, T>(
    mut de: YamlDeserializer<'de, 'e>,
    f: impl FnOnce(YamlDeserializer<'de, 'e>) -> Result<T, Error>,
) -> Result<T, Error> {
    let redaction_ctx = de.peek_scalar_redaction_ctx()?;
    with_subtree_redaction(redaction_ctx, || f(de))
}

#[cfg(not(feature = "properties"))]
pub(crate) fn with_root_redaction<'de, 'e, T>(
    de: YamlDeserializer<'de, 'e>,
    f: impl FnOnce(YamlDeserializer<'de, 'e>) -> Result<T, Error>,
) -> Result<T, Error> {
    f(de)
}

/// Deserialize a document unless its root denotes a null document.
///
/// Share the root scalar view between null detection and redaction so probing a document
/// does not add an interpolation pass. Application tags must reach the target's dispatch.
#[cfg_attr(not(feature = "properties"), allow(unused_mut))]
pub(crate) fn with_root_redaction_unless_null<'de, 'e, T>(
    mut de: YamlDeserializer<'de, 'e>,
    f: impl FnOnce(YamlDeserializer<'de, 'e>) -> Result<T, Error>,
) -> Result<Option<T>, Error> {
    if let Some(Ev::Scalar {
        value, tag, style, ..
    }) = de.ev.peek()?
    {
        let may_skip_null = matches!(tag, SfTag::None | SfTag::Null);
        if may_skip_null && scalar_is_null(tag, value, style) {
            let _ = de.ev.next()?;
            return Ok(None);
        }

        #[cfg(feature = "properties")]
        {
            let (tag, style) = (*tag, *style);
            if de.interpolation_possible(tag, style) {
                let Some(view) = de.peek_scalar_view()? else {
                    return Err(eof_with_loc(de.ev));
                };
                if may_skip_null && view.is_tagged_null() {
                    let _ = de.ev.next()?;
                    return Ok(None);
                }
                return with_subtree_redaction(view.redaction_ctx(), || f(de)).map(Some);
            }
        }
    }

    with_root_redaction(de, f).map(Some)
}

struct EnumScalarId<'de> {
    effective: Cow<'de, str>,
    original: Option<Cow<'de, str>>,
    location: Location,
}

impl<'de> EnumScalarId<'de> {
    fn from_view(view: ScalarView<'de>) -> Self {
        Self {
            effective: view.effective,
            original: view.original,
            location: view.location,
        }
    }

    fn from_name(name: String, location: Location) -> Self {
        Self {
            effective: Cow::Owned(name),
            original: None,
            location,
        }
    }
}

impl<'de> IntoDeserializer<'de, Error> for EnumScalarId<'de> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self::Deserializer {
        self
    }
}

impl<'de> de::Deserializer<'de> for EnumScalarId<'de> {
    type Error = Error;

    fn deserialize_any<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: Visitor<'de>,
    {
        self.deserialize_identifier(visitor)
    }

    fn deserialize_identifier<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: Visitor<'de>,
    {
        let ctx = self.original.map(|raw| ScalarRedactionCtx {
            raw: raw.into_owned(),
            effective: self.effective.as_ref().to_owned(),
        });
        let location = self.location;
        let effective = self.effective;
        with_scalar_redaction(ctx, move || match effective {
            Cow::Borrowed(value) => visitor.visit_borrowed_str(value),
            Cow::Owned(value) => visitor.visit_string(value),
        })
        .map_err(|err| err.with_location(location))
    }

    serde_core::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map struct enum
        ignored_any
    }
}

impl<'de, 'e> YamlDeserializer<'de, 'e> {
    /// Run a deserializer adapter or a [`DeserializeSeed`](serde_core::de::DeserializeSeed)
    /// while recording YAML paths. On success, return the callback result and the map.
    ///
    /// The empty path identifies the root scalar, sequence or mapping. A stream
    /// with no documents has no root, even if it deserializes as a null value.
    /// Values may borrow from the input independently of the owned path map.
    /// Recording peeks at the root first, so an initial read or parse error can
    /// be returned before the callback runs.
    ///
    /// Key segments use the spelling in the YAML input. For a Rust field
    /// `user_id` with `#[serde(rename = "userId")]`, look up `userId`.
    /// If the input uses a name accepted via `#[serde(alias)]`, look up that name.
    /// Tagged scalar keys keep their text, so `!!int 0x2A` uses `0x2A`. For
    /// `!!binary`, the path uses decoded UTF-8 as a string visitor would.
    /// It keeps the base64 text when `ignore_binary_tag_for_string` is set or
    /// the decoded bytes are not UTF-8.
    ///
    /// Scalar key tags are not separate path segments. For example, `!First 1`
    /// and `!Second 1` can be distinct Rust keys but both use `join_key("1")`.
    /// Each exact path retains the last key and value locations recorded there.
    ///
    /// The map follows the values visited during deserialization, including
    /// the contents of fields that Serde ignores. Descendants share their
    /// parent paths in the resulting [`PathMap`](crate::path_map::PathMap). It omits
    /// absent fields (even with `#[serde(default)]`), values under complex
    /// mapping keys, and individual bytes read via `deserialize_bytes`.
    /// With merge expansion enabled, inherited values appear under the
    /// receiving mapping's keys. The `<<` directive has no separate entry.
    ///
    /// ```
    /// use serde::Deserialize;
    /// use serde_saphyr::{path_map::PathKey, with_deserializer_from_str};
    ///
    /// #[derive(Deserialize)]
    /// struct Config { port: u16 }
    ///
    /// let mut ignored = Vec::new();
    /// let (config, paths) = with_deserializer_from_str("port: 80\nold: true\n", |de| {
    ///     de.with_path_map(|de| serde_ignored::deserialize::<_, _, Config>(de, |path| {
    ///         ignored.push(path.to_string());
    ///     }))
    /// })?;
    /// assert_eq!(config.port, 80);
    /// assert_eq!(ignored, ["old"]);
    /// let key = paths.key_locations_exact(&PathKey::from("old")).unwrap();
    /// assert_eq!(key.reference_location.column(), 1);
    /// # Ok::<(), serde_saphyr::Error>(())
    /// ```
    #[cfg(feature = "path_map")]
    pub fn with_path_map<R>(
        self,
        f: impl for<'r> FnOnce(YamlDeserializer<'de, 'r>) -> Result<R, Error>,
    ) -> Result<(R, crate::path_map::PathMap), Error> {
        let mut recorder = PathRecorder::new();
        let root = self.ev.peek()?.map(Ev::location);
        if self.ev.synthesized_null_emitted() {
            return Ok((f(self)?, recorder.map));
        }
        if let Some(defined_location) = root {
            recorder.map.insert(
                crate::path_map::PathKey::new(),
                Locations {
                    reference_location: self.ev.reference_location(),
                    defined_location,
                },
            );
        }
        let value = f(YamlDeserializer {
            // Reborrow the event stream for the lifetime of the local recorder.
            ev: self.ev,
            path_recorder: Some(&mut recorder),
            ..self
        })?;
        Ok((value, recorder.map))
    }

    /// Use the same root and empty-stream semantics as the public path API.
    #[cfg(any(feature = "garde", feature = "validator"))]
    pub(super) fn deserialize_for_validation<T: de::Deserialize<'de>>(
        self,
        source: super::error::ValidationSource,
    ) -> Result<(T, crate::path_map::PathMap), Error> {
        self.with_path_map(|mut de| {
            if let Some(recorder) = de.path_recorder.as_deref_mut() {
                recorder.garde_enum_paths = source == super::error::ValidationSource::Garde;
            }
            T::deserialize(de)
        })
    }

    /// Deserialize a value and record its YAML locations in the same pass.
    ///
    /// This is the typed form of [`Self::with_path_map`]. A deserializer callback can
    /// return both the value and an owned [`PathMap`](crate::path_map::PathMap).
    /// Use the map to report a problem discovered after deserialization, such as
    /// a setting that is valid YAML but outside the range your application allows.
    ///
    /// Look up keys by their YAML spelling, including any `#[serde(rename)]`.
    /// Use [`PathMap::locations_exact`](crate::path_map::PathMap::locations_exact)
    /// to distinguish an explicit value from an unrecorded path. See
    /// [`Self::with_path_map`] for omissions and merge-key handling.
    /// [`PathMap::key_locations_exact`](crate::path_map::PathMap::key_locations_exact)
    /// locates a mapping key, even when its value starts on a different line.
    /// [`PathMap::locations_exact_or_ancestor`](crate::path_map::PathMap::locations_exact_or_ancestor)
    /// finds the closest recorded ancestor without trying other spellings.
    /// If deserialization fails, this method returns the deserialization error.
    ///
    /// ```
    /// use serde::Deserialize;
    /// use serde_saphyr::{path_map::PathKey, with_deserializer_from_str};
    ///
    /// #[derive(Deserialize)]
    /// struct Config {
    ///     #[serde(rename = "listenPorts")]
    ///     ports: Vec<u16>,
    /// }
    ///
    /// let yaml = "listenPorts:\n  - 8080\n  - 0\n";
    /// let (config, paths) = with_deserializer_from_str(yaml, |de| {
    ///     de.deserialize_with_path_map::<Config>()
    /// })?;
    ///
    /// let index = config.ports.iter().position(|&port| port == 0).unwrap();
    /// let path = PathKey::from("listenPorts").join_index(index);
    /// let loc = paths.locations_exact(&path).unwrap().reference_location;
    /// assert_eq!((loc.line(), loc.column()), (3, 5));
    /// # Ok::<(), serde_saphyr::Error>(())
    /// ```
    #[cfg(feature = "path_map")]
    pub fn deserialize_with_path_map<T>(self) -> Result<(T, crate::path_map::PathMap), Error>
    where
        T: de::Deserialize<'de>,
    {
        self.with_path_map(|de| T::deserialize(de))
    }

    /// Visit a string scalar, preserving the source borrow when available.
    fn visit_string_scalar<V: Visitor<'de>>(
        mut self,
        visitor: V,
        borrowed_target: bool,
    ) -> Result<V::Value, Error> {
        let view = self.take_scalar_view()?;
        let location = view.location;
        if !view.tag.forces_string() {
            if view.tag == SfTag::Null
                || (!self.cfg.null_as_string
                    && view.original.is_none()
                    && scalar_is_nullish(&view.effective, &view.style))
            {
                return Err(Error::NullIntoString { location });
            }
            if self.cfg.no_schema
                && maybe_not_string(
                    &view.effective,
                    &view.style,
                    self.cfg.strict_booleans,
                    self.cfg.numeric_syntax(),
                )
            {
                return Err(self.quoting_required_for_scalar(&view));
            }
        }

        let binary = view.tag == SfTag::Binary && !self.cfg.ignore_binary_tag_for_string;
        let interpolated = view.original.is_some();
        let result = if binary {
            visitor.visit_string(decode_binary_string(&view.effective, location)?)
        } else {
            // Preserve timestamp text for string visitors without changing deserialize_any.
            if !(view.tag.can_parse_into_string()
                || matches!(view.tag, SfTag::Binary | SfTag::TimeStamp))
            {
                return Err(Error::TaggedScalarCannotDeserializeIntoString { location });
            }
            let ctx = view.redaction_ctx();
            match view.into_string_value(self.cfg.null_as_string) {
                Cow::Borrowed(value) => return visitor.visit_borrowed_str(value),
                Cow::Owned(value) => with_scalar_redaction(ctx, || visitor.visit_string(value)),
            }
        };
        if borrowed_target {
            result.map_err(|err: Error| {
                if err.to_string().contains("expected a borrowed string") {
                    let reason = if interpolated {
                        TransformReason::VariableInterpolation
                    } else if !binary && self.ev.input_for_borrowing().is_none() {
                        TransformReason::InputNotBorrowable
                    } else {
                        TransformReason::ParserReturnedOwned
                    };
                    Error::cannot_borrow_transformed(reason).with_location(location)
                } else {
                    err
                }
            })
        } else {
            result
        }
    }

    /// Check whether an explicit tag is compatible with a scalar target.
    ///
    /// `tag` is the node's resolved tag, `expected` is the target's scalar tag,
    /// `ty` names the target in diagnostics, and `location` identifies the node.
    /// Returns an error for incompatible targets. Conversion availability is
    /// checked in `take_scalar_view` while the tag spelling is still available.
    fn validate_scalar_tag(
        tag: SfTag,
        expected: SfTag,
        ty: &'static str,
        location: Location,
    ) -> Result<(), Error> {
        let compatible = tag == expected
            || match tag {
                SfTag::None | SfTag::Other | SfTag::Include | SfTag::Merge | SfTag::Value => true,
                SfTag::NonSpecific => expected == SfTag::String,
                tag if tag.is_robotics() => expected == SfTag::Float,
                _ => false,
            };
        if compatible {
            Ok(())
        } else {
            Err(Error::InvalidScalar { ty, location })
        }
    }

    /// Construct a new streaming deserializer over an `Events` source.
    ///
    /// Arguments:
    /// - `ev`: the event source (e.g., `LiveEvents` or `ReplayEvents`).
    /// - `cfg`: small by-copy configuration affecting parsing policies.
    ///
    /// Returns:
    /// - `Deser` ready to be handed to Serde.
    ///
    /// Called by:
    /// - Top-level entry points and recursively for nested values.
    pub(crate) fn new(ev: &'e mut dyn Events<'de>, cfg: Cfg) -> Self {
        Self {
            ev,
            cfg,
            in_key: false,
            map_kind: MapKind::Map,
            key_empty_map_node: false,
            anchor_claims: AnchorClaims::default(),
            pending_comments: Vec::new(),
            pending_value_separator_comments: Vec::new(),
            pending_value_comments: Vec::new(),

            #[cfg(feature = "path_map")]
            path_recorder: None,
        }
    }

    fn quoting_required_for_scalar(&self, view: &ScalarView<'de>) -> Error {
        Error::quoting_required(
            view.original.as_deref().unwrap_or(&view.effective),
            view.original.is_some(),
            self.cfg.strict_booleans,
            self.cfg.numeric_syntax(),
        )
        .with_location(view.location)
    }

    #[cfg(feature = "properties")]
    fn interpolation_possible(&self, tag: SfTag, style: ScalarStyle) -> bool {
        let properties = self.ev.property_interpolation();
        !self.in_key && properties.property_map().is_some() && properties.accepts_scalar(tag, style)
    }

    #[cfg(feature = "properties")]
    fn peek_scalar_redaction_ctx(&mut self) -> Result<Option<ScalarRedactionCtx>, Error> {
        let Some((tag, style)) = (match self.ev.peek()? {
            Some(Ev::Scalar { tag, style, .. }) => Some((*tag, *style)),
            _ => None,
        }) else {
            return Ok(None);
        };

        if !self.interpolation_possible(tag, style) {
            return Ok(None);
        }

        Ok(self
            .peek_scalar_view()?
            .and_then(|view| view.redaction_ctx()))
    }

    #[cfg(not(feature = "properties"))]
    fn peek_scalar_redaction_ctx(&mut self) -> Result<Option<ScalarRedactionCtx>, Error> {
        Ok(None)
    }

    /// Deserialize a child using `seed`, attaching its alias use and definition
    /// locations to visitor errors. Return lookahead errors to the caller too,
    /// so it can pop the child's path even if property expansion fails.
    fn deserialize_subtree_seed<T>(
        mut self,
        seed: T,
        alias_reference_location: Option<Location>,
        defined_location: Location,
    ) -> Result<T::Value, Error>
    where
        T: de::DeserializeSeed<'de>,
    {
        let redaction_ctx = self.peek_scalar_redaction_ctx()?;
        with_subtree_redaction(redaction_ctx, || seed.deserialize(self)).map_err(|e| {
            attach_alias_locations_if_missing(e, alias_reference_location, defined_location)
        })
    }

    #[cfg(feature = "path_map")]
    pub(crate) fn new_with_path_recorder(
        ev: &'e mut dyn Events<'de>,
        cfg: Cfg,
        path_recorder: &'e mut PathRecorder,
    ) -> Self {
        Self {
            path_recorder: Some(path_recorder),
            ..Self::new(ev, cfg)
        }
    }

    /// A transparent wrapper delegates the same YAML node to its inner value.
    /// Pass along any comments the wrapper did not claim and stay on the same path.
    pub(super) fn wrapped_value(&mut self) -> YamlDeserializer<'de, '_> {
        YamlDeserializer {
            anchor_claims: self.anchor_claims,
            pending_comments: std::mem::take(&mut self.pending_comments),
            pending_value_separator_comments: std::mem::take(
                &mut self.pending_value_separator_comments,
            ),
            pending_value_comments: std::mem::take(&mut self.pending_value_comments),
            #[cfg(feature = "path_map")]
            path_recorder: self.path_recorder.as_deref_mut(),
            ..YamlDeserializer::new(self.ev, self.cfg)
        }
    }

    /// Read a numeric or boolean scalar view, respecting its YAML tag and style.
    fn take_typed_scalar_view(
        &mut self,
        expected: SfTag,
        ty: &'static str,
    ) -> Result<ScalarView<'de>, Error> {
        if let Some(Ev::Scalar {
            tag,
            style,
            location,
            ..
        }) = self.ev.peek()?
        {
            // Quoted and block scalars are strings unless an explicit type tag
            // overrides their style. Opt-in coercion relaxes this only for
            // untagged scalars, without changing type inference or explicit tags.
            let tag = if !style.is_plain()
                && tag.can_parse_into_string()
                && !(self.cfg.coerce_quoted_scalars && *tag == SfTag::None)
            {
                SfTag::String
            } else {
                *tag
            };
            let location = *location;
            Self::validate_scalar_tag(tag, expected, ty, location)?;
        }
        // Validate the source before interpolation: Compose uses a synthetic `!`
        // to keep expansions as strings for generic visitors, while eligible source
        // scalars can still fill explicitly requested numeric and boolean types.
        self.take_scalar_view()
    }

    /// Read a numeric or boolean scalar, respecting its YAML tag and style.
    fn take_typed_scalar(
        &mut self,
        expected: SfTag,
        ty: &'static str,
    ) -> Result<(Cow<'de, str>, SfTag, Location), Error> {
        let view = self.take_typed_scalar_view(expected, ty)?;
        Ok((view.effective, view.tag, view.location))
    }

    /// Parse a direct `f32` or `f64` scalar, enforcing the configured float policy.
    fn parse_typed_float<T>(&mut self) -> Result<T, Error>
    where
        T: std::str::FromStr + num_traits::Float,
    {
        let view = self.take_typed_scalar_view(SfTag::Float, "floating point")?;
        let syntax = self.cfg.numeric_syntax();
        let value: T =
            parse_yaml12_float(view.effective.as_ref(), view.location, view.tag, syntax)?;
        if !value.is_finite() && self.cfg.non_finite_float_policy.rejects_typed_non_finite() {
            return Err(Error::NonFiniteFloat {
                value: view.original.unwrap_or(view.effective).into_owned(),
                location: view.location,
            });
        }
        if self.cfg.non_finite_float_policy.rejects_underflow()
            && value == T::zero()
            && decimal_literal_is_nonzero(&view.effective)
        {
            return Err(Error::FloatUnderflow {
                value: view.original.unwrap_or(view.effective).into_owned(),
                location: view.location,
            });
        }
        Ok(value)
    }

    fn take_scalar_view(&mut self) -> Result<ScalarView<'de>, Error> {
        match self.ev.next()? {
            Some(Ev::Scalar {
                value,
                tag,
                raw_tag,
                original_tag,
                style,
                location,
                ..
            }) => {
                if tag.is_robotics() && !self.cfg.angle_conversions {
                    return Err(Error::RoboticsTagDisabled {
                        tag: original_tag
                            .map(String::from)
                            .unwrap_or_else(|| raw_tag.unwrap_or_default().into_owned()),
                        location,
                    });
                }
                let view = ScalarView::new(value, tag, style, location);
                #[cfg(feature = "properties")]
                if self.interpolation_possible(tag, style)
                    && let Cow::Owned(expanded) =
                        self.effective_scalar_value(Cow::Borrowed(&view.effective), location)?
                {
                    return Ok(view.with_expansion(expanded, self.ev.property_interpolation()));
                }
                Ok(view)
            }
            Some(other) => Err(Error::unexpected("string scalar").with_location(other.location())),
            None => Err(eof_with_loc(self.ev)),
        }
    }

    fn parse_typed_bool(&self, text: &str, location: Location) -> Result<bool, Error> {
        if self.cfg.strict_booleans {
            parse_yaml12_bool(text).ok_or(Error::InvalidBooleanStrict { location })
        } else {
            parse_yaml11_bool(text).ok_or(Error::InvalidScalar {
                ty: "boolean",
                location,
            })
        }
    }

    /// Deliver a float to a typeless visitor, applying the configured non-finite policy.
    fn visit_typeless_float<V: Visitor<'de>>(
        &self,
        value: f64,
        view: ScalarView<'de>,
        visitor: V,
    ) -> Result<V::Value, Error> {
        if value.is_finite() {
            if self.cfg.non_finite_float_policy.rejects_underflow()
                && value == 0.0
                && decimal_literal_is_nonzero(&view.effective)
            {
                return Err(Error::FloatUnderflow {
                    value: view.original.unwrap_or(view.effective).into_owned(),
                    location: view.location,
                });
            }
            return visitor.visit_f64(value);
        }
        match self.cfg.non_finite_float_policy {
            NonFiniteFloatPolicy::PassThrough => visitor.visit_f64(value),
            // Cfg resolves the compatibility default; an unconfigured policy otherwise
            // has the same behavior as Reject.
            NonFiniteFloatPolicy::Default
            | NonFiniteFloatPolicy::Reject
            | NonFiniteFloatPolicy::RejectAlways
            | NonFiniteFloatPolicy::Strict => Err(Error::NonFiniteFloat {
                value: view.original.unwrap_or(view.effective).into_owned(),
                location: view.location,
            }),
            NonFiniteFloatPolicy::AsString => {
                let canonical = if value.is_nan() {
                    ".nan"
                } else if value.is_sign_negative() {
                    "-.inf"
                } else {
                    ".inf"
                };
                visitor.visit_string(canonical.to_owned())
            }
        }
    }

    /// Expect a sequence start and consume it, or error otherwise.
    fn expect_seq_start(&mut self) -> Result<(), Error> {
        match self.ev.next()? {
            Some(event @ Ev::SeqStart { .. }) => validate_node_tag_kind(&event),
            Some(other) => Err(Error::unexpected("sequence start").with_location(other.location())),
            None => Err(eof_with_loc(self.ev)),
        }
    }

    /// Expect a mapping start and consume it, or error otherwise.
    fn expect_map_start(&mut self) -> Result<(), Error> {
        match self.ev.next()? {
            Some(event @ Ev::MapStart { .. }) => validate_node_tag_kind(&event),
            Some(other) => Err(Error::unexpected("mapping start").with_location(other.location())),
            None => Err(eof_with_loc(self.ev)),
        }
    }

    /// Consume a stream with no documents, or an untagged omitted scalar when opted in.
    /// Only a real YAML node contributes to container depth.
    fn take_empty_collection(&mut self) -> Result<Option<Locations>, Error> {
        if self.ev.take_empty_stream()? {
            let location = self.ev.last_location();
            return Ok(Some(Locations {
                reference_location: location,
                defined_location: location,
            }));
        }
        if self.cfg.null_as_string
            && let Some(Ev::Scalar {
                tag: SfTag::None,
                style,
                location,
                ..
            }) = self.ev.peek()?
            && style.is_omitted()
        {
            let defined_location = *location;
            let reference_location = self.ev.reference_location();
            self.cfg.enter_container(defined_location)?;
            self.ev.next()?;
            return Ok(Some(Locations {
                reference_location,
                defined_location,
            }));
        }
        Ok(None)
    }

    /// Attribute visitor errors to the current mapping. The root or parent
    /// already recorded this node, which may share its path with an enum.
    fn mapping_location_guards(
        locations: Locations,
    ) -> (MissingFieldLocationGuard, MappingStartGuard) {
        (
            MissingFieldLocationGuard::new(locations.reference_location),
            MappingStartGuard::new(locations.defined_location),
        )
    }

    /// Check for a null scalar without consuming it.
    ///
    /// An explicit `!!null` must still have a null spelling after interpolation.
    /// Compose with nulls can also assign the null tag to an expanded scalar.
    pub(super) fn peek_null_value(&mut self) -> Result<bool, Error> {
        match self.ev.peek()? {
            Some(Ev::Scalar {
                value, tag, style, ..
            }) => {
                let is_null = scalar_is_null(tag, value, style);

                #[cfg(feature = "properties")]
                if !is_null {
                    let (tag, style) = (*tag, *style);
                    let syntax = self.ev.property_interpolation().syntax();
                    if (tag == SfTag::Null || syntax == PropertySyntax::DockerComposeWithNulls)
                        && !tag.forces_string()
                        && self.interpolation_possible(tag, style)
                    {
                        return Ok(self
                            .peek_scalar_view()?
                            .is_some_and(|view| view.is_tagged_null()));
                    }
                }

                Ok(is_null)
            }
            _ => Ok(false),
        }
    }

    /// Borrow the lookahead text for probes that leave the event in place.
    fn peek_scalar_view(&mut self) -> Result<Option<ScalarView<'_>>, Error> {
        // Lookahead borrows the event source. Keep a handle to its shared
        // interpolation state so the scalar itself can stay borrowed.
        #[cfg(feature = "properties")]
        let properties = {
            let properties = self.ev.property_interpolation();
            (!self.in_key && properties.property_map().is_some()).then(|| properties.clone())
        };
        match self.ev.peek()? {
            Some(Ev::Scalar {
                value,
                tag,
                style,
                location,
                ..
            }) => {
                let view = ScalarView::new(Cow::Borrowed(value), *tag, *style, *location);
                #[cfg(feature = "properties")]
                if let Some(properties) = properties
                    && properties.accepts_scalar(*tag, *style)
                    && let Cow::Owned(expanded) =
                        properties.expand(Cow::Borrowed(value), *location)?
                {
                    return Ok(Some(view.with_expansion(expanded, &properties)));
                }
                Ok(Some(view))
            }
            _ => Ok(None),
        }
    }

    #[cfg(feature = "properties")]
    fn effective_scalar_value<'s>(
        &self,
        value: Cow<'s, str>,
        location: Location,
    ) -> Result<Cow<'s, str>, Error> {
        self.ev.property_interpolation().expand(value, location)
    }

    /// Consume one scalar and deliver its inferred value to the visitor.
    /// Keep scalar temporaries out of the recursive collection dispatch frame.
    #[inline(never)]
    fn deserialize_any_scalar<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        let view = self.take_scalar_view()?;
        let (tag, style, location) = (view.tag, view.style, view.location);
        let effective = view.effective.as_ref();
        if scalar_is_null(&tag, effective, &style) {
            return visitor.visit_unit();
        }
        // Explicit scalar types take precedence over implicit null and string inference,
        // including for quoted and block scalars buffered by Serde's flatten support.
        match tag {
            SfTag::Null => return Err(Error::UnexpectedValueForUnit { location }),
            SfTag::Bool => return visitor.visit_bool(self.parse_typed_bool(effective, location)?),
            SfTag::Int => {
                let syntax = self.cfg.numeric_syntax();
                return ParsedInteger::parse(yaml_trim(effective), location, syntax)?
                    .visit(visitor);
            }
            SfTag::Float | SfTag::Time | SfTag::Degrees | SfTag::Radians => {
                let value = try_parse_float_incl_overflow(
                    effective,
                    location,
                    tag,
                    self.cfg.numeric_syntax(),
                )?;
                return self.visit_typeless_float(value, view, visitor);
            }
            _ => {}
        }
        let is_plain = style.is_plain();
        if !is_plain || !tag.can_parse_into_string() || tag == SfTag::Binary || tag.forces_string()
        {
            // For string-ish scalars, rely on the parser's own zero-copy capability:
            // if the scalar is returned as `Cow::Borrowed`, we can pass it through.
            // Otherwise we fall back to owning.
            if tag == SfTag::Binary && !self.cfg.ignore_binary_tag_for_string {
                return visitor.visit_string(decode_binary_string(effective, location)?);
            }
            if !(tag.can_parse_into_string()
                || self.cfg.ignore_binary_tag_for_string && tag == SfTag::Binary)
            {
                return Err(Error::TaggedScalarCannotDeserializeIntoString { location });
            }

            return match view.effective {
                Cow::Borrowed(b) => visitor.visit_borrowed_str(b),
                Cow::Owned(s) => visitor.visit_string(s),
            };
        }

        let boolean = if self.cfg.strict_booleans {
            parse_yaml12_bool(effective)
        } else if self.in_key && !self.cfg.no_schema {
            // Internally tagged and untagged enums buffer field names through deserialize_any.
            // Keep names like `y` and `on` available when Serde selects the variant.
            parse_true_false_ignore_case(yaml_trim(effective))
        } else {
            parse_yaml11_bool(effective)
        };
        if let Some(b) = boolean {
            return visitor.visit_bool(b);
        }

        let t = yaml_trim(effective);
        // Preserve selected spellings before either numeric parser can consume
        // them. Explicit numeric tags have already dispatched above.
        if is_signed_nan(t) {
            return match view.effective {
                Cow::Borrowed(b) => visitor.visit_borrowed_str(b),
                Cow::Owned(s) => visitor.visit_string(s),
            };
        }

        // Parse the full integer range before trying a potentially lossy float
        // conversion. Keep 64-bit visitors for values that fit in that range.
        let syntax = self.cfg.numeric_syntax();
        if let Ok(integer) = ParsedInteger::parse(t, location, syntax) {
            return integer.visit(visitor);
        }

        // Try float per YAML 1.2 forms, treating an f64-overflowing literal (e.g.
        // `1e999`) as non-finite too, so both shapes are handled consistently below.
        // Preserve integer-only spellings that missed the 128-bit visitor range
        // instead of reinterpreting them as floats.
        if !syntax.blocks_implicit_float_fallback(t)
            && let Ok(v) = try_parse_float_incl_overflow(effective, location, tag, syntax)
        {
            return self.visit_typeless_float(v, view, visitor);
        }

        // Fallback: treat as string as-is, preserving zero-copy borrowing when the
        // parser handed us a slice of the original input.
        match view.effective {
            Cow::Borrowed(b) => visitor.visit_borrowed_str(b),
            Cow::Owned(s) => visitor.visit_string(s),
        }
    }

    /// Peek at the next event's anchor id, if any (0 indicates no anchor).
    fn peek_anchor_id(&mut self) -> Result<Option<usize>, Error> {
        match self.ev.peek()? {
            Some(
                Ev::Scalar { anchor, .. }
                | Ev::SeqStart { anchor, .. }
                | Ev::MapStart { anchor, .. },
            ) => {
                if *anchor == 0 {
                    Ok(None)
                } else {
                    Ok(Some(*anchor))
                }
            }
            _ => Ok(None),
        }
    }
}

impl<'de> de::Deserializer<'de> for YamlDeserializer<'de, '_> {
    type Error = Error;

    /// Fallback entry point when the caller's type has no specific expectation.
    ///
    /// When does Serde call this?
    /// - When the caller (Serde) does not know the exact Rust type to deserialize yet and
    ///   wants the format to "do the best it can" from the data. This happens, for example,
    ///   inside some enum deserialization strategies, in erased/typeless positions (e.g. Value-like
    ///   seeds), or when visitor-based APIs defer the concrete type decision.
    /// - Even for structs/enums, Serde may call `deserialize_any` for individual field values
    ///   when the driving logic cannot or does not specify a concrete numeric/bool/char method.
    ///
    /// Can we force Serde to call the typed methods (`deserialize_u8`, `deserialize_bool`, ...)?
    /// - Not from within a format Deserializer. Serde chooses which method to call based on the
    ///   Rust type information it has via the caller’s `Deserialize`/`DeserializeSeed` logic.
    ///   Implementing the typed methods (which we do) ensures Serde will use them whenever it knows
    ///   the target type; otherwise, it falls back to `deserialize_any`.
    ///
    /// Can we learn the target field’s Rust type from here?
    /// - No. Serde does not expose type reflection to Deserializers. The only hint we get is which
    ///   method Serde chose to call. Field names are available in `deserialize_struct`, but not the
    ///   field types.
    ///
    /// Our policy:
    /// - Explicit core scalar tags and enabled robotics tags select the corresponding type
    ///   regardless of scalar style.
    ///   Plain, untagged scalars are inferred (null-like → bool → int → float) before falling
    ///   back to string. Quoted scalars without a core type tag remain strings, and !!binary
    ///   scalars follow the string policy unless byte buffering is explicitly enabled.
    ///
    /// Flow: We inspect the next event; scalars are parsed with the heuristic above; containers
    /// delegate to `deserialize_seq`/`deserialize_map`.
    fn deserialize_any<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        // An internally tagged enum needs the original mapping to read its tag field.
        if self.cfg.local_tags_as_maps
            && let Some(event) = self.ev.peek()?
            && let Some(name) = event.raw_tag().and_then(|tag| tag.strip_prefix('!'))
            && !name.is_empty()
            && !is_serde_internal_tag_visitor::<V>()
        {
            let location = event.location();
            self.map_kind = MapKind::Tagged(name.to_owned());
            let alias = self.ev.alias_reference_location();
            return with_interp_redaction_scope(|| self.deserialize_map(visitor))
                .map_err(|error| attach_alias_locations_if_missing(error, alias, location));
        }

        if is_serde_content_buffer::<V>()
            && let Some(events) = capture_simple_tagged_node_as_map_events(self.ev)?
        {
            let mut replay = ReplayEvents::new(
                events,
                #[cfg(feature = "properties")]
                self.ev.property_interpolation().clone(),
            );
            return YamlDeserializer {
                #[cfg(feature = "path_map")]
                path_recorder: self.path_recorder,
                #[cfg(feature = "path_map")]
                map_kind: MapKind::BufferedTag,
                ..YamlDeserializer::new(&mut replay, self.cfg)
            }
            .deserialize_map(visitor);
        }

        match self.ev.peek()? {
            Some(Ev::Scalar { tag, .. }) => {
                if self.cfg.preserve_binary_in_enums_and_flatten
                    && *tag == SfTag::Binary
                    && is_binary_content_buffer::<V>()
                {
                    self.deserialize_byte_buf(visitor)
                } else {
                    self.deserialize_any_scalar(visitor)
                }
            }
            Some(Ev::SeqStart { .. }) => self.deserialize_seq(visitor),
            Some(Ev::MapStart { .. }) => self.deserialize_map(visitor),
            Some(Ev::RecursiveAlias { location, .. }) => {
                Err(Error::RecursiveReferencesRequireWeakTypes {
                    location: *location,
                })
            }
            Some(Ev::SeqEnd { location }) => Err(Error::UnexpectedSequenceEnd {
                location: *location,
            }),
            Some(Ev::MapEnd { location }) => Err(Error::UnexpectedMappingEnd {
                location: *location,
            }),
            None => {
                // When deserializing typeless positions (for example
                // `serde_json::Value`) exhausted input is treated as null.
                visitor.visit_unit()
            }
            Some(Ev::Taken { location }) => {
                Err(Error::unexpected("consumed event").with_location(*location))
            }
        }
    }

    /// Parse a boolean literal according to `strict_booleans`.
    ///
    /// Caller: Serde when target expects `bool`.
    /// Flow: scalar text → `Visitor::visit_bool`.
    fn deserialize_bool<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Bool, "boolean")?;
        visitor.visit_bool(self.parse_typed_bool(&s, location)?)
    }

    /// Parse a signed 8-bit integer.
    fn deserialize_i8<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "i8")?;
        let v: i8 = parse_int_signed(s.as_ref(), "i8", location, self.cfg.numeric_syntax())?;
        visitor.visit_i8(v)
    }
    /// Parse a signed 16-bit integer.
    fn deserialize_i16<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "i16")?;
        let v: i16 = parse_int_signed(s.as_ref(), "i16", location, self.cfg.numeric_syntax())?;
        visitor.visit_i16(v)
    }
    /// Parse a signed 32-bit integer.
    fn deserialize_i32<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "i32")?;
        let v: i32 = parse_int_signed(s.as_ref(), "i32", location, self.cfg.numeric_syntax())?;
        visitor.visit_i32(v)
    }
    /// Parse a signed 64-bit integer.
    fn deserialize_i64<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "i64")?;
        let v: i64 = parse_int_signed(s.as_ref(), "i64", location, self.cfg.numeric_syntax())?;
        visitor.visit_i64(v)
    }
    /// Parse a signed 128-bit integer.
    fn deserialize_i128<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "i128")?;
        let v: i128 = parse_int_signed(s.as_ref(), "i128", location, self.cfg.numeric_syntax())?;
        visitor.visit_i128(v)
    }

    /// Parse an unsigned 8-bit integer.
    fn deserialize_u8<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "u8")?;
        let v: u8 = parse_int_unsigned(s.as_ref(), "u8", location, self.cfg.numeric_syntax())?;
        visitor.visit_u8(v)
    }
    /// Parse an unsigned 16-bit integer.
    fn deserialize_u16<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "u16")?;
        let v: u16 = parse_int_unsigned(s.as_ref(), "u16", location, self.cfg.numeric_syntax())?;
        visitor.visit_u16(v)
    }
    /// Parse an unsigned 32-bit integer.
    fn deserialize_u32<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "u32")?;
        let v: u32 = parse_int_unsigned(s.as_ref(), "u32", location, self.cfg.numeric_syntax())?;
        visitor.visit_u32(v)
    }
    /// Parse an unsigned 64-bit integer.
    fn deserialize_u64<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "u64")?;
        let v: u64 = parse_int_unsigned(s.as_ref(), "u64", location, self.cfg.numeric_syntax())?;
        visitor.visit_u64(v)
    }
    /// Parse an unsigned 128-bit integer.
    fn deserialize_u128<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let (s, _tag, location) = self.take_typed_scalar(SfTag::Int, "u128")?;
        let v: u128 = parse_int_unsigned(s.as_ref(), "u128", location, self.cfg.numeric_syntax())?;
        visitor.visit_u128(v)
    }

    /// Parse a 32-bit float (supports YAML 1.2 `+.inf`, `-.inf`, `.nan`).
    fn deserialize_f32<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let v: f32 = self.parse_typed_float()?;
        visitor.visit_f32(v)
    }
    /// Parse a 64-bit float (supports YAML 1.2 `+.inf`, `-.inf`, `.nan`).
    fn deserialize_f64<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let v: f64 = self.parse_typed_float()?;
        visitor.visit_f64(v)
    }

    /// Parse a single Unicode scalar value (`char`).
    ///
    /// Null semantics:
    /// - Tagged null or plain null-like scalars (empty, `~`, `null`, `Null`, or `NULL`) are not valid `char`.
    ///   Quoted forms are treated as normal strings and validated for length 1.
    /// - In `no_schema` mode, plain scalars that look like non-strings (numbers, bools, etc.)
    ///   must be quoted; this check uses scalar style to avoid flagging quoted scalars.
    fn deserialize_char<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        let view = self.take_scalar_view()?;
        let location = view.location;
        if !view.tag.forces_string() {
            if view.tag == SfTag::Null || scalar_is_nullish(&view.effective, &view.style) {
                return Err(Error::InvalidCharNull { location });
            }
            if self.cfg.no_schema
                && maybe_not_string(
                    &view.effective,
                    &view.style,
                    self.cfg.strict_booleans,
                    self.cfg.numeric_syntax(),
                )
            {
                return Err(self.quoting_required_for_scalar(&view));
            }
        }

        Self::validate_scalar_tag(view.tag, SfTag::String, "char", location)?;
        let mut it = view.effective.chars();
        match (it.next(), it.next()) {
            (Some(c), None) => visitor.visit_char(c),
            _ => Err(Error::InvalidCharNotSingleScalar { location }),
        }
    }

    /// Deserialize a borrowed string.
    ///
    /// When the scalar exists verbatim in the original input, this method uses
    /// `Visitor::visit_borrowed_str`.
    ///
    /// Borrowing is only possible for in-memory inputs (e.g. `from_str` / `from_slice`) and only
    /// when no transformation is required (no escape processing, folding, chomping/indent handling,
    /// or multi-line normalization).
    ///
    /// If borrowing is not possible, this method falls back to `Visitor::visit_string`.
    /// When the target type requires `&str`, that fallback produces a helpful error suggesting
    /// `String` or `Cow<str>`, with a [`TransformReason`] describing why borrowing was impossible.
    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.visit_string_scalar(visitor, true)
    }

    /// Deserialize an owned string (with `!!binary` UTF-8 support).
    ///
    /// Null semantics:
    /// - Plain null-like scalars (empty, `~`, `null`, `Null`, or `NULL`) are only
    ///   accepted as their text when `null_as_string` is enabled.
    /// - Explicitly tagged null is not a valid `String`; use `Option<String>`.
    /// - Quoted "null" and quoted empty strings are treated as normal strings and allowed.
    ///
    /// **From/To:** scalar text (or base64-decoded bytes) → `Visitor::visit_string`.
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.visit_string_scalar(visitor, false)
    }

    /// Deserialize bytes either from `!!binary` or from a sequence of integers (0..=255).
    ///
    /// **From/To:**
    /// - Tagged scalar → base64-decoded `Vec<u8>` into `Visitor::visit_byte_buf`.
    /// - Sequence of integers → packed into `Vec<u8>` and visited.
    fn deserialize_bytes<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        if let Some(view) = self.peek_scalar_view()? {
            let location = view.location;
            if view.tag == SfTag::Binary {
                let (value, data_location) = match self.ev.next()? {
                    Some(Ev::Scalar {
                        value, location, ..
                    }) => (value, location),
                    Some(other) => {
                        return Err(
                            Error::unexpected("binary scalar").with_location(other.location())
                        );
                    }
                    None => return Err(eof_with_loc(self.ev)),
                };
                let data =
                    decode_base64_yaml(&value).map_err(|err| err.with_location(data_location))?;
                return visitor.visit_byte_buf(data);
            }
            return Err(Error::BytesNotSupportedMissingBinaryTag { location });
        }

        match self.ev.peek()? {
            // Untagged → expect a sequence of YAML integers (0..=255) and pack into bytes
            Some(Ev::SeqStart { .. }) => {
                self.expect_seq_start()?;
                let mut out = Vec::new();
                loop {
                    match self.ev.peek()? {
                        Some(Ev::SeqEnd { .. }) => {
                            let _ = self.ev.next()?; // consume end
                            break;
                        }
                        Some(_) => {
                            // Deserialize each element as u8 using our own Deser
                            let b: u8 = <u8 as serde_core::Deserialize>::deserialize(
                                YamlDeserializer::new(&mut *self.ev, self.cfg),
                            )?;
                            out.push(b);
                        }
                        None => return Err(eof_with_loc(self.ev)),
                    }
                }
                visitor.visit_byte_buf(out)
            }

            // Anything else is unexpected here
            Some(other) => Err(
                Error::unexpected("scalar (!!binary) or sequence of 0..=255")
                    .with_location(other.location()),
            ),
            None => Err(eof_with_loc(self.ev)),
        }
    }

    /// Deserialize owned bytes; same semantics as `deserialize_bytes`.
    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_bytes(visitor)
    }

    /// Deserialize an `Option<T>`.
    ///
    /// **What is treated as `None`?** End-of-input, container end, an explicitly
    /// tagged standard null, or an untagged plain empty / `~` / `null` scalar.
    /// Every other explicit tag denotes a present value and reaches the inner
    /// deserializer unchanged, even when its payload is empty or null-like.
    fn deserialize_option<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        // Only when Serde asks for Option<T> do we interpret YAML null-like scalars as None.
        // Special-case for map keys: treat an explicit empty key captured as an empty mapping node
        // as None when the target is Option<T>. This is scoped strictly to key position to avoid
        // conflating a literal empty mapping `{}` with null for non-Option targets.
        if self.in_key && self.key_empty_map_node {
            // Recorded key is an empty mapping: treat as None for Option<T> in key position
            match self.ev.next()? {
                Some(event @ Ev::MapStart { .. }) => validate_node_tag_kind(&event)?,
                Some(other) => {
                    return Err(
                        Error::unexpected("empty mapping start").with_location(other.location())
                    );
                }
                None => return Err(eof_with_loc(self.ev)),
            }
            match self.ev.next()? {
                Some(Ev::MapEnd { .. }) => {}
                Some(other) => {
                    return Err(
                        Error::unexpected("empty mapping end").with_location(other.location())
                    );
                }
                None => return Err(eof_with_loc(self.ev)),
            }
            return visitor.visit_none();
        }

        // Check the original tag before interpolation can resolve the payload as null.
        // An enum removes its selector before deserializing its own optional payload.
        match self.ev.peek()? {
            None | Some(Ev::MapEnd { .. } | Ev::SeqEnd { .. }) => return visitor.visit_none(),
            Some(Ev::Scalar {
                tag: SfTag::None | SfTag::Null,
                ..
            }) => {}
            Some(_) => return visitor.visit_some(self),
        }

        if let Some(view) = self.peek_scalar_view()?
            && scalar_is_null(&view.tag, &view.effective, &view.style)
        {
            let _ = self.ev.next()?; // consume the scalar
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    /// Deserialize the unit type `()`.
    ///
    /// **What is “unit” here?** Rust's `()` indicates “no value”. In Serde it
    /// commonly appears in unit structs/variants or fields intentionally
    /// ignored.  
    /// **Accepted YAML forms:** end-of-input, container end, or a null-like
    /// scalar in plain style (`""`, `~`, `null`).
    fn deserialize_unit<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        if let Some(view) = self.peek_scalar_view()?
            && scalar_is_null(&view.tag, &view.effective, &view.style)
        {
            let _ = self.ev.next()?; // consume the scalar
            return visitor.visit_unit();
        }

        match self.ev.peek()? {
            // Treat absence or a container end where a value was expected as unit.
            None | Some(Ev::MapEnd { .. } | Ev::SeqEnd { .. }) => visitor.visit_unit(),
            // Anything else isn't a unit value
            Some(other) => Err(Error::UnexpectedValueForUnit {
                location: other.location(),
            }),
        }
    }

    /// Deserialize a unit struct.
    ///
    /// **Delegation:** A unit struct reads from the same null-like forms as
    /// `deserialize_unit` (null, `~`, an empty value, `!!null`). Any mapping,
    /// including `{}`, is refused with `UnexpectedValueForUnit`, as serde_yaml does.
    /// `Visitor` origin: Serde generates a visitor when
    /// deserializing the target unit struct type (via `derive(Deserialize)` or a
    /// manual impl). That visitor expects us to call `Visitor::visit_unit`.
    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_unit(visitor)
    }

    /// Deserialize a newtype struct (`struct Wrapper(T);`) by delegating to its inner value.
    ///
    /// Why is this needed: Serde distinguishes *newtype structs* from their
    /// inner `T` so that attributes (like `#[serde(transparent)]`) and coherence
    /// rules are preserved. Even though YAML has no distinct “newtype” shape,
    /// Serde will invoke this method when the target is a newtype struct.  
    /// What do we do: Hand our own deserializer (`self`) to
    /// `Visitor::visit_newtype_struct`, which in turn will deserialize `T`
    /// using the same YAML event stream.
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        mut self,
        n: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match n {
            // Internal wrapper types use `__yaml_*` names (see `__yaml_rc_anchor`, etc.).
            "__yaml_spanned" => spanned_deser::deserialize_yaml_spanned(self, visitor),
            #[cfg(feature = "comments")]
            "__yaml_commented" => commented_deser::deserialize_yaml_commented(self, visitor),
            "__yaml_tagged" => tagged_deser::deserialize_yaml_tagged(self, visitor),
            crate::wrappers::NAME_BINARY => {
                // Check before the byte-buffer path, which also accepts integer sequences.
                let location = match self.ev.peek()? {
                    Some(Ev::Scalar {
                        tag: SfTag::Binary,
                        location,
                        ..
                    }) => *location,
                    Some(other) => {
                        return Err(Error::BytesNotSupportedMissingBinaryTag {
                            location: other.location(),
                        });
                    }
                    None => return Err(eof_with_loc(self.ev)),
                };
                self.deserialize_byte_buf(visitor)
                    .map_err(|err| err.with_location(location))
            }
            // A second transparent wrapper would claim the very same event as
            // a recursive reference. Treat it as an ordinary newtype below,
            // including the depth check, and share the outer allocation.
            "__yaml_rc_anchor" if !self.anchor_claims.rc => {
                let anchor = self.peek_anchor_id()?;
                self.anchor_claims.rc = true;
                anchor_store::with_anchor_context(AnchorKind::Rc, anchor, || {
                    visitor.visit_newtype_struct(self)
                })
            }
            "__yaml_arc_anchor" if !self.anchor_claims.arc => {
                let anchor = self.peek_anchor_id()?;
                self.anchor_claims.arc = true;
                anchor_store::with_anchor_context(AnchorKind::Arc, anchor, || {
                    visitor.visit_newtype_struct(self)
                })
            }
            "__yaml_rc_recursive" if !self.anchor_claims.rc_recursive => {
                let anchor = self.peek_anchor_id()?;
                self.anchor_claims.rc_recursive = true;
                anchor_store::with_anchor_context(AnchorKind::RcRecursive, anchor, || {
                    visitor.visit_newtype_struct(self)
                })
            }
            "__yaml_arc_recursive" if !self.anchor_claims.arc_recursive => {
                let anchor = self.peek_anchor_id()?;
                self.anchor_claims.arc_recursive = true;
                anchor_store::with_anchor_context(AnchorKind::ArcRecursive, anchor, || {
                    visitor.visit_newtype_struct(self)
                })
            }
            "__yaml_rc_weak_anchor" => {
                let anchor = self.peek_anchor_id()?;
                anchor_store::with_anchor_context(AnchorKind::Rc, anchor, || {
                    visitor.visit_newtype_struct(self)
                })
            }
            "__yaml_arc_weak_anchor" => {
                let anchor = self.peek_anchor_id()?;
                anchor_store::with_anchor_context(AnchorKind::Arc, anchor, || {
                    visitor.visit_newtype_struct(self)
                })
            }
            "__yaml_rc_recursion" => {
                let anchor = self.peek_anchor_id()?;
                anchor_store::with_anchor_context(AnchorKind::RcRecursive, anchor, || {
                    visitor.visit_newtype_struct(self)
                })
            }
            "__yaml_arc_recursion" => {
                let anchor = self.peek_anchor_id()?;
                anchor_store::with_anchor_context(AnchorKind::ArcRecursive, anchor, || {
                    visitor.visit_newtype_struct(self)
                })
            }
            _ => {
                // A newtype consumes no event, so `Newtype(Option<Box<Newtype>>)` re-reads
                // the same node forever. Count it against the depth budget, as serde_yaml
                // charged `remaining_depth` for every newtype struct.
                let location = match self.ev.peek()? {
                    Some(ev) => ev.location(),
                    None => self.ev.last_location(),
                };
                self.cfg = self.cfg.enter_container(location)?;
                visitor.visit_newtype_struct(self)
            }
        }
    }

    /// Deserialize a YAML sequence into a Serde sequence.
    ///
    /// Flow: We provide a `SeqAccess` that repeatedly feeds nested
    /// `Deser` instances back into Serde for each element. Also supports a
    /// `!!binary` scalar as a byte *sequence* view when the caller expects a
    /// sequence of u8.
    fn deserialize_seq<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        if let Some(locations) = self.take_empty_collection()? {
            let _guard = MissingFieldLocationGuard::new(locations.reference_location);
            clear_ended_mapping_start();
            return visitor.visit_seq(de::value::SeqDeserializer::<_, Error>::new(
                std::iter::empty::<()>(),
            ));
        }
        if self
            .peek_scalar_view()?
            .is_some_and(|view| view.tag == SfTag::Binary)
        {
            let (scalar, data_location) = match self.ev.next()? {
                Some(Ev::Scalar {
                    value, location, ..
                }) => (value, location),
                Some(other) => {
                    return Err(Error::unexpected("binary scalar").with_location(other.location()));
                }
                None => return Err(eof_with_loc(self.ev)),
            };
            let data =
                decode_base64_yaml(&scalar).map_err(|err| err.with_location(data_location))?;
            /// `SeqAccess` that iterates over bytes from a decoded `!!binary`.
            struct ByteSeq {
                data: Vec<u8>,
                idx: usize,
            }
            impl<'de> de::SeqAccess<'de> for ByteSeq {
                type Error = Error;
                fn next_element_seed<T>(&mut self, seed: T) -> Result<Option<T::Value>, Error>
                where
                    T: de::DeserializeSeed<'de>,
                {
                    if self.idx >= self.data.len() {
                        return Ok(None);
                    }
                    let b = self.data[self.idx];
                    self.idx += 1;
                    let deser = serde_core::de::value::U8Deserializer::<Error>::new(b);
                    seed.deserialize(deser).map(Some)
                }
            }
            return visitor.visit_seq(ByteSeq { data, idx: 0 });
        }
        // Comments passed in from the parent value slot belong to the first item
        // of the sequence. If this sequence is reached through a nested alias,
        // alias replay exposes the anchored sequence start here, so the same
        // rule applies to comments written above the alias token.
        let mut seq_start_comments = std::mem::take(&mut self.pending_value_comments);
        seq_start_comments.extend(self.ev.take_leading_comments_for_next_node()?);
        let seq_location = match self.ev.peek()? {
            Some(ev) => ev.location(),
            None => self.ev.last_location(),
        };
        let child_cfg = self.cfg.enter_container(seq_location)?;
        self.expect_seq_start()?;
        /// Streaming `SeqAccess` over the underlying `Events`.
        struct SA<'de, 'e> {
            ev: &'e mut dyn Events<'de>,
            cfg: Cfg,
            pending_first_element_comments: Vec<Cow<'de, str>>,

            #[cfg(feature = "path_map")]
            path_recorder: Option<&'e mut PathRecorder>,
            #[cfg(feature = "path_map")]
            idx: usize,
        }
        impl<'de> de::SeqAccess<'de> for SA<'de, '_> {
            type Error = Error;
            /// Produce the next element by recursively deserializing from the same event source.
            fn next_element_seed<T>(&mut self, seed: T) -> Result<Option<T::Value>, Error>
            where
                T: de::DeserializeSeed<'de>,
            {
                clear_ended_mapping_start();
                let (is_end, defined_location) = {
                    let peeked = self.ev.peek()?;
                    match peeked {
                        Some(Ev::SeqEnd { .. }) => (true, Location::UNKNOWN),
                        Some(ev) => (false, ev.location()),
                        None => return Err(eof_with_loc(self.ev)),
                    }
                };

                if is_end {
                    return Ok(None);
                }

                // The peek borrow is now released, so it's safe to query other cursor state.
                let reference_location = self.ev.reference_location();
                let alias_reference_location = self.ev.alias_reference_location();
                let _missing_field_guard = MissingFieldLocationGuard::new(reference_location);
                let mut item_comments = std::mem::take(&mut self.pending_first_element_comments);
                self.ev.append_sequence_item_comments(&mut item_comments)?;

                let mut de = YamlDeserializer::new(self.ev, self.cfg);
                de.pending_comments = item_comments;

                #[cfg(feature = "path_map")]
                if let Some(recorder) = self.path_recorder.as_deref_mut() {
                    recorder.push(
                        self.idx.into(),
                        Some(Locations {
                            reference_location,
                            defined_location,
                        }),
                        None,
                    );
                    de.path_recorder = Some(recorder);
                }

                let result =
                    de.deserialize_subtree_seed(seed, alias_reference_location, defined_location);

                #[cfg(feature = "path_map")]
                if let Some(recorder) = self.path_recorder.as_deref_mut() {
                    recorder.pop();
                    self.idx += 1;
                }

                result.map(Some)
            }
        }

        #[cfg(feature = "path_map")]
        let path_recorder = self.path_recorder;

        let result = visitor.visit_seq(SA {
            ev: self.ev,
            cfg: child_cfg,
            pending_first_element_comments: seq_start_comments,

            #[cfg(feature = "path_map")]
            path_recorder,
            #[cfg(feature = "path_map")]
            idx: 0,
        });
        // A visitor may stop before it reads the end, so the last element's ended mapping
        // must not outlive the sequence.
        clear_ended_mapping_start();
        let result = result?;
        drain_remaining_sequence(self.ev)?;
        Ok(result)
    }

    /// Deserialize a tuple; identical mechanics to sequences (fixed length checked by caller).
    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(TupleLenVisitor {
            inner: visitor,
            len,
        })
    }

    /// Deserialize a tuple struct; identical mechanics to sequences.
    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(TupleLenVisitor {
            inner: visitor,
            len,
        })
    }

    /// Deserialize a YAML mapping into a Serde map/struct field stream.
    ///
    /// Flow: We expose a `MapAccess` implementation (`MA`) that:
    /// - Captures key/value nodes (able to replay them),
    /// - Applies duplicate-key policy,
    /// - Expands YAML merge keys (`<<`) in the correct precedence order.
    ///
    /// Caller: Serde field visitors for maps and for Rust structs
    /// (which Serde also requests via `deserialize_map`).
    fn deserialize_map<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        if let Some(locations) = self.take_empty_collection()? {
            let _guards = Self::mapping_location_guards(locations);
            struct EmptyMap {
                location: Location,
            }
            impl<'de> de::MapAccess<'de> for EmptyMap {
                type Error = Error;

                fn next_key_seed<K>(&mut self, _seed: K) -> Result<Option<K::Value>, Error>
                where
                    K: de::DeserializeSeed<'de>,
                {
                    clear_ended_mapping_start();
                    Ok(None)
                }

                fn next_value_seed<V>(&mut self, _seed: V) -> Result<V::Value, Error>
                where
                    V: de::DeserializeSeed<'de>,
                {
                    Err(Error::ValueRequestedBeforeKey {
                        location: self.location,
                    })
                }
            }
            return visitor.visit_map(EmptyMap {
                location: locations.defined_location,
            });
        }
        let map_location = match self.ev.peek()? {
            Some(ev) => ev.location(),
            None => self.ev.last_location(),
        };
        let map_reference_location = self.ev.reference_location();
        let child_cfg = self.cfg.enter_container(map_location)?;
        let struct_mode = matches!(self.map_kind, MapKind::Struct);
        let mut map_start_comments = Vec::new();
        let tag_entry = match &mut self.map_kind {
            MapKind::Tagged(name) => {
                self.ev.strip_peeked_node_tag()?;
                Some(TagEntry {
                    name: Some(std::mem::take(name)),
                    location: map_location,
                    in_key: self.in_key,
                })
            }
            _ => {
                // Separator comments belong to the map itself. Leading comments
                // inside the map belong to its first key, including on an alias.
                self.pending_value_separator_comments.clear();
                map_start_comments = std::mem::take(&mut self.pending_value_comments);
                map_start_comments.extend(self.ev.take_leading_comments_for_next_node()?);
                self.expect_map_start()?;
                None
            }
        };
        let _guards = Self::mapping_location_guards(Locations {
            reference_location: map_reference_location,
            defined_location: map_location,
        });

        fn collect_last_wins_entries<'de>(
            ev: &mut dyn Events<'de>,
            mut first_key_comments: Vec<Cow<'de, str>>,
            cfg: Cfg,
            mut first_key: Option<KeyNode<'de>>,
            prior_seen: &HashSet<KeyFingerprint<'de>>,
            mut merge_batches: VecDeque<Vec<PendingEntry<'de>>>,
        ) -> Result<VecDeque<PendingEntry<'de>>, Error> {
            with_deferred_recursive_aliases(ev, |ev| {
                let mut explicit_entries = Vec::new();

                loop {
                    let (key, field_comments) = if let Some(key) = first_key.take() {
                        (key, std::mem::take(&mut first_key_comments))
                    } else {
                        match ev.peek()? {
                            Some(Ev::MapEnd { .. }) => {
                                let _ = ev.next()?;
                                break;
                            }
                            Some(_) => {
                                let mut key_comments = std::mem::take(&mut first_key_comments);
                                key_comments.extend(ev.take_leading_comments_for_next_node()?);
                                let key = capture_key_node(ev, &cfg)?;
                                (key, key_comments)
                            }
                            None => return Err(eof_with_loc(ev)),
                        }
                    };

                    if is_merge_key(&key) {
                        match cfg.merge_keys {
                            MergeKeyPolicy::Merge => {
                                let _ = ev.peek()?;
                                let merge_ref_loc = ev.reference_location();
                                let entries =
                                    pending_entries_from_live_events(ev, merge_ref_loc, cfg)?;
                                if !entries.is_empty() {
                                    merge_batches.push_back(entries);
                                }
                                continue;
                            }
                            MergeKeyPolicy::AsOrdinary => {}
                            MergeKeyPolicy::Error => {
                                return Err(Error::MergeKeyNotAllowed {
                                    location: key.location(),
                                });
                            }
                        }
                    }

                    if cfg.reject_tagged_field_names {
                        key.validate_field_name_tag()?;
                    }
                    let value_separator_comments =
                        ev.take_separator_comments_before_mapping_value()?;
                    let value_comments = ev.take_leading_comments_for_next_node()?;
                    // Comment hooks need not fill lookahead, so locate the value explicitly
                    // before recording its use site for replay.
                    let _ = ev.peek()?;
                    let reference_location = ev.reference_location();
                    let value = capture_value_events(ev)?;
                    explicit_entries.push(PendingEntry {
                        key,
                        value,
                        reference_location,
                        field_comments,
                        value_separator_comments,
                        value_comments,
                    });
                }

                let mut explicit_entries =
                    apply_duplicate_key_policy_to_entries(explicit_entries, &cfg)?;
                let mut seen = prior_seen.clone();
                seen.reserve(explicit_entries.len());
                for entry in &explicit_entries {
                    seen.insert(entry.key.fingerprint().into_owned());
                }

                let mut merge_entries = Vec::new();
                for batch in merge_batches {
                    for entry in batch {
                        let fingerprint = entry.key.fingerprint().into_owned();
                        if seen.insert(fingerprint) {
                            merge_entries.push(entry);
                        }
                    }
                }

                explicit_entries.extend(merge_entries);
                Ok(explicit_entries.into_iter().collect())
            })
        }

        /// Streaming `MapAccess` over the underlying `Events`.
        struct MA<'de, 'e> {
            ev: &'e mut dyn Events<'de>,
            cfg: Cfg,
            struct_mode: bool,
            have_key: bool,
            tag_entry: Option<TagEntry>,

            // Persist a best-effort “current location” across `next_key_seed` returning to Serde.
            // This allows Serde-produced structural/type errors (e.g. `unknown_field`) to carry
            // a useful span even though they are raised outside of this deserializer’s call stack.
            fallback_guard: Option<MissingFieldLocationGuard>,

            #[cfg(feature = "path_map")]
            path_recorder: Option<&'e mut PathRecorder>,
            #[cfg(feature = "path_map")]
            pending_path_segment: Option<PendingPathSegment>,
            #[cfg(feature = "path_map")]
            synthetic_key: bool,

            // For duplicate-key detection for arbitrary keys.
            seen: HashSet<KeyFingerprint<'de>>,
            pending: VecDeque<PendingEntry<'de>>,
            merge_stack: VecDeque<Vec<PendingEntry<'de>>>,
            flushing_merges: bool,
            live_done: bool,
            pending_value: Option<Box<(RecordedEvents<'de>, Location)>>,
            pending_field_comments: Vec<Cow<'de, str>>,
            pending_value_separator_comments: Vec<Cow<'de, str>>,
            pending_value_comments: Vec<Cow<'de, str>>,
            pending_first_key_comments: Vec<Cow<'de, str>>,
        }

        impl<'de> MA<'de, '_> {
            /// Skip exactly one YAML node (scalar/sequence/mapping) in the live stream.
            ///
            /// Used by:
            /// - `DuplicateKeyPolicy::FirstWins` to discard a later value.
            fn skip_one_node(&mut self) -> Result<(), Error> {
                if self.cfg.merge_keys == MergeKeyPolicy::Error {
                    let events = capture_value_events(self.ev)?;
                    return validate_no_merge_keys_in_node_events(&events);
                }

                let mut depth; // assigned later
                match self.ev.next()? {
                    Some(Ev::RecursiveAlias { location, .. }) => {
                        return Err(Error::RecursiveReferencesRequireWeakTypes { location });
                    }
                    Some(Ev::Scalar { .. }) => return Ok(()),
                    Some(Ev::SeqStart { .. } | Ev::MapStart { .. }) => depth = 1,
                    Some(Ev::SeqEnd { location } | Ev::MapEnd { location }) => {
                        return Err(Error::UnexpectedContainerEndWhileSkippingNode { location });
                    }
                    Some(Ev::Taken { location }) => {
                        return Err(Error::unexpected("consumed event").with_location(location));
                    }
                    None => return Err(eof_with_loc(self.ev)),
                }
                while depth != 0 {
                    match self.ev.next()? {
                        Some(Ev::RecursiveAlias { location, .. }) => {
                            return Err(Error::RecursiveReferencesRequireWeakTypes { location });
                        }
                        Some(Ev::SeqStart { .. } | Ev::MapStart { .. }) => depth += 1,
                        Some(Ev::SeqEnd { .. } | Ev::MapEnd { .. }) => depth -= 1,
                        Some(Ev::Scalar { .. }) => {}
                        Some(Ev::Taken { location }) => {
                            return Err(Error::unexpected("consumed event").with_location(location));
                        }
                        None => return Err(eof_with_loc(self.ev)),
                    }
                }
                Ok(())
            }

            fn validate_skipped_node(&self, events: &[Ev<'_>]) -> Result<(), Error> {
                if self.cfg.merge_keys == MergeKeyPolicy::Error {
                    validate_no_merge_keys_in_node_events(events)?;
                }
                Ok(())
            }

            /// Deserialize a recorded key using a temporary `ReplayEvents`.
            ///
            /// Arguments:
            /// - `seed`: Serde seed for the key type.
            /// - `events`: recorded node events for the key.
            /// - `kemn`: whether the key is an empty mapping node.
            ///
            /// Returns the seed's key or its error with the key location attached.
            fn deserialize_recorded_key<'de2, K>(
                &mut self,
                seed: K,
                events: RecordedEvents<'de2>,
                kemn: bool,
            ) -> Result<K::Value, Error>
            where
                K: de::DeserializeSeed<'de2>,
            {
                #[cfg(feature = "path_map")]
                let path_key = self
                    .path_recorder
                    .as_ref()
                    .and_then(|_| scalar_path_key(&events, &self.cfg));

                let mut replay = ReplayEvents::new(
                    events,
                    #[cfg(feature = "properties")]
                    self.ev.property_interpolation().for_key(),
                );

                // Both live and buffered keys pass through here. A key can be
                // an alias independently of its value, so keep its own origin.
                let location = replay.reference_location();
                #[cfg(feature = "path_map")]
                {
                    self.pending_path_segment =
                        path_key.map(|(name, defined_location)| PendingPathSegment {
                            segment: name.into(),
                            key: (!self.synthetic_key).then_some(Locations {
                                reference_location: location,
                                defined_location,
                            }),
                        });
                }

                let de = YamlDeserializer::<'de2, '_> {
                    in_key: true,
                    key_empty_map_node: kemn,
                    ..YamlDeserializer::new(&mut replay, self.cfg)
                };
                seed.deserialize(de).map_err(|e| {
                    if e.location().is_none() {
                        e.with_location(location)
                    } else {
                        e
                    }
                })
            }

            /// Push a batch of entries to the front of the pending queue in order.
            fn enqueue_entries(&mut self, entries: Vec<PendingEntry<'de>>) {
                self.pending.reserve(entries.len());
                for entry in entries.into_iter().rev() {
                    self.pending.push_front(entry);
                }
            }

            /// Pop the next merge batch and enqueue its entries; return whether anything was queued.
            fn enqueue_next_merge_batch(&mut self) -> bool {
                while let Some(entries) = self.merge_stack.pop_front() {
                    if entries.is_empty() {
                        continue;
                    }
                    self.enqueue_entries(entries);
                    return true;
                }
                false
            }

            /// Consume this mapping's end if its visitor returned without asking for it.
            ///
            /// typetag's externally tagged visitor reads its one key/value pair
            /// and returns without polling `next_key` again. Poll once on the visitor's behalf so
            /// the closing event is consumed, while still rejecting an unexpected extra entry.
            fn finish(&mut self) -> Result<(), Error> {
                if self.have_key {
                    return Err(
                        Error::unexpected("mapping end").with_location(self.ev.last_location())
                    );
                }

                if de::MapAccess::next_key::<de::IgnoredAny>(self)?.is_some() {
                    return Err(
                        Error::unexpected("mapping end").with_location(self.ev.last_location())
                    );
                }

                Ok(())
            }
        }

        impl<'de> de::MapAccess<'de> for MA<'de, '_> {
            type Error = Error;

            fn size_hint(&self) -> Option<usize> {
                (self.live_done && self.pending.is_empty())
                    .then(|| usize::from(self.tag_entry.as_ref().is_some_and(|e| e.name.is_some())))
            }

            /// Produce the next key for the visitor, honoring duplicate policy and merges.
            fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, Error>
            where
                K: de::DeserializeSeed<'de>,
            {
                clear_ended_mapping_start();
                if let Some(entry) = self.tag_entry.as_mut()
                    && let Some(tag) = entry.name.take()
                {
                    let location = entry.location;
                    self.have_key = true;
                    let key = tag_name_key_event(tag, location);
                    let events = RecordedEvents::from_event(key, self.ev.node_origin());
                    return self.deserialize_recorded_key(seed, events, false).map(Some);
                }

                let mut seed = Some(seed);

                loop {
                    if let Some(entry) = self.pending.pop_front() {
                        let PendingEntry {
                            mut key,
                            value,
                            reference_location,
                            field_comments,
                            value_separator_comments,
                            value_comments,
                        } = entry;
                        let fingerprint = key.take_fingerprint();
                        let location = key.location();

                        let is_duplicate = self.seen.contains(&fingerprint);
                        if self.flushing_merges {
                            if is_duplicate {
                                self.validate_skipped_node(&value)?;
                                continue;
                            }
                        } else {
                            match self.cfg.dup_policy {
                                DuplicateKeyPolicy::Error => {
                                    if is_duplicate {
                                        let key = key
                                            .stringy_scalar_value(self.cfg.null_as_string)
                                            .map(|s| s.to_owned());
                                        return Err(Error::DuplicateMappingKey { key, location });
                                    }
                                }
                                DuplicateKeyPolicy::FirstWins => {
                                    if is_duplicate {
                                        self.validate_skipped_node(&value)?;
                                        continue;
                                    }
                                }
                                DuplicateKeyPolicy::LastWins | DuplicateKeyPolicy::PassThrough => {}
                            }
                        }

                        let events = key.take_events();
                        let kemn = is_empty_mapping_key_fingerprint(&fingerprint);
                        let Some(key_seed) = seed.take() else {
                            return Err(Error::InternalSeedReusedForMapKey { location });
                        };

                        // Set the fallback location to the key span *before* deserializing the key.
                        // Serde can raise `unknown_field` (and similar structural errors) during key
                        // deserialization itself; if we set the guard only after deserialization,
                        // those errors will incorrectly fall back to the container start.
                        match &mut self.fallback_guard {
                            Some(guard) => guard.replace_location(location),
                            None => {
                                self.fallback_guard =
                                    Some(MissingFieldLocationGuard::new(location));
                            }
                        }

                        let key_value = self.deserialize_recorded_key(key_seed, events, kemn)?;
                        self.have_key = true;
                        self.pending_field_comments = field_comments;
                        self.pending_value_separator_comments = value_separator_comments;
                        self.pending_value_comments = value_comments;
                        self.pending_value = Some(Box::new((value, reference_location)));

                        if remembers_seen_keys(&self.cfg) {
                            self.seen.insert(fingerprint);
                        }
                        return Ok(Some(key_value));
                    }

                    if self.live_done {
                        return Ok(None);
                    }

                    if self.flushing_merges {
                        if self.enqueue_next_merge_batch() {
                            continue;
                        }
                        self.flushing_merges = false;
                        self.live_done = true;
                        return Ok(None);
                    }

                    match self.ev.peek()? {
                        Some(Ev::MapEnd { .. }) => {
                            let _ = self.ev.next()?; // consume end
                            if self.merge_stack.is_empty() {
                                self.live_done = true;
                                return Ok(None);
                            }
                            self.flushing_merges = true;
                            if self.enqueue_next_merge_batch() {
                                continue;
                            }
                            self.flushing_merges = false;
                            self.live_done = true;
                            return Ok(None);
                        }
                        Some(_) => {
                            let mut key_comments =
                                std::mem::take(&mut self.pending_first_key_comments);
                            key_comments.extend(self.ev.take_leading_comments_for_next_node()?);
                            let mut key_node = capture_key_node(self.ev, &self.cfg)?;
                            if is_merge_key(&key_node) {
                                match self.cfg.merge_keys {
                                    MergeKeyPolicy::Merge => {
                                        // Preserve where the merge value is *referenced* (use-site).
                                        // For alias merges (`<<: *m`), `key_node`/`value_node`
                                        // locations will point at the anchored mapping, but we want
                                        // `referenced` to point at the alias token.
                                        let _ = self.ev.peek()?;
                                        let merge_ref_loc = self.ev.reference_location();
                                        let entries = pending_entries_from_live_events(
                                            self.ev,
                                            merge_ref_loc,
                                            Cfg {
                                                reject_tagged_field_names: self.struct_mode
                                                    && self.cfg.reject_tagged_field_names,
                                                ..self.cfg
                                            },
                                        )?;
                                        if !entries.is_empty() {
                                            self.merge_stack.push_back(entries);
                                        }
                                        continue;
                                    }
                                    MergeKeyPolicy::AsOrdinary => {}
                                    MergeKeyPolicy::Error => {
                                        return Err(Error::MergeKeyNotAllowed {
                                            location: key_node.location(),
                                        });
                                    }
                                }
                            }

                            if self.struct_mode && self.cfg.reject_tagged_field_names {
                                key_node.validate_field_name_tag()?;
                            }

                            let fingerprint = key_node.fingerprint();
                            if matches!(self.cfg.dup_policy, DuplicateKeyPolicy::LastWins)
                                && fingerprint.requires_last_wins_buffering()
                            {
                                // Select the winner before the target map can distinguish
                                // equivalent keys by spelling or by their inferred type.
                                self.pending = collect_last_wins_entries(
                                    self.ev,
                                    key_comments,
                                    Cfg {
                                        reject_tagged_field_names: self.struct_mode
                                            && self.cfg.reject_tagged_field_names,
                                        ..self.cfg
                                    },
                                    Some(key_node),
                                    &self.seen,
                                    std::mem::take(&mut self.merge_stack),
                                )?;
                                self.live_done = true;
                                continue;
                            }

                            let is_duplicate = self.seen.contains(&fingerprint);
                            match self.cfg.dup_policy {
                                DuplicateKeyPolicy::Error => {
                                    if is_duplicate {
                                        let location = key_node.location();
                                        let key = key_node
                                            .stringy_scalar_value(self.cfg.null_as_string)
                                            .map(|s| s.to_owned());
                                        return Err(Error::DuplicateMappingKey { key, location });
                                    }
                                }
                                DuplicateKeyPolicy::FirstWins => {
                                    if is_duplicate {
                                        self.skip_one_node()?;
                                        continue;
                                    }
                                }
                                DuplicateKeyPolicy::LastWins | DuplicateKeyPolicy::PassThrough => {}
                            }

                            let kemn_direct =
                                is_empty_mapping_key_fingerprint(fingerprint.as_ref());
                            // Deserialize the key from recorded events and read the value live.
                            let fingerprint =
                                remembers_seen_keys(&self.cfg).then(|| fingerprint.into_owned());
                            let location = key_node.location();
                            let events = key_node.take_events();
                            let Some(key_seed) = seed.take() else {
                                return Err(Error::InternalSeedReusedForMapKey { location });
                            };

                            // Same reasoning as the buffered path above: set key-span fallback
                            // before key deserialization so errors during key parsing are
                            // attributed to this key.
                            match &mut self.fallback_guard {
                                Some(guard) => guard.replace_location(location),
                                None => {
                                    self.fallback_guard =
                                        Some(MissingFieldLocationGuard::new(location));
                                }
                            }

                            let key_value =
                                self.deserialize_recorded_key(key_seed, events, kemn_direct)?;
                            self.have_key = true;
                            self.pending_field_comments = key_comments;
                            self.pending_value = None; // value will be read live

                            if let Some(fingerprint) = fingerprint {
                                self.seen.insert(fingerprint);
                            }
                            return Ok(Some(key_value));
                        }
                        None => return Err(eof_with_loc(self.ev)),
                    }
                }
            }

            /// Provide the value corresponding to the most recently yielded key.
            fn next_value_seed<Vv>(&mut self, seed: Vv) -> Result<Vv::Value, Error>
            where
                Vv: de::DeserializeSeed<'de>,
            {
                if !self.have_key {
                    return Err(Error::ValueRequestedBeforeKey {
                        location: self.ev.last_location(),
                    });
                }
                self.have_key = false;

                #[cfg(feature = "path_map")]
                let pending_segment = self.pending_path_segment.take();

                let field_comments = std::mem::take(&mut self.pending_field_comments);
                let mut value_separator_comments =
                    std::mem::take(&mut self.pending_value_separator_comments);
                let mut value_comments = std::mem::take(&mut self.pending_value_comments);

                if let Some(events) = self.pending_value.take() {
                    let (events, fallback_reference_location) = *events;
                    // Each captured node retains its own origin. Fixing the reference to
                    // the outer value would mistake ordinary descendants for aliases.
                    let mut replay = ReplayEvents::new(
                        events,
                        #[cfg(feature = "properties")]
                        self.ev.property_interpolation().clone(),
                    );

                    // Definition-site location: where the node is defined in the YAML.
                    // For aliases, this will point at the anchor definition.
                    let defined_location = match replay.peek()? {
                        Some(ev) => ev.location(),
                        None => replay.last_location(),
                    };
                    let alias_reference_location = replay.alias_reference_location();
                    #[cfg(feature = "path_map")]
                    let reference_location = if defined_location == Location::UNKNOWN {
                        fallback_reference_location
                    } else {
                        replay.reference_location()
                    };
                    #[cfg(not(feature = "path_map"))]
                    let _ = fallback_reference_location;

                    #[cfg(feature = "path_map")]
                    {
                        if let (Some(seg), Some(recorder)) =
                            (pending_segment, self.path_recorder.as_deref_mut())
                        {
                            recorder.push(
                                seg.segment,
                                Some(Locations {
                                    reference_location,
                                    defined_location,
                                }),
                                seg.key,
                            );

                            let mut de = YamlDeserializer::new_with_path_recorder(
                                &mut replay,
                                self.cfg,
                                recorder,
                            );
                            de.pending_comments = field_comments;
                            de.pending_value_separator_comments = value_separator_comments;
                            de.pending_value_comments = value_comments;
                            let res = de.deserialize_subtree_seed(
                                seed,
                                alias_reference_location,
                                defined_location,
                            );
                            recorder.pop();
                            return res;
                        }
                    }

                    let mut de = YamlDeserializer::new(&mut replay, self.cfg);
                    de.pending_comments = field_comments;
                    de.pending_value_separator_comments = value_separator_comments;
                    de.pending_value_comments = value_comments;
                    de.deserialize_subtree_seed(seed, alias_reference_location, defined_location)
                } else {
                    let in_key = if let Some(entry) = &self.tag_entry {
                        // The synthetic tag key consumed no YAML event. The payload still
                        // owns its leading comments, and there is no mapping separator.
                        entry.in_key
                    } else {
                        value_separator_comments
                            .extend(self.ev.take_separator_comments_before_mapping_value()?);
                        value_comments.extend(self.ev.take_leading_comments_for_next_node()?);
                        false
                    };

                    // Live stream: get both locations for potential alias error reporting.
                    let defined_location = match self.ev.peek()? {
                        Some(ev) => ev.location(),
                        None => self.ev.last_location(),
                    };

                    #[cfg(feature = "path_map")]
                    let reference_location = self.ev.reference_location();
                    let alias_reference_location = self.ev.alias_reference_location();

                    #[cfg(feature = "path_map")]
                    {
                        if let (Some(seg), Some(recorder)) =
                            (pending_segment, self.path_recorder.as_deref_mut())
                        {
                            recorder.push(
                                seg.segment,
                                Some(Locations {
                                    reference_location,
                                    defined_location,
                                }),
                                seg.key,
                            );

                            let mut de = YamlDeserializer::new_with_path_recorder(
                                self.ev, self.cfg, recorder,
                            );
                            de.in_key = in_key;
                            de.pending_comments = field_comments;
                            de.pending_value_separator_comments = value_separator_comments;
                            de.pending_value_comments = value_comments;
                            let res = de.deserialize_subtree_seed(
                                seed,
                                alias_reference_location,
                                defined_location,
                            );
                            recorder.pop();
                            return res;
                        }
                    }

                    let mut de = YamlDeserializer::new(self.ev, self.cfg);
                    de.in_key = in_key;
                    de.pending_comments = field_comments;
                    de.pending_value_separator_comments = value_separator_comments;
                    de.pending_value_comments = value_comments;
                    let redaction_ctx = de.peek_scalar_redaction_ctx()?;
                    with_scalar_redaction(redaction_ctx, || seed.deserialize(de)).map_err(|e| {
                        attach_alias_locations_if_missing(
                            e,
                            alias_reference_location,
                            defined_location,
                        )
                    })
                }
            }
        }

        let tagged = tag_entry.is_some();
        let (pending, pending_first_key_comments, live_done) =
            if struct_mode && matches!(self.cfg.dup_policy, DuplicateKeyPolicy::LastWins) {
                (
                    collect_last_wins_entries(
                        self.ev,
                        map_start_comments,
                        self.cfg,
                        None,
                        &HashSet::new(),
                        VecDeque::new(),
                    )?,
                    Vec::new(),
                    true,
                )
            } else {
                (VecDeque::new(), map_start_comments, tagged)
            };

        #[cfg(feature = "path_map")]
        let path_recorder = self.path_recorder;

        let mut access = MA {
            ev: self.ev,
            cfg: child_cfg,
            struct_mode,
            have_key: false,
            tag_entry,

            fallback_guard: None,

            #[cfg(feature = "path_map")]
            path_recorder,
            #[cfg(feature = "path_map")]
            pending_path_segment: None,
            #[cfg(feature = "path_map")]
            synthetic_key: matches!(self.map_kind, MapKind::Tagged(_) | MapKind::BufferedTag),

            seen: if !tagged && remembers_seen_keys(&child_cfg) {
                HashSet::with_capacity(8)
            } else {
                HashSet::new()
            },
            pending,
            merge_stack: VecDeque::new(),
            flushing_merges: false,
            live_done,
            pending_value: None,
            pending_field_comments: self.pending_comments,
            pending_value_separator_comments: self.pending_value_separator_comments,
            pending_value_comments: self.pending_value_comments,
            pending_first_key_comments,
        };
        let result = visitor.visit_map(&mut access)?;
        access.finish()?;
        Ok(result)
    }

    /// **Delegates struct deserialization** to the same machinery as mappings.
    ///
    /// `Visitor` origin: From Serde for the caller’s
    /// Rust struct type (usually generated by `#[derive(Deserialize)]`). That
    /// visitor expects a `MapAccess` yielding field names/values.  
    /// **Where does it go?** We call `visitor.visit_map(..)` via `deserialize_map`,
    /// which streams YAML mapping pairs as struct fields.
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        let mut de = self;
        de.map_kind = MapKind::Struct;
        de.deserialize_map(visitor)
    }

    /// Deserialize an externally tagged enum. A bare scalar names a unit variant.
    /// A YAML tag or a single-entry mapping can supply a variant with a payload.
    fn deserialize_enum<V: Visitor<'de>>(
        mut self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        enum Mode<'de, 'a> {
            Unit(EnumScalarId<'de>),
            Map(String, Location),
            /// Scalar and sequence payloads are replayed without the variant tag.
            TaggedReplay(EnumScalarId<'de>, RecordedEvents<'a>),
        }

        let mut tagged_enum = None;
        #[cfg(feature = "path_map")]
        let mut variant_key = None;

        let mode = match self.ev.peek()? {
            Some(Ev::RecursiveAlias { location, .. }) => {
                return Err(Error::RecursiveReferencesRequireWeakTypes {
                    location: *location,
                });
            }
            Some(Ev::Scalar {
                tag,
                raw_tag,
                location,
                ..
            }) => {
                let location = *location;
                // Resolve the variant before interpreting its payload's tag or spelling.
                let tag_name = tagged_enum_variant_name(raw_tag, tag, variants);
                match tag_name {
                    Some(tag_name) if variants.contains(&tag_name.as_str()) => {
                        // Consume the scalar and re-emit it without the tag for payload deserialization.
                        let origin = self.ev.node_origin();
                        let Some(mut ev) = self.ev.next()? else {
                            return Err(eof_with_loc(self.ev));
                        };
                        ev.strip_node_tag();
                        let replay = RecordedEvents::from_event(ev, origin);
                        Mode::TaggedReplay(EnumScalarId::from_name(tag_name, location), replay)
                    }
                    other => {
                        tagged_enum = other.map(|name| (name, location));
                        let view = self.take_scalar_view()?;
                        Self::validate_scalar_tag(
                            view.tag,
                            SfTag::String,
                            "enum variant",
                            view.location,
                        )?;
                        if self.cfg.no_schema
                            && !view.tag.forces_string()
                            && maybe_not_string(
                                &view.effective,
                                &view.style,
                                self.cfg.strict_booleans,
                                self.cfg.numeric_syntax(),
                            )
                        {
                            return Err(self.quoting_required_for_scalar(&view));
                        }
                        Mode::Unit(EnumScalarId::from_view(view))
                    }
                }
            }
            Some(Ev::MapStart {
                tag,
                raw_tag,
                location,
                ..
            }) => {
                let location = *location;
                let tag_name = tagged_enum_variant_name(raw_tag, tag, variants);
                if let Some(tag_name) = tag_name
                    && variants.contains(&tag_name.as_str())
                {
                    self.ev.strip_peeked_node_tag()?;
                    return visitor.visit_enum(EA {
                        variant: EnumScalarId::from_name(tag_name, location),
                        payload: VA {
                            ev: self.ev,
                            cfg: self.cfg,
                            kind: PayloadKind::TaggedMap,
                            anchor_claims: self.anchor_claims,
                            #[cfg(feature = "path_map")]
                            segment: None,
                            #[cfg(feature = "path_map")]
                            path_recorder: self.path_recorder,
                        },
                    });
                }

                self.expect_map_start()?;
                let mut key_de = YamlDeserializer::new(&mut *self.ev, self.cfg);
                key_de.in_key = true;
                if matches!(key_de.ev.peek()?, Some(Ev::Scalar { .. })) {
                    #[cfg(feature = "path_map")]
                    let reference_location = key_de.ev.reference_location();
                    let view = key_de.take_scalar_view()?;
                    #[cfg(feature = "path_map")]
                    {
                        variant_key = Some(Locations {
                            reference_location,
                            defined_location: view.location,
                        });
                    }
                    Self::validate_scalar_tag(
                        view.tag,
                        SfTag::String,
                        "enum variant",
                        view.location,
                    )?;
                    if self.cfg.no_schema
                        && !view.tag.forces_string()
                        && maybe_not_string(
                            &view.effective,
                            &view.style,
                            self.cfg.strict_booleans,
                            self.cfg.numeric_syntax(),
                        )
                    {
                        return Err(key_de.quoting_required_for_scalar(&view));
                    }
                    Mode::Map(view.effective.into_owned(), view.location)
                } else {
                    match self.ev.next()? {
                        Some(other) => {
                            return Err(Error::ExpectedStringKeyForExternallyTaggedEnum {
                                location: other.location(),
                            });
                        }
                        None => return Err(eof_with_loc(self.ev)),
                    }
                }
            }
            Some(Ev::SeqStart {
                tag,
                raw_tag,
                location,
                ..
            }) => {
                let location = *location;
                if let Some(tag_name) = tagged_enum_variant_name(raw_tag, tag, variants)
                    && variants.contains(&tag_name.as_str())
                {
                    // Consume the SeqStart, collect all events until SeqEnd, replay as untagged sequence
                    let origin = self.ev.node_origin();
                    let Some(seq_start) = self.ev.next()? else {
                        return Err(eof_with_loc(self.ev));
                    };
                    let start_loc = seq_start.location();
                    let mut replay_events = RecordedEvents::new();
                    // Re-emit SeqStart without tag
                    if let Ev::SeqStart {
                        anchor, location, ..
                    } = seq_start
                    {
                        replay_events.push(
                            Ev::SeqStart {
                                anchor,
                                tag: SfTag::None,
                                raw_tag: None,
                                location,
                            },
                            origin,
                        );
                    }
                    let mut depth = 1usize;
                    while depth > 0 {
                        let _ = self.ev.peek()?;
                        let origin = self.ev.node_origin();
                        match self.ev.next()? {
                            Some(ev @ (Ev::SeqStart { .. } | Ev::MapStart { .. })) => {
                                depth += 1;
                                replay_events.push(ev, origin);
                            }
                            Some(ev @ (Ev::SeqEnd { .. } | Ev::MapEnd { .. })) => {
                                depth -= 1;
                                replay_events.push(ev, origin);
                            }
                            Some(ev) => {
                                replay_events.push(ev, origin);
                            }
                            None => return Err(eof_with_loc(self.ev)),
                        }
                    }
                    Mode::TaggedReplay(EnumScalarId::from_name(tag_name, start_loc), replay_events)
                } else {
                    if let Some(event) = self.ev.peek()? {
                        validate_node_tag_kind(event)?;
                    }
                    return Err(Error::ExternallyTaggedEnumExpectedScalarOrMapping { location });
                }
            }
            Some(Ev::SeqEnd { location }) => {
                return Err(Error::UnexpectedSequenceEnd {
                    location: *location,
                });
            }
            Some(Ev::MapEnd { location }) => {
                return Err(Error::UnexpectedMappingEnd {
                    location: *location,
                });
            }
            Some(Ev::Taken { location }) => {
                return Err(Error::unexpected("consumed event").with_location(*location));
            }
            None => return Err(eof_with_loc(self.ev)),
        };

        if let Some((tag_name, location)) = tagged_enum
            && tag_name != name
        {
            return Err(Error::TaggedEnumMismatch {
                tagged: tag_name,
                target: name,
                location,
            });
        }

        struct EA<'de, A> {
            variant: EnumScalarId<'de>,
            payload: A,
        }

        impl<'de, A: de::VariantAccess<'de, Error = Error>> de::EnumAccess<'de> for EA<'de, A> {
            type Error = Error;
            type Variant = A;

            /// Provide the variant identifier to Serde and return a `VariantAccess`.
            fn variant_seed<Vv>(self, seed: Vv) -> Result<(Vv::Value, Self::Variant), Error>
            where
                Vv: de::DeserializeSeed<'de>,
            {
                let v = seed.deserialize(self.variant.into_deserializer())?;
                Ok((v, self.payload))
            }
        }

        /// A bare scalar is the entire enum node.
        struct UnitVariantAccess(Location);

        impl UnitVariantAccess {
            fn expected_payload(self, expected: &'static str) -> Error {
                <Error as de::Error>::invalid_type(de::Unexpected::UnitVariant, &expected)
                    .with_location(self.0)
            }
        }

        impl<'de> de::VariantAccess<'de> for UnitVariantAccess {
            type Error = Error;

            fn unit_variant(self) -> Result<(), Error> {
                Ok(())
            }

            fn newtype_variant_seed<T: de::DeserializeSeed<'de>>(
                self,
                _: T,
            ) -> Result<T::Value, Error> {
                Err(self.expected_payload("newtype variant"))
            }

            fn tuple_variant<V: Visitor<'de>>(self, _: usize, _: V) -> Result<V::Value, Error> {
                Err(self.expected_payload("tuple variant"))
            }

            fn struct_variant<V: Visitor<'de>>(
                self,
                _: &'static [&'static str],
                _: V,
            ) -> Result<V::Value, Error> {
                Err(self.expected_payload("struct variant"))
            }
        }

        enum PayloadKind {
            Mapping,
            TaggedMap,
            TaggedReplay,
        }

        struct VA<'de, 'e> {
            ev: &'e mut dyn Events<'de>,
            cfg: Cfg,
            kind: PayloadKind,
            anchor_claims: AnchorClaims,
            #[cfg(feature = "path_map")]
            segment: Option<PendingPathSegment>,
            #[cfg(feature = "path_map")]
            path_recorder: Option<&'e mut PathRecorder>,
        }

        impl<'de> VA<'de, '_> {
            /// Enter the payload only after Serde accepts the variant. Restore
            /// the parent path even when the payload visitor returns an error.
            fn with_payload<R>(
                &mut self,
                f: impl FnOnce(YamlDeserializer<'de, '_>) -> Result<R, Error>,
            ) -> Result<R, Error> {
                #[cfg(feature = "path_map")]
                if let (Some(recorder), Some(segment)) =
                    (self.path_recorder.as_deref_mut(), self.segment.take())
                {
                    let defined_location = self.ev.peek()?.map(Ev::location);
                    let value = defined_location.map(|defined_location| Locations {
                        reference_location: self.ev.reference_location(),
                        defined_location,
                    });
                    recorder.push(segment.segment, value, segment.key);
                    let result = f(YamlDeserializer {
                        anchor_claims: self.anchor_claims,
                        ..YamlDeserializer::new_with_path_recorder(self.ev, self.cfg, recorder)
                    });
                    recorder.pop();
                    return result;
                }

                f(YamlDeserializer {
                    anchor_claims: self.anchor_claims,
                    #[cfg(feature = "path_map")]
                    path_recorder: self.path_recorder.as_deref_mut(),
                    ..YamlDeserializer::new(self.ev, self.cfg)
                })
            }

            /// In map mode (`{ Variant: ... }`) ensure the closing `}` is present.
            fn expect_map_end(&mut self) -> Result<(), Error> {
                match self.ev.next()? {
                    Some(Ev::MapEnd { .. }) => Ok(()),
                    Some(other) => Err(Error::ExpectedMappingEndAfterEnumVariantValue {
                        location: other.location(),
                    }),
                    None => Err(eof_with_loc(self.ev)),
                }
            }
        }

        impl<'de> de::VariantAccess<'de> for VA<'de, '_> {
            type Error = Error;

            /// Handle unit variants with an explicit payload.
            fn unit_variant(mut self) -> Result<(), Error> {
                if matches!(self.kind, PayloadKind::Mapping) {
                    if self.with_payload(|mut de| de.peek_null_value())? {
                        let _ = self.ev.next()?; // consume the null-like scalar
                        return self.expect_map_end();
                    }
                    match self.ev.peek()? {
                        Some(Ev::MapEnd { .. }) => {
                            let _ = self.ev.next()?;
                            Ok(())
                        }
                        Some(other) => Err(Error::UnexpectedValueForUnitEnumVariant {
                            location: other.location(),
                        }),
                        None => Err(eof_with_loc(self.ev)),
                    }
                } else {
                    self.with_payload(|de| de::Deserialize::deserialize(de))
                }
            }

            /// Handle newtype variants by delegating into `Deser`.
            fn newtype_variant_seed<T>(mut self, seed: T) -> Result<T::Value, Error>
            where
                T: de::DeserializeSeed<'de>,
            {
                // Garde derives a one-field tuple path even when Serde
                // deserializes the newtype directly from its payload.
                #[cfg(feature = "path_map")]
                if self
                    .path_recorder
                    .as_ref()
                    .is_some_and(|r| r.garde_enum_paths)
                {
                    self.segment = Some(PendingPathSegment {
                        segment: 0usize.into(),
                        key: None,
                    });
                }
                let deserialize = |mut de: YamlDeserializer<'de, '_>| {
                    let ctx = de.peek_scalar_redaction_ctx()?;
                    with_subtree_redaction(ctx, || seed.deserialize(de))
                };
                if matches!(self.kind, PayloadKind::TaggedReplay) {
                    return self.with_payload(deserialize);
                }

                let defined_location = match self.ev.peek()? {
                    Some(ev) => ev.location(),
                    None => self.ev.last_location(),
                };
                let alias_reference_location = self.ev.alias_reference_location();
                let value = self.with_payload(deserialize).map_err(|e| {
                    attach_alias_locations_if_missing(e, alias_reference_location, defined_location)
                })?;
                if matches!(self.kind, PayloadKind::Mapping) {
                    self.expect_map_end()?;
                }
                Ok(value)
            }

            /// Handle tuple variants via `deserialize_tuple`.
            fn tuple_variant<Vv>(mut self, len: usize, visitor: Vv) -> Result<Vv::Value, Error>
            where
                Vv: Visitor<'de>,
            {
                let result = self.with_payload(|de| de.deserialize_tuple(len, visitor))?;
                if matches!(self.kind, PayloadKind::Mapping) {
                    self.expect_map_end()?;
                }
                Ok(result)
            }

            /// Handle struct variants via `deserialize_struct`.
            fn struct_variant<Vv>(
                mut self,
                fields: &'static [&'static str],
                visitor: Vv,
            ) -> Result<Vv::Value, Error>
            where
                Vv: Visitor<'de>,
            {
                let result = self.with_payload(|de| de.deserialize_struct("", fields, visitor))?;
                if matches!(self.kind, PayloadKind::Mapping) {
                    self.expect_map_end()?;
                }
                Ok(result)
            }
        }

        match mode {
            Mode::Unit(variant) => visitor.visit_enum(EA {
                payload: UnitVariantAccess(variant.location),
                variant,
            }),
            Mode::Map(variant, variant_location) => {
                // A YAML mapping introduces a key, whereas garde paths start
                // directly at the variant's fields for either YAML spelling.
                #[cfg(feature = "path_map")]
                let segment = self
                    .path_recorder
                    .as_ref()
                    .filter(|r| !r.garde_enum_paths)
                    .map(|_| PendingPathSegment {
                        segment: variant.as_str().into(),
                        key: variant_key,
                    });
                visitor.visit_enum(EA {
                    variant: EnumScalarId::from_name(variant, variant_location),
                    payload: VA {
                        ev: self.ev,
                        cfg: self.cfg,
                        kind: PayloadKind::Mapping,
                        // In `{V: value}` the value is a separate node with its own anchor.
                        anchor_claims: AnchorClaims::default(),
                        #[cfg(feature = "path_map")]
                        segment,
                        #[cfg(feature = "path_map")]
                        path_recorder: self.path_recorder,
                    },
                })
            }
            Mode::TaggedReplay(variant, replay_buf) => {
                let mut replay = Box::new(ReplayEvents::new(
                    replay_buf,
                    #[cfg(feature = "properties")]
                    self.ev.property_interpolation().clone(),
                ));
                visitor.visit_enum(EA {
                    variant,
                    payload: VA {
                        ev: &mut *replay,
                        cfg: self.cfg,
                        kind: PayloadKind::TaggedReplay,
                        anchor_claims: self.anchor_claims,
                        #[cfg(feature = "path_map")]
                        segment: None,
                        #[cfg(feature = "path_map")]
                        path_recorder: self.path_recorder,
                    },
                })
            }
        }
    }

    /// Serde collects flattened map keys through the identifier visitor.
    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        if self.cfg.preserve_binary_in_enums_and_flatten
            && self.in_key
            && let Some(Ev::Scalar { tag, .. }) = self.ev.peek()?
            && *tag == SfTag::Binary
        {
            return self.deserialize_byte_buf(visitor);
        }
        self.deserialize_str(visitor)
    }

    /// Consume the ignored value with the usual tag, mapping and budget checks.
    fn deserialize_ignored_any<V: Visitor<'de>>(
        mut self,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        // Reject protects against losing non-finite floats during conversion.
        // The visitor discards this value, and only this subtree inherits the change.
        if self.cfg.non_finite_float_policy == NonFiniteFloatPolicy::Reject {
            self.cfg.non_finite_float_policy = NonFiniteFloatPolicy::PassThrough;
        }
        self.deserialize_any(visitor)
    }
}

#[cfg(all(test, feature = "properties"))]
mod tests {
    use super::super::events::PropertyInterpolation;
    use super::super::options::{Options, PropertySyntax};
    use super::*;

    #[test]
    fn effective_scalar_value_without_property_map_returns_original_scalar() {
        let budget = crate::Budget::default();
        let mut events = ReplayEvents::new(
            Vec::new(),
            PropertyInterpolation::new(None, PropertySyntax::Braced, Some(&budget)),
        );
        let de = YamlDeserializer::new(&mut events, Cfg::from_options(&Options::default()));

        let value = de
            .effective_scalar_value(Cow::Borrowed("${MISSING}"), Location::new(1, 1))
            .expect("missing property map should not be treated as interpolation");

        assert_eq!(value, Cow::Borrowed("${MISSING}"));
    }
}

#[cfg(all(test, feature = "path_map"))]
mod path_map_coverage_tests {
    use super::*;
    use crate::path_map::PathKey;
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[test]
    fn complex_keys_do_not_record_paths_for_their_values() {
        #[derive(Deserialize)]
        struct Config {
            complex: BTreeMap<Vec<u8>, BTreeMap<String, u8>>,
            regular: u8,
        }

        let yaml = "complex:\n  ? [1, 2]\n  : {leaf: 7}\nregular: 9\n";
        let (config, paths) =
            crate::with_deserializer_from_str(yaml, |de| de.deserialize_with_path_map::<Config>())
                .unwrap();

        assert_eq!(config.complex[&vec![1, 2]]["leaf"], 7);
        assert_eq!(config.regular, 9);
        let complex = PathKey::from("complex");
        assert!(paths.contains_exact(&complex));
        assert!(!paths.contains_exact(&complex.join_key("leaf")));
        let regular = PathKey::from("regular");
        let value = paths.locations_exact(&regular).unwrap().defined_location;
        assert_eq!((value.line(), value.column()), (4, 10));
    }

    #[derive(Debug, Deserialize, PartialEq)]
    enum Choice {
        Unit,
        Number(u8),
    }

    #[test]
    fn sequence_without_matching_variant_is_not_an_enum() {
        for yaml in ["[7]", "!Unknown [7]"] {
            let error = crate::with_deserializer_from_str(yaml, |de| {
                de.deserialize_with_path_map::<Choice>()
            })
            .unwrap_err();
            assert!(matches!(
                error.without_snippet(),
                Error::ExternallyTaggedEnumExpectedScalarOrMapping { .. }
            ));
        }

        let (value, paths) = crate::with_deserializer_from_str("Number: 7", |de| {
            de.deserialize_with_path_map::<Choice>()
        })
        .unwrap();
        assert_eq!(value, Choice::Number(7));
        assert!(paths.contains_exact(&PathKey::from("Number")));
    }

    fn replay(events: Vec<Ev<'static>>) -> ReplayEvents<'static> {
        ReplayEvents::new(
            events,
            #[cfg(feature = "properties")]
            PropertyInterpolation::new(None, PropertySyntax::Braced, None),
        )
    }

    fn scalar(value: &'static str, location: Location) -> Ev<'static> {
        Ev::Scalar {
            value: Cow::Borrowed(value),
            tag: SfTag::None,
            raw_tag: None,
            original_tag: None,
            style: ScalarStyle::plain(),
            anchor: 0,
            location,
        }
    }

    #[test]
    fn replayed_null_is_a_real_node_with_a_root_path() {
        let location = Location::new(3, 5);
        let mut events = replay(vec![scalar("null", location)]);
        let cfg = Cfg::from_options(&crate::Options::default());
        let (value, paths) = YamlDeserializer::new(&mut events, cfg)
            .deserialize_with_path_map::<Option<u8>>()
            .unwrap();

        assert_eq!(value, None);
        let root = paths.locations_exact(&PathKey::new()).unwrap();
        assert_eq!(root.reference_location, location);
        assert_eq!(root.defined_location, location);
        assert!(events.peek().unwrap().is_none());
    }

    #[test]
    fn empty_binary_replay_reports_eof() {
        let mut events = replay(Vec::new());
        let cfg = Cfg::from_options(&crate::Options::default());
        let error = YamlDeserializer::new(&mut events, cfg)
            .deserialize_with_path_map::<crate::Binary<Vec<u8>>>()
            .unwrap_err();
        assert!(matches!(error.without_snippet(), Error::Eof { .. }));
    }

    #[test]
    fn truncated_enum_replay_reports_eof_at_the_variant_key() {
        let location = Location::new(2, 3);
        // The parser normally supplies a value and a mapping end. A deliberately
        // truncated replay exercises the defensive EOF handling of both payload kinds.
        for variant in ["Unit", "Number"] {
            let mut events = replay(vec![
                Ev::MapStart {
                    anchor: 0,
                    tag: SfTag::None,
                    raw_tag: None,
                    location: Location::new(1, 1),
                },
                scalar(variant, location),
            ]);
            let cfg = Cfg::from_options(&crate::Options::default());
            let error = YamlDeserializer::new(&mut events, cfg)
                .deserialize_with_path_map::<Choice>()
                .unwrap_err();

            assert!(matches!(
                error.without_snippet(),
                Error::Eof { location: actual } if *actual == location
            ));
        }
    }
}
