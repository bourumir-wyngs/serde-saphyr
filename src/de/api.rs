use std::io::Read;

use serde_core::de::DeserializeOwned;

use super::buffered_input::DynReader;
use super::decode::DecodedReader;
use super::with_deserializer::deserialize_stream_document;
use super::{Error, Events, Options, ring_reader};
use crate::budget::EnforcingPolicy;
use crate::de_error::AnonymousSource;
use crate::de_snippet::SnippetCursor;
use crate::live_events::LiveEvents;

/// Report invalid options before inspecting the input, even for non-UTF-8 bytes.
pub(super) fn validated_utf8<'a>(bytes: &'a [u8], options: &Options) -> Result<&'a str, Error> {
    options.validate()?;
    std::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8Input)
}

#[cfg(all(feature = "deserialize", feature = "include"))]
pub(crate) fn resolver_from_options<'a>(
    options: &Options,
) -> Option<Box<crate::input_source::IncludeResolver<'a>>> {
    options.include_resolver.clone().map(|rc_refcell| {
        Box::new(move |req: crate::input_source::IncludeRequest<'_>| rc_refcell.borrow_mut()(req))
            as Box<crate::input_source::IncludeResolver<'a>>
    })
}

/// Deserialize any `T: serde::de::Deserialize<'de>` directly from a YAML string.
///
/// This is the simplest entry point; it parses a single YAML document. If the
/// input contains multiple documents, this returns an error advising to use
/// [`from_str_multiple`] or [`from_str_multiple_with_options`].
///
/// This function supports both owned types (like `String`) and borrowed types
/// (like `&str`). For borrowed types, the deserialized value's lifetime is tied
/// to the input string's lifetime.
///
/// **Note**: Borrowing only works for simple plain scalars that don't require
/// any transformation (no multi-line folding, no escape processing). For
/// transformed strings, deserialization to `&str` will fail with a helpful
/// error message suggesting to use `String` or `Cow<str>` instead.
///
/// Example: read a small `Config` structure from a YAML string.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
///     name: My Application
///     enabled: true
///     retries: 5
/// "#;
///
/// let cfg: Config = serde_saphyr::from_str(yaml).unwrap();
/// assert!(cfg.enabled);
/// ```
///
/// Example: read a structure with borrowed string fields.
///
/// Borrowed strings are supported when deserializing from an in-memory input (`from_str` / `from_slice`),
/// and only when the scalar exists verbatim in the input (i.e., no escape processing, folding, or other
/// normalization is required). If the YAML scalar requires transformation, deserializing into `&str`
/// fails with an error suggesting `String` or `Cow<str>`.
///
/// Note: reader-based entry points like [`from_reader`] require `DeserializeOwned` and therefore cannot
/// return values that borrow from the input.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Data<'a> {
///     name: &'a str,
///     value: i32,
/// }
///
/// let yaml = "name: hello\nvalue: 42\n";
///
/// let data: Data = serde_saphyr::from_str(yaml).unwrap();
/// assert_eq!(data.name, "hello");
/// assert_eq!(data.value, 42);
/// ```
#[cfg(feature = "deserialize")]
pub fn from_str<'de, T>(input: &'de str) -> Result<T, Error>
where
    T: serde_core::de::Deserialize<'de>,
{
    from_str_with_options(input, Options::default())
}

#[cfg(feature = "deserialize")]
fn from_str_with_options_impl<'de, T>(input: &'de str, options: Options) -> Result<T, Error>
where
    T: serde_core::de::Deserialize<'de>,
{
    super::with_deserializer::with_deserializer_from_str_with_options(input, options, |de| {
        T::deserialize(de)
    })
}

/// Deserialize a single YAML document with configurable [`Options`].
///
/// This function supports both owned types (like `String`) and borrowed types
/// (like `&str`). For borrowed types, the deserialized value's lifetime is tied
/// to the input string's lifetime.
///
/// Example: read a small `Config` with a custom budget and default duplicate-key policy.
///
/// ```rust
/// use serde::Deserialize;
/// use serde_saphyr::DuplicateKeyPolicy;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
///      name: My Application
///      enabled: true
///      retries: 5
/// "#;
///
/// let options = serde_saphyr::options! {
///     budget: serde_saphyr::budget! {
///         max_anchors: 200,
///     },
///     duplicate_keys: DuplicateKeyPolicy::FirstWins,
/// };
/// let cfg: Config = serde_saphyr::from_str_with_options(yaml, options).unwrap();
/// assert_eq!(cfg.retries, 5);
/// ```
#[cfg(feature = "deserialize")]
pub fn from_str_with_options<'de, T>(input: &'de str, options: Options) -> Result<T, Error>
where
    T: serde_core::de::Deserialize<'de>,
{
    from_str_with_options_impl(input, options)
}

#[cfg(feature = "deserialize")]
enum RootSource<'a, 'input> {
    Str(&'a mut SnippetCursor<'input>),
    Reader { text: &'a str, start_line: usize },
}

#[cfg(feature = "deserialize")]
pub(crate) struct StrSnippetContext<'a> {
    cursor: SnippetCursor<'a>,
    with_snippet: bool,
    crop_radius: usize,
}

#[cfg(feature = "deserialize")]
impl<'a> StrSnippetContext<'a> {
    pub(crate) fn new(input: &'a str, with_snippet: bool, crop_radius: usize) -> Self {
        Self {
            cursor: SnippetCursor::new(input),
            with_snippet,
            crop_radius,
        }
    }

    pub(crate) fn attach_snippet(&mut self, err: Error, src: &LiveEvents<'_>) -> Error {
        if !self.with_snippet {
            return err;
        }
        attach_source_snippets(
            err,
            RootSource::Str(&mut self.cursor),
            src,
            self.crop_radius,
        )
    }
}

#[cfg(feature = "deserialize")]
pub(crate) enum ReaderSnippetContext<'r> {
    Disabled,
    Enabled {
        shared_ring: ring_reader::SharedRingReader<DecodedReader<'r>>,
        crop_radius: usize,
    },
}

#[cfg(feature = "deserialize")]
impl<'r> ReaderSnippetContext<'r> {
    // Erasing the reader type here compiles the input pipeline once in this crate.
    pub(crate) fn from_reader(
        reader: DynReader<'r>,
        options: Options,
        scope: EnforcingPolicy,
    ) -> (LiveEvents<'r>, Self) {
        let crop_radius = options.crop_radius;
        // Diagnostics and the parser must see the same decoded bytes. In UTF-16
        // even an ordinary character such as č can contain a raw CR byte.
        let reader = DecodedReader::new(reader);
        if !options.with_snippet || crop_radius == 0 {
            return (
                LiveEvents::from_decoded_reader(Box::new(reader), options, scope),
                Self::Disabled,
            );
        }

        let shared_ring = ring_reader::SharedRingReader::new(reader);
        let ring_handle = ring_reader::SharedRingReaderHandle::new(&shared_ring);
        (
            LiveEvents::from_decoded_reader(Box::new(ring_handle), options, scope),
            Self::Enabled {
                shared_ring,
                crop_radius,
            },
        )
    }

    pub(crate) fn attach_snippet(&self, err: Error, src: &LiveEvents<'_>) -> Error {
        let Self::Enabled {
            shared_ring,
            crop_radius,
        } = self
        else {
            return err;
        };

        // Fetching a snippet can read ahead and block on a stream. These errors
        // can be returned before the callback has consumed any input.
        if matches!(err.without_snippet(), Error::InvalidOptions { .. })
            || (matches!(err.without_snippet(), Error::DeserializationCallback { .. })
                && err.location().is_none())
        {
            return err;
        }

        match shared_ring.get_recent() {
            Ok(snapshot) => {
                let (lines, start_line) = snapshot.snippet_lines();
                let text = String::from_utf8_lossy(lines);
                let root = RootSource::Reader {
                    text: text.as_ref(),
                    start_line,
                };
                attach_source_snippets(err, root, src, *crop_radius)
            }
            Err(_) => err,
        }
    }
}

#[cfg(feature = "deserialize")]
fn attach_source_snippets(
    err: Error,
    mut root: RootSource<'_, '_>,
    #[allow(unused_variables)] events: &LiveEvents<'_>,
    crop_radius: usize,
) -> Error {
    if crop_radius == 0 {
        return err;
    }
    let region_for = |location: crate::Location, _keep_origin: bool| {
        let crop = |text: &str, name: &str, start_line| {
            crate::de_error::cropped_region_for_location(
                text,
                name,
                &location,
                crate::de_snippet::LineMapping::Offset { start_line },
                crop_radius,
            )
        };
        #[cfg(feature = "include")]
        if location.source_id() > 1 {
            let recorded = events.recorded_source(location.source_id())?;
            return match recorded.text.as_deref() {
                Some(text) => crop(text, &recorded.name, 1),
                None if _keep_origin => Some(crate::de_error::CroppedRegion::origin_only(
                    &recorded.name,
                    location,
                )),
                None => None,
            };
        }
        let (text, start_line, source) = match &mut root {
            RootSource::Str(cursor) => {
                let (text, start_line) = cursor.window(location.line as usize)?;
                (text, start_line, AnonymousSource::Str)
            }
            RootSource::Reader { text, start_line } => {
                (*text, *start_line, AnonymousSource::Reader)
            }
        };
        let name = source.default_name();
        let mut region = crop(text, name.as_ref(), start_line)?;
        region.anonymous_source = Some(source);
        Some(region)
    };

    #[cfg(feature = "include")]
    let include_sites = |source_id| {
        if source_id <= 1 {
            return Vec::new();
        }
        events
            .recorded_source_chain(source_id)
            .into_iter()
            .filter(|source| source.parent_source_id.is_some())
            .map(|source| source.include_location)
            .collect()
    };
    #[cfg(not(feature = "include"))]
    let include_sites = |_| Vec::new();
    err.with_snippet_regions(crop_radius, region_for, include_sites)
}

/// Iterate over YAML documents without collecting them. Values can borrow from
/// `input` and remain usable after advancing or dropping the iterator.
///
/// Empty and null documents are skipped as in [`from_multiple`]. To preserve
/// their positions, use [`iter_from_str_with_options`] with
/// [`Options::skip_null_documents`] set to `false`.
/// Strings that require unescaping or folding cannot be borrowed as `&str`.
/// Use `String` for those fields.
///
/// The default budget covers the whole string. It allows 1,024 documents,
/// including skipped documents, and 1,000,000 nodes and 1,000,000 events in
/// total. Use [`iter_from_str_with_options`] with [`EnforcingPolicy::PerDocument`]
/// to reset these structural limits for each document and remove the count limit.
///
/// ```rust
/// let yaml = String::from("red\n---\nblue\n");
/// let mut docs = serde_saphyr::iter_from_str::<&str>(&yaml);
/// let first = docs.next().unwrap()?;
/// let second = docs.next().unwrap()?;
/// drop(docs);
/// assert_eq!((first, second), ("red", "blue"));
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
#[cfg(feature = "deserialize")]
pub fn iter_from_str<'de, T>(input: &'de str) -> impl Iterator<Item = Result<T, Error>> + 'de
where
    T: serde_core::Deserialize<'de>,
{
    iter_from_str_with_options(input, Options::default())
}

/// Iterate over YAML documents borrowing from `input`, with custom [`Options`].
///
/// By default, `next()` skips empty and null documents. To read the first
/// document even when it is null, disable [`Options::skip_null_documents`].
///
/// ```rust
/// use serde_saphyr::{iter_from_str_with_options, options};
///
/// let input = "---\n---\n42\n";
/// let opts = options! { skip_null_documents: false };
/// let mut docs = iter_from_str_with_options::<Option<u32>>(input, opts);
/// assert_eq!(docs.next().transpose()?, Some(None));
/// assert_eq!(docs.next().transpose()?, Some(Some(42)));
/// assert_eq!(docs.next().transpose()?, None);
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
///
/// Like [`from_str_multiple_with_options`], this uses [`Options::budget_scope`]
/// and defaults to [`EnforcingPolicy::AllContent`] (1,024 documents across
/// the string, including skipped documents). Exhaust the iterator to validate
/// the whole input. The alias-to-anchor ratio can yield an error after the
/// last successful value.
///
/// Both per-document policies check that ratio before yielding each value.
/// [`EnforcingPolicy::PerDocument`] ignores the document limit, while
/// [`EnforcingPolicy::PerDocumentCounting`] enforces it across the string.
///
/// The iterator checks the options at construction and reports any configuration
/// error once, on the first call to `next()`. Call [`Options::validate`] first to
/// handle it immediately. Invalid options and budget breaches end iteration.
///
/// After a type or syntax error, calling `next()` attempts recovery as in
/// [`read_with_options`]. A malformed quoted scalar can make a fragment
/// look like a new document.
/// Stop at the first error if such fragments are unacceptable.
#[cfg(feature = "deserialize")]
pub fn iter_from_str_with_options<'de, T>(
    input: &'de str,
    options: Options,
) -> impl Iterator<Item = Result<T, Error>> + 'de
where
    T: serde_core::Deserialize<'de>,
{
    let mut snippets = StrSnippetContext::new(input, options.with_snippet, options.crop_radius);
    let cfg = crate::de::Cfg::from_options(&options);
    let mut src = LiveEvents::from_str_with_scope(input, options.budget_scope, options);

    std::iter::from_fn(move || {
        next_document(&mut src, cfg)
            .map_err(|err| snippets.attach_snippet(err, &src))
            .transpose()
    })
}

/// Deserialize multiple YAML documents from a single string into a vector of `T`.
/// Completely empty documents, untagged plain null-like documents, and `!!null` documents
/// with a null spelling are skipped. Application-tagged roots are deserialized, even with
/// null payloads.
///
/// Supports both owned values and values borrowing from the input string. Borrowed values
/// cannot outlive the input, and strings requiring transformation cannot be borrowed as `&str`;
/// see [`from_str_multiple`] for details and for collecting into other collection types.
///
/// Since 2.0, function pointers or callbacks accepting any input lifetime may need a
/// forwarding closure such as `|input| from_multiple::<String>(input)`.
///
/// Example: read two `Config` documents separated by `---`.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
/// name: First
/// enabled: true
/// retries: 1
/// ---
/// name: Second
/// enabled: false
/// retries: 2
/// "#;
///
/// let cfgs: Vec<Config> = serde_saphyr::from_multiple(yaml).unwrap();
/// assert_eq!(cfgs.len(), 2);
/// assert_eq!(cfgs[0].name, "First");
/// ```
#[cfg(feature = "deserialize")]
pub fn from_multiple<'de, T>(input: &'de str) -> Result<Vec<T>, Error>
where
    T: serde_core::Deserialize<'de>,
{
    from_str_multiple::<T, Vec<T>>(input)
}

/// Deserialize multiple YAML documents into a vector with configurable [`Options`].
///
/// Like [`from_multiple`], this supports owned and borrowed values. By default,
/// empty documents, untagged nulls, and valid `!!null` scalars are skipped.
/// This includes interpolated nulls with `DockerComposeWithNulls`. Set
/// [`Options::skip_null_documents`] to `false` to deserialize them as `T`.
/// Application-tagged roots are always deserialized.
/// Use [`from_str_multiple_with_options`] to collect into other collection types.
/// [`Options::budget_scope`] defaults to the whole input. Select
/// [`EnforcingPolicy::PerDocumentCounting`] to retain the document count limit
/// while applying structural limits separately to each document,
/// or [`EnforcingPolicy::PerDocument`] for an unlimited document count.
///
/// Since 2.0, function pointers or callbacks accepting any input lifetime may need a
/// forwarding closure such as `|input, options| from_multiple_with_options::<String>(input, options)`.
///
/// Example: two `Config` documents with a custom budget.
///
/// ```rust
/// use serde::Deserialize;
/// use serde_saphyr::DuplicateKeyPolicy;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
/// name: First
/// enabled: true
/// retries: 1
/// ---
/// name: Second
/// enabled: false
/// retries: 2
/// "#;
///
/// let options = serde_saphyr::options! {
///     budget: serde_saphyr::budget! {
///         max_anchors: 200,
///     },
///     duplicate_keys: DuplicateKeyPolicy::FirstWins,
/// };
/// let cfgs: Vec<Config> = serde_saphyr::from_multiple_with_options(yaml, options).unwrap();
/// assert_eq!(cfgs.len(), 2);
/// assert!(!cfgs[1].enabled);
/// ```
#[cfg(feature = "deserialize")]
pub fn from_multiple_with_options<'de, T>(
    input: &'de str,
    options: Options,
) -> Result<Vec<T>, Error>
where
    T: serde_core::Deserialize<'de>,
{
    from_str_multiple_with_options::<T, Vec<T>>(input, options)
}

/// Deserialize multiple YAML documents from a string into a collection, supporting borrowed values.
/// Empty, untagged null-like, and `!!null` documents with a null spelling are skipped, as with
/// [`from_multiple`]. Application-tagged roots are deserialized, even with null payloads.
///
/// The collection is initialized with [`Default`] and extended with each document in input
/// order. Any `C: Default + Extend<T>` is supported, including `Vec<T>`, `VecDeque<T>`,
/// and sets. The collection determines how ordering and duplicate values are handled.
/// Specify both types when using turbofish syntax, for example `::<String, Vec<_>>`.
/// If the collection implements `Extend` for multiple item types, specify `T` explicitly
/// to resolve ambiguity, for example `::<i32, Vec<_>>`.
/// Use [`from_multiple`] to return a `Vec<T>` with a single type argument.
///
/// This function supports both owned types (like `String`) and borrowed types (like `&str`).
/// Borrowed values refer to the input string and cannot outlive it.
///
/// Strings can be borrowed when their parsed value exists verbatim in the input, including
/// plain scalars and simple quoted strings. Strings requiring escape processing, folding,
/// or other transformations cannot be deserialized into `&str`; use `String` or a
/// `#[serde(borrow)]`-annotated `Cow<'a, str>` field to handle those values.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize)]
/// struct Person<'a> {
///     name: &'a str,
/// }
///
/// let yaml = String::from("name: Alice\n---\nname: Bob\n");
/// let people: Vec<Person<'_>> = serde_saphyr::from_str_multiple(&yaml)?;
/// assert_eq!(people[0].name, "Alice");
/// assert_eq!(people[1].name, "Bob");
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
#[cfg(feature = "deserialize")]
pub fn from_str_multiple<'de, T, C>(input: &'de str) -> Result<C, Error>
where
    T: serde_core::Deserialize<'de>,
    C: Default + Extend<T>,
{
    from_str_multiple_with_options::<T, C>(input, Options::default())
}

/// Deserialize multiple YAML documents into a collection with configurable [`Options`], supporting borrowed values.
/// [`Options::skip_null_documents`] works as in [`from_multiple_with_options`].
/// Application-tagged roots are deserialized, even with null payloads.
///
/// Like [`from_str_multiple`], this function supports both owned values and values borrowing
/// from the input string, collected into any `C: Default + Extend<T>`.
/// Borrowed values cannot outlive the input, and strings requiring
/// transformation cannot be borrowed as `&str`.
/// Use [`from_multiple_with_options`] to return a `Vec<T>` with a single type argument.
/// [`Options::budget_scope`] selects whole-input or per-document limits.
///
/// ```rust
/// use std::collections::BTreeSet;
///
/// let yaml = String::from("first\n---\nsecond\n---\nfirst\n");
/// let options = serde_saphyr::options! { with_snippet: false };
/// let values = serde_saphyr::from_str_multiple_with_options::<&str, BTreeSet<_>>(&yaml, options)?;
/// assert_eq!(values, BTreeSet::from(["first", "second"]));
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
#[cfg(feature = "deserialize")]
pub fn from_str_multiple_with_options<'de, T, C>(
    input: &'de str,
    options: Options,
) -> Result<C, Error>
where
    T: serde_core::Deserialize<'de>,
    C: Default + Extend<T>,
{
    options.validate()?;
    let mut snippet_ctx = StrSnippetContext::new(input, options.with_snippet, options.crop_radius);
    let cfg = crate::de::Cfg::from_options(&options);
    let mut src = LiveEvents::from_str_with_scope(input, options.budget_scope, options);
    let mut values = C::default();
    let mut wrap_err = |e, src: &LiveEvents<'_>| snippet_ctx.attach_snippet(e, src);

    loop {
        match src.peek() {
            Ok(Some(_)) => {
                let value = deserialize_stream_document(
                    &mut src,
                    cfg,
                    |de| T::deserialize(de),
                    &mut wrap_err,
                )?;
                values.extend(value);
            }
            Ok(None) => break,
            Err(e) => {
                return Err(wrap_err(e, &src));
            }
        }
    }

    if let Err(e) = src.finish() {
        return Err(wrap_err(e, &src));
    }
    Ok(values)
}

/// Deserialize a single YAML document from a UTF-8 byte slice.
///
/// UTF-8 only (due borrowing). For UTF-16 input, use [`from_reader`] instead:
/// `let reader = std::io::Cursor::new(bytes);`
/// `let cfg: Config = serde_saphyr::from_reader(reader)?;`
///
/// This is equivalent to [`from_str`], but accepts `&[u8]` and validates it is
/// valid UTF-8 before parsing.
///
/// This function supports both owned types (like `String`) and borrowed types
/// (like `&str`). For borrowed types, the deserialized value's lifetime is tied
/// to the input byte slice's lifetime.
///
/// Example: read a small `Config` structure from bytes.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
/// name: My Application
/// enabled: true
/// retries: 5
/// "#;
/// let bytes = yaml.as_bytes();
/// let cfg: Config = serde_saphyr::from_slice(bytes).unwrap();
/// assert!(cfg.enabled);
/// ```
///
#[cfg(feature = "deserialize")]
pub fn from_slice<'de, T>(bytes: &'de [u8]) -> Result<T, Error>
where
    T: serde_core::Deserialize<'de>,
{
    from_slice_with_options(bytes, Options::default())
}

/// Deserialize a single YAML document from a UTF-8 byte slice with configurable [`Options`].
///
/// Example: read a small `Config` with a custom budget from bytes.
///
/// ```rust
/// use serde::Deserialize;
/// use serde_saphyr::DuplicateKeyPolicy;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
///      name: My Application
///      enabled: true
///      retries: 5
/// "#;
/// let bytes = yaml.as_bytes();
/// let options = serde_saphyr::options! {
///     budget: serde_saphyr::budget! {
///         max_anchors: 200,
///     },
///     duplicate_keys: DuplicateKeyPolicy::FirstWins,
/// };
/// let cfg: Config = serde_saphyr::from_slice_with_options(bytes, options).unwrap();
/// assert_eq!(cfg.retries, 5);
/// ```
#[cfg(feature = "deserialize")]
pub fn from_slice_with_options<'de, T>(bytes: &'de [u8], options: Options) -> Result<T, Error>
where
    T: serde_core::Deserialize<'de>,
{
    let s = validated_utf8(bytes, &options)?;
    from_str_with_options(s, options)
}

/// Deserialize multiple YAML documents from a UTF-8 byte slice into a vector of `T`.
/// Empty, untagged null-like, and `!!null` documents with a null spelling are skipped, as with
/// [`from_multiple`]. Application-tagged roots are deserialized, even with null payloads.
///
/// Supports both owned values and values borrowing from the input byte slice. Borrowed
/// values cannot outlive the input, and strings requiring transformation cannot be borrowed
/// as `&str`; see [`from_str_multiple`] for details. Invalid UTF-8 returns [`Error::InvalidUtf8Input`].
/// Use [`from_bytes_multiple`] to collect into other collection types.
///
/// Since 2.0, function pointers or callbacks accepting any input lifetime may need a
/// forwarding closure such as `|bytes| from_slice_multiple::<String>(bytes)`.
///
/// Example: read two `Config` documents separated by `---` from bytes.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
/// name: First
/// enabled: true
/// retries: 1
/// ---
/// name: Second
/// enabled: false
/// retries: 2
/// "#;
/// let bytes = yaml.as_bytes();
/// let cfgs: Vec<Config> = serde_saphyr::from_slice_multiple(bytes).unwrap();
/// assert_eq!(cfgs.len(), 2);
/// assert_eq!(cfgs[0].name, "First");
/// ```
#[cfg(feature = "deserialize")]
pub fn from_slice_multiple<'de, T>(bytes: &'de [u8]) -> Result<Vec<T>, Error>
where
    T: serde_core::Deserialize<'de>,
{
    from_bytes_multiple::<T, Vec<T>>(bytes)
}

/// Deserialize multiple YAML documents from a UTF-8 byte slice into a vector with configurable [`Options`].
///
/// Like [`from_multiple_with_options`], this supports owned and borrowed values and
/// honors [`Options::skip_null_documents`]. Invalid UTF-8 returns [`Error::InvalidUtf8Input`].
/// Use [`from_bytes_multiple_with_options`] to collect into other collection types.
/// [`Options::budget_scope`] selects whole-input or per-document limits.
///
/// Since 2.0, function pointers or callbacks accepting any input lifetime may need a
/// forwarding closure such as `|bytes, options| from_slice_multiple_with_options::<String>(bytes, options)`.
///
/// Example: two `Config` documents with a custom budget from bytes.
///
/// ```rust
/// use serde::Deserialize;
/// use serde_saphyr::DuplicateKeyPolicy;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Config {
///     name: String,
///     enabled: bool,
///     retries: i32,
/// }
///
/// let yaml = r#"
/// name: First
/// enabled: true
/// retries: 1
/// ---
/// name: Second
/// enabled: false
/// retries: 2
/// "#;
/// let bytes = yaml.as_bytes();
/// let options = serde_saphyr::options! {
///     budget: serde_saphyr::budget! {
///         max_anchors: 200,
///     },
///     duplicate_keys: DuplicateKeyPolicy::FirstWins,
/// };
/// let cfgs: Vec<Config> = serde_saphyr::from_slice_multiple_with_options(bytes, options).unwrap();
/// assert_eq!(cfgs.len(), 2);
/// assert!(!cfgs[1].enabled);
/// ```
#[cfg(feature = "deserialize")]
pub fn from_slice_multiple_with_options<'de, T>(
    bytes: &'de [u8],
    options: Options,
) -> Result<Vec<T>, Error>
where
    T: serde_core::Deserialize<'de>,
{
    from_bytes_multiple_with_options::<T, Vec<T>>(bytes, options)
}

/// Deserialize multiple YAML documents from a UTF-8 byte slice into a collection, supporting borrowed values.
/// Empty, untagged null-like, and `!!null` documents with a null spelling are skipped, as with
/// [`from_str_multiple`]. Application-tagged roots are deserialized, even with null payloads.
///
/// This is equivalent to [`from_str_multiple`], but validates that the bytes are UTF-8
/// before parsing. Invalid UTF-8 returns [`Error::InvalidUtf8Input`]. For UTF-16 streams,
/// use [`read`] or [`read_with_options`] instead.
///
/// Any `C: Default + Extend<T>` is supported. Documents extend the collection in input
/// order; the collection determines how ordering and duplicate values are handled.
/// Specify both types when using turbofish syntax, for example `::<String, Vec<_>>`.
/// Use [`from_slice_multiple`] to return a `Vec<T>` with a single type argument.
///
/// This function supports both owned types (like `String`) and borrowed types (like `&str`).
/// Borrowed values refer to the input byte slice and cannot outlive it.
/// Strings requiring escape processing, folding, or other transformations cannot be
/// borrowed as `&str`; see [`from_str_multiple`] for details.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize)]
/// struct Person<'a> {
///     name: &'a str,
/// }
///
/// let bytes = b"name: Alice\n---\nname: Bob\n".to_vec();
/// let people: Vec<Person<'_>> = serde_saphyr::from_bytes_multiple(&bytes)?;
/// assert_eq!(people[0].name, "Alice");
/// assert_eq!(people[1].name, "Bob");
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
#[cfg(feature = "deserialize")]
pub fn from_bytes_multiple<'de, T, C>(bytes: &'de [u8]) -> Result<C, Error>
where
    T: serde_core::Deserialize<'de>,
    C: Default + Extend<T>,
{
    from_bytes_multiple_with_options::<T, C>(bytes, Options::default())
}

/// Deserialize multiple YAML documents from UTF-8 bytes into a collection with configurable [`Options`],
/// supporting borrowed values.
/// [`Options::skip_null_documents`] works as in [`from_str_multiple_with_options`].
/// Application-tagged roots are deserialized, even with null payloads.
///
/// Like [`from_bytes_multiple`], this function supports owned values and values borrowing
/// from the input byte slice, collected into any `C: Default + Extend<T>`.
/// Borrowed values cannot outlive the input, and strings requiring
/// transformation cannot be borrowed as `&str`. Invalid UTF-8 returns [`Error::InvalidUtf8Input`].
/// Use [`from_slice_multiple_with_options`] to return a `Vec<T>` with a single type argument.
/// [`Options::budget_scope`] selects whole-input or per-document limits.
///
/// ```rust
/// use std::collections::VecDeque;
///
/// let bytes = b"first\n---\nsecond\n".to_vec();
/// let options = serde_saphyr::options! { with_snippet: false };
/// let values = serde_saphyr::from_bytes_multiple_with_options::<&str, VecDeque<_>>(&bytes, options)?;
/// assert_eq!(values, VecDeque::from(["first", "second"]));
/// # Ok::<(), serde_saphyr::Error>(())
/// ```
#[cfg(feature = "deserialize")]
pub fn from_bytes_multiple_with_options<'de, T, C>(
    bytes: &'de [u8],
    options: Options,
) -> Result<C, Error>
where
    T: serde_core::Deserialize<'de>,
    C: Default + Extend<T>,
{
    let s = validated_utf8(bytes, &options)?;
    from_str_multiple_with_options::<T, C>(s, options)
}

/// Deserialize a single YAML document from any `std::io::Read`.
///
/// Reader-based entry points accept BOM-marked UTF-8, UTF-16LE, and UTF-16BE. If no
/// recognized BOM is present, the input bytes are treated as UTF-8.
///
/// This method parses as it reads, without loading the entire input into memory first. Hence,
/// budget limits protect against large (potentially malicious) input.
///
/// Example
///
/// ```rust
/// use serde::{Deserialize, Serialize};
/// use std::collections::HashMap;
/// use serde_json::Value;
///
/// #[derive(Debug, PartialEq, Serialize, Deserialize)]
/// struct Point {
///     x: i32,
///     y: i32,
/// }
///
/// let yaml = "x: 3\ny: 4\n";
/// let reader = std::io::Cursor::new(yaml.as_bytes());
/// let p: Point = serde_saphyr::from_reader(reader).unwrap();
/// assert_eq!(p, Point { x: 3, y: 4 });
///
/// // It also works for dynamic values like serde_json::Value
/// let mut big = String::new();
/// let mut i = 0usize;
/// while big.len() < 64 * 1024 { big.push_str(&format!("k{0}: v{0}\n", i)); i += 1; }
/// let reader = std::io::Cursor::new(big.as_bytes().to_owned());
/// let _value: Value = serde_saphyr::from_reader(reader).unwrap();
/// ```
#[cfg(feature = "deserialize")]
pub fn from_reader<'a, R: std::io::Read + 'a, T: DeserializeOwned>(reader: R) -> Result<T, Error> {
    from_reader_with_options(reader, Options::default())
}

/// Deserialize a single YAML document from any `std::io::Read` with configurable `Options`.
///
/// This is the reader-based counterpart to [`from_str_with_options`]. It consumes a
/// byte-oriented reader and streams events into the deserializer. BOM-marked
/// UTF-8, UTF-16LE, and UTF-16BE inputs are transcoded to UTF-8 internally
/// before parsing. If no recognized BOM is present, the input bytes are
/// treated as UTF-8.
///
/// This method parses as it reads, without loading the entire input into memory first. Hence,
/// budget limits protect against large (potentially malicious) input.
///
/// Notes on limits and large inputs
/// - Parsing limits: Use [`Options::budget`] to constrain YAML complexity (events, nodes,
///   nesting depth, total scalar bytes, total comment bytes, number of documents, anchors,
///   aliases, etc.). These
///   limits are enforced during parsing and are enabled by default via `Options::default()`.
/// - Byte-level input cap: `Budget::max_reader_input_bytes` is enforced while reading.
///   The default budget sets this to 256 MiB. You can override it by customizing `Options::budget`.
///   When the cap is exceeded, deserialization fails early with a budget error.
///
/// Example: limit raw input bytes and customize options
/// ```rust
/// use std::io::{Read, Cursor};
/// use serde::Deserialize;
/// use serde_saphyr::{Budget, Options};
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Point { x: i32, y: i32 }
///
/// let yaml = "x: 3\ny: 4\n";
/// let reader = Cursor::new(yaml.as_bytes());
///
/// let opts = serde_saphyr::options! {
///     budget: serde_saphyr::budget! {
///         max_events: 10_000,
///         max_reader_input_bytes: Some(1024),
///     },
/// };
///
/// let p: Point = serde_saphyr::from_reader_with_options(reader, opts).unwrap();
/// assert_eq!(p, Point { x: 3, y: 4 });
/// ```
///
/// Error behavior
/// - If an empty document is provided (no content), a type-mismatch (eof) error is returned when
///   attempting to deserialize into non-null-like targets.
/// - If the reader contains multiple documents, an error is returned suggesting the
///   `read`/`read_with_options` iterator APIs.
/// - If `Options::budget` is set and a limit is exceeded, an error is returned early.
#[cfg(feature = "deserialize")]
pub fn from_reader_with_options<'a, R: std::io::Read + 'a, T: DeserializeOwned>(
    reader: R,
    options: Options,
) -> Result<T, Error> {
    super::with_deserializer::with_deserializer_from_reader_with_options(reader, options, |de| {
        T::deserialize(de)
    })
}

/// Create an iterator over YAML documents from any `std::io::Read` using default options.
///
/// This is a convenience wrapper around [`read_with_options`] that uses the
/// same defaults as [`Options::default`] **except** it disables the
/// `max_reader_input_bytes` budget to better support long-lived streams.
///
/// - It streams the reader without loading the whole input into memory.
/// - Each item produced by the returned iterator is one deserialized YAML document of type `T`.
/// - Empty, untagged null-like, and `!!null` documents with a null spelling are skipped.
///   Application-tagged roots are deserialized, even with null payloads.
///
/// Generic parameters
/// - `R`: the concrete reader type implementing [`std::io::Read`]. You almost never need to
///   write this explicitly; the compiler will infer it from the `reader` you pass. When using
///   turbofish, write `_` to let the compiler infer `R`.
/// - `T`: the type to deserialize each YAML document into. Must implement [`DeserializeOwned`].
///
/// Lifetimes
/// - `'a`: the lifetime of the returned iterator, tied to the lifetime of the provided `reader`.
///   The iterator cannot outlive the reader it was created from.
///
/// Limits and budget
/// - Uses the same limits as `Options::default()` (events, nodes, nesting depth, total scalar
///   bytes, total comment bytes) and the default alias-replay caps. The only change is that
///   `Budget::max_reader_input_bytes` is set to `None` so the streaming iterator can handle
///   arbitrarily long inputs. To customize these limits, call [`read_with_options`] and set
///   `Options::budget.max_reader_input_bytes` in the provided `Options`.
/// - Alias replay limits are also enforced with their default values to mitigate alias bombs.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Simple { id: usize }
///
/// let yaml = b"id: 1\n---\nid: 2\n";
/// let mut reader = std::io::Cursor::new(&yaml[..]);
///
/// // Type `T` is inferred from the collection target (Vec<Simple>).
/// let values: Vec<Simple> = serde_saphyr::read(&mut reader)
///     .map(|r| r.unwrap())
///     .collect();
/// assert_eq!(values.len(), 2);
/// assert_eq!(values[0].id, 1);
/// ```
///
/// Specifying only `T` with turbofish and letting `R` be inferred using `_`:
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Simple { id: usize }
///
/// let yaml = b"id: 10\n---\nid: 20\n";
/// let mut reader = std::io::Cursor::new(&yaml[..]);
///
/// // First turbofish parameter is R (reader type), `_` lets the compiler infer it.
/// let iter = serde_saphyr::read::<_, Simple>(&mut reader);
/// let ids: Vec<usize> = iter.map(|res| res.unwrap().id).collect();
/// assert_eq!(ids, vec![10, 20]);
/// ```
///
/// A malformed document yields `Err`. Calling `next()` again attempts to resume
/// at the next document boundary. After a syntax error, a later `Ok` can contain
/// a fragment of the malformed document. See [`read_with_options`] for examples
/// and the errors that end iteration.
///
/// *Note* Some content of the next document is read before the current parsed document is emitted.
/// Hence, while streaming is good for safely parsing large files with multiple documents without
/// loading it into RAM in advance, it does not emit each document exactly
/// after `---`  is encountered.
#[cfg(feature = "deserialize")]
pub fn read<'a, R, T>(reader: &'a mut R) -> impl Iterator<Item = Result<T, Error>> + 'a
where
    R: Read + 'a,
    T: DeserializeOwned + 'a,
{
    read_with_options(
        reader,
        crate::options! {
            budget: crate::budget! {
                max_reader_input_bytes: None,
            },
        },
    )
}

/// Create an iterator over YAML documents from any `std::io::Read`, with configurable options.
///
/// This is the multi-document counterpart to [`from_reader_with_options`]. It does not load
/// the entire input into memory. Instead, it streams the reader, deserializing one document
/// at a time into values of type `T`, yielding them through the returned iterator.
/// By default, empty and null documents are skipped, including interpolated nulls
/// with `DockerComposeWithNulls`. Set [`Options::skip_null_documents`] to `false`
/// to deserialize them as `T`.
/// Application-tagged roots are deserialized, even with null payloads.
/// Like [`from_reader_with_options`], BOM-marked UTF-8, UTF-16LE, and UTF-16BE
/// inputs are transcoded to UTF-8 internally before parsing. If no recognized
/// BOM is present, the input bytes are treated as UTF-8.
///
/// Generic parameters
/// - `R`: the concrete reader type that implements [`std::io::Read`]. You rarely need to spell
///   this out; it is almost always inferred from the `reader` value you pass in. When using
///   turbofish, you can write `_` for this parameter to let the compiler infer it.
/// - `T`: the type to deserialize each YAML document into. This must implement [`DeserializeOwned`].
///
/// Lifetimes
/// - `'a`: the lifetime of the returned iterator. It is tied to the lifetime of the provided
///   `reader` value because the iterator borrows internal state that references the reader.
///   In practice, this means the iterator cannot outlive the reader it was created from.
///
/// Limits and budget
/// - Structural limits apply to each document. To also enforce `Budget::max_documents`,
///   set [`Options::budget_scope`] to [`EnforcingPolicy::PerDocumentCounting`]. Otherwise
///   the iterator ignores the document count limit.
/// - The reader input-byte cap is enforced via `Budget::max_reader_input_bytes` (256 MiB by
///   default). Set this to `None` if the stream may legitimately run without a fixed byte cap.
/// - Alias replay limits from [`Options::alias_limits`] are also enforced to mitigate alias bombs.
///
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Simple { id: usize }
///
/// let yaml = b"id: 1\n---\nid: 2\n";
/// let mut reader = std::io::Cursor::new(&yaml[..]);
///
/// // Type `T` is inferred from the collection target (Vec<Simple>).
/// let values: Vec<Simple> = serde_saphyr::read(&mut reader)
///     .map(|r| r.unwrap())
///     .collect();
/// assert_eq!(values.len(), 2);
/// assert_eq!(values[0].id, 1);
/// ```
///
/// Specifying only `T` with turbofish and letting `R` be inferred using `_`:
/// ```rust
/// use serde::Deserialize;
///
/// #[derive(Debug, Deserialize, PartialEq)]
/// struct Simple { id: usize }
///
/// let yaml = b"id: 10\n---\nid: 20\n";
/// let mut reader = std::io::Cursor::new(&yaml[..]);
///
/// // First turbofish parameter is R (reader type) which we let the compiler infer via `_`.
/// let iter = serde_saphyr::read_with_options::<_, Simple>(&mut reader, serde_saphyr::Options::default());
/// let ids: Vec<usize> = iter.map(|res| res.unwrap().id).collect();
/// assert_eq!(ids, vec![10, 20]);
/// ```
///
/// # Error recovery
///
/// Call [`Options::validate`] to check the configuration before constructing the
/// iterator. Otherwise the first call to `next()` reports any configuration error.
///
/// After a syntax or deserialization error, calling `next()` again attempts to
/// resume at the next recognizable document boundary. This also applies to
/// errors at the root, such as a rejected tag or an unresolved `!include`.
/// An indented `---` inside a block scalar remains part of its text. Subsequent
/// errors retain their original source positions.
///
/// A root `!include` must contain a single document. If it contains a second
/// document, the iterator yields [`Error::MultipleDocuments`] and discards
/// the included value. Recovery resumes in the outer stream.
///
/// Invalid options, input I/O or decoding failures, and any budget breach end
/// iteration. This includes per-document limits such as `Budget::max_nodes`.
///
/// ```rust
/// let mut input = br#"one
/// ---
/// "\q"
/// ---
/// "\z"
/// ---
/// four
/// "#.as_slice();
/// let mut docs = serde_saphyr::read_with_options::<_, String>(&mut input, Default::default());
/// assert_eq!(docs.next().unwrap().unwrap(), "one");
/// assert!(docs.next().unwrap().is_err());
/// assert!(docs.next().unwrap().is_err());
/// assert_eq!(docs.next().unwrap().unwrap(), "four");
/// assert!(docs.next().is_none());
/// ```
///
/// **Recovery is best effort.** A line starting with `---` in a malformed
/// quoted scalar can look like a document boundary. A later `Ok` can therefore
/// contain a fragment of the failed document. If fragments are unacceptable,
/// stop at the first error, for example with `collect::<Result<Vec<_>, _>>()`.
///
/// ```rust
/// let mut input = b"\"abc\n---\ndef\"\n---\nok\n".as_slice();
/// let mut docs = serde_saphyr::read_with_options::<_, String>(&mut input, Default::default());
/// assert!(docs.next().unwrap().is_err());
/// assert_eq!(docs.next().unwrap().unwrap(), "def\""); // Recovered fragment
/// assert_eq!(docs.next().unwrap().unwrap(), "ok");
/// assert!(docs.next().is_none());
/// ```
#[cfg(feature = "deserialize")]
pub fn read_with_options<'a, R, T>(
    reader: &'a mut R, // iterator must not outlive this borrow
    options: Options,
) -> impl Iterator<Item = Result<T, Error>> + 'a
where
    R: Read + 'a,
    T: DeserializeOwned + 'a,
{
    let cfg = crate::de::Cfg::from_options(&options);
    let scope = options.budget_scope.for_reader_iterator();
    let reader = DecodedReader::new(Box::new(reader));
    let mut src = LiveEvents::from_decoded_reader(Box::new(reader), options, scope);
    src.enable_reader_recovery();

    std::iter::from_fn(move || next_document(&mut src, cfg).transpose())
}

/// Return the next retained value, or `None` at the end of the stream.
/// Defer recovery until the caller requests another document.
#[cfg(feature = "deserialize")]
fn next_document<'de, T>(src: &mut LiveEvents<'de>, cfg: crate::de::Cfg) -> Result<Option<T>, Error>
where
    T: serde_core::Deserialize<'de>,
{
    while src.next_stream_document()? {
        match deserialize_stream_document(src, cfg, |de| T::deserialize(de), |e, _| e) {
            Ok(None) => continue,
            Ok(value) => return Ok(value),
            Err(error) => {
                src.abandon_stream_document(&error);
                return Err(error);
            }
        }
    }
    Ok(None)
}
