use super::api::{ReaderSnippetContext, StrSnippetContext, validated_utf8};
use super::deserializer::with_root_redaction_unless_null;
use super::with_deserializer::{enforce_single_document_and_finish, run_with_document_scope};
use crate::budget::EnforcingPolicy;
use crate::de::{Error, Events, Options};
#[cfg(feature = "garde")]
use crate::de_error::collect_garde_issues;
#[cfg(feature = "validator")]
use crate::de_error::collect_validator_issues;
use crate::de_error::redact_issue;
use crate::live_events::LiveEvents;
use crate::path_map::PathMap;
use serde_core::de::DeserializeOwned;
use std::io::Read;

#[cfg(feature = "garde")]
use garde::Validate;
#[cfg(feature = "validator")]
use validator::Validate as ValidatorValidate;

use crate::de_error::ValidationSource;

#[cfg(any(feature = "garde", feature = "validator"))]
fn synthesized_null_error_should_be_eof(error: &Error) -> bool {
    !error.is_validation_error()
}

#[cfg(feature = "garde")]
fn garde_validation_error(report: &garde::Report, locations: PathMap) -> Error {
    Error::validation_error(
        ValidationSource::Garde,
        collect_garde_issues(report)
            .into_iter()
            .map(redact_issue)
            .collect(),
        locations,
    )
}

#[cfg(feature = "validator")]
fn validator_validation_error(errors: &validator::ValidationErrors, locations: PathMap) -> Error {
    Error::validation_error(
        ValidationSource::Validator,
        collect_validator_issues(errors)
            .into_iter()
            .map(redact_issue)
            .collect(),
        locations,
    )
}

/// Parse `input` with `options`, then return the value if `validate` succeeds.
/// The validation `source` determines how enum fields are addressed.
fn from_str_with_options_validated<T, F>(
    input: &str,
    options: Options,
    source: ValidationSource,
    validate: F,
) -> Result<T, Error>
where
    T: DeserializeOwned,
    F: FnOnce(&T, PathMap) -> Result<(), Error>,
{
    options.validate()?;
    let mut snippet_ctx = StrSnippetContext::new(input, options.with_snippet, options.crop_radius);
    let cfg = crate::de::Cfg::from_options(&options);
    let mut src = LiveEvents::from_str(input, options);
    let mut wrap_err = |e, src: &LiveEvents<'_>| snippet_ctx.attach_snippet(e, src);

    let value = run_with_document_scope(
        &mut src,
        |src| {
            let (value, locations) =
                crate::de::with_root_redaction(crate::de::YamlDeserializer::new(src, cfg), |de| {
                    de.deserialize_for_validation::<T>(source)
                })?;
            validate(&value, locations)?;
            Ok(value)
        },
        &mut wrap_err,
        synthesized_null_error_should_be_eof,
    )?;

    enforce_single_document_and_finish(
        &mut src,
        "use from_str_multiple or from_str_multiple_with_options",
        wrap_err,
    )?;

    Ok(value)
}

/// Deserialize a single YAML document from a YAML string and validate it with `garde`.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "garde")]
pub fn from_str_valid<T>(input: &str) -> Result<T, Error>
where
    T: DeserializeOwned + garde::Validate,
    <T as garde::Validate>::Context: Default,
{
    from_str_with_options_valid(input, Options::default())
}

/// Deserialize a single YAML document with configurable [`Options`] and validate it with `garde`.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "garde")]
pub fn from_str_with_options_valid<T>(input: &str, options: Options) -> Result<T, Error>
where
    T: DeserializeOwned + garde::Validate,
    <T as garde::Validate>::Context: Default,
{
    from_str_with_options_validated::<T, _>(
        input,
        options,
        ValidationSource::Garde,
        |value, locs| {
            Validate::validate(value).map_err(|report| garde_validation_error(&report, locs))
        },
    )
}

/// Deserialize a single YAML document with configurable [`Options`] and validate it with
/// `garde` using the context associated with `T`'s [`garde::Validate`] implementation.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "garde")]
pub fn from_str_with_options_context_valid<T>(
    input: &str,
    options: Options,
    context: &<T as garde::Validate>::Context,
) -> Result<T, Error>
where
    T: DeserializeOwned + garde::Validate,
{
    from_str_with_options_validated::<T, _>(
        input,
        options,
        ValidationSource::Garde,
        |value, locs| {
            Validate::validate_with(value, context)
                .map_err(|report| garde_validation_error(&report, locs))
        },
    )
}

/// Deserialize multiple YAML documents from a YAML string and validate each with `garde`.
/// Null-document handling follows [`from_multiple_with_options_valid`].
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "garde")]
pub fn from_multiple_valid<T: DeserializeOwned + garde::Validate>(
    input: &str,
) -> Result<Vec<T>, Error>
where
    <T as garde::Validate>::Context: Default,
{
    from_multiple_with_options_valid(input, Options::default())
}

/// Return the non-null documents or the collected validation errors.
///
/// - `input` contains a YAML document stream.
/// - `options` specifies parsing, interpolation, and resource-limit policies.
/// - `source` selects the enum path convention and names the backend in aggregated errors.
/// - `validate` checks each value using its recorded source paths.
fn from_multiple_with_options_validated<T, F>(
    input: &str,
    options: Options,
    source: ValidationSource,
    validate: F,
) -> Result<Vec<T>, Error>
where
    T: DeserializeOwned,
    F: Fn(&T, PathMap) -> Result<(), Error>,
{
    options.validate()?;
    let mut snippet_ctx = StrSnippetContext::new(input, options.with_snippet, options.crop_radius);
    let cfg = crate::de::Cfg::from_options(&options);
    let mut src = LiveEvents::from_str_with_scope(input, options.budget_scope, options);
    let mut values = Vec::new();
    let mut validation_errors: Vec<Error> = Vec::new();
    let mut wrap_err = |e, src: &LiveEvents<'_>| snippet_ctx.attach_snippet(e, src);

    loop {
        let peeked = match src.peek() {
            Ok(peeked) => peeked,
            Err(e) => return Err(wrap_err(e, &src)),
        };

        match peeked {
            Some(_) => {
                let value_res: Result<Option<T>, Error> = run_with_document_scope(
                    &mut src,
                    |src| {
                        let Some((value, locations)) = with_root_redaction_unless_null(
                            crate::de::YamlDeserializer::new(src, cfg),
                            |de| de.deserialize_for_validation::<T>(source),
                        )?
                        else {
                            return Ok(None);
                        };
                        validate(&value, locations)?;
                        Ok(Some(value))
                    },
                    |e, _| e,
                    |_| false,
                );
                let value = match value_res {
                    Ok(Some(v)) => v,
                    Ok(None) => continue,
                    Err(e) if e.is_validation_error() => {
                        validation_errors.push(wrap_err(e, &src));
                        continue;
                    }
                    Err(e) => {
                        return Err(wrap_err(e, &src));
                    }
                };

                values.push(value);
            }
            None => break,
        }
    }

    if let Err(e) = src.finish() {
        return Err(wrap_err(e, &src));
    }

    if validation_errors.is_empty() {
        Ok(values)
    } else {
        Err(Error::validation_errors(source, validation_errors))
    }
}

/// Deserialize multiple YAML documents with configurable [`Options`] and validate each with `garde`.
///
/// Empty documents, untagged plain nulls, and `!!null` documents with a null spelling are skipped.
/// `PropertySyntax::DockerComposeWithNulls` also skips interpolated nulls. Application-tagged
/// roots, such as `!Variant null`, are deserialized and validated.
///
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "garde")]
pub fn from_multiple_with_options_valid<T>(input: &str, options: Options) -> Result<Vec<T>, Error>
where
    T: DeserializeOwned + garde::Validate,
    <T as garde::Validate>::Context: Default,
{
    from_multiple_with_options_validated(input, options, ValidationSource::Garde, |value, locs| {
        Validate::validate(value).map_err(|report| garde_validation_error(&report, locs))
    })
}

/// Deserialize a single YAML document from bytes and validate it with `garde`.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "garde")]
pub fn from_slice_valid<T: DeserializeOwned + garde::Validate>(bytes: &[u8]) -> Result<T, Error>
where
    <T as garde::Validate>::Context: Default,
{
    from_slice_with_options_valid(bytes, Options::default())
}

/// Deserialize a single YAML document from bytes and validate it with `garde`.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "garde")]
pub fn from_slice_with_options_valid<T: DeserializeOwned + garde::Validate>(
    bytes: &[u8],
    options: Options,
) -> Result<T, Error>
where
    <T as garde::Validate>::Context: Default,
{
    let s = validated_utf8(bytes, &options)?;
    from_str_with_options_valid(s, options)
}

/// Deserialize multiple YAML documents from bytes with options and validate each with `garde`.
/// Null-document handling follows [`from_multiple_with_options_valid`].
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "garde")]
pub fn from_slice_multiple_with_options_valid<T>(
    bytes: &[u8],
    options: Options,
) -> Result<Vec<T>, Error>
where
    T: DeserializeOwned + garde::Validate,
    <T as garde::Validate>::Context: Default,
{
    let s = validated_utf8(bytes, &options)?;
    from_multiple_with_options_valid(s, options)
}

/// Deserialize a single YAML document from a reader and validate it with `garde`.
/// Snippets are attached on a best-effort basis for streamed root input, are available for
/// included text sources, and may be unavailable for included reader sources.
#[cfg(feature = "garde")]
pub fn from_reader_valid<R: std::io::Read, T>(reader: R) -> Result<T, Error>
where
    T: DeserializeOwned + garde::Validate,
    <T as garde::Validate>::Context: Default,
{
    from_reader_with_options_valid(reader, Options::default())
}

/// Parse `reader` with `options` and return the value if `validate` succeeds.
/// Use `source` for enum paths and `multiple_documents_hint` if more input follows.
fn from_reader_with_options_validated<R, T, F>(
    reader: R,
    options: Options,
    source: ValidationSource,
    validate: F,
    multiple_documents_hint: &'static str,
) -> Result<T, Error>
where
    R: Read,
    T: DeserializeOwned,
    F: FnOnce(&T, PathMap) -> Result<(), Error>,
{
    options.validate()?;
    let cfg = crate::de::Cfg::from_options(&options);
    let (mut src, snippet_ctx) =
        ReaderSnippetContext::from_reader(reader, options, EnforcingPolicy::AllContent);

    let wrap_err = |e, src: &LiveEvents<'_>| snippet_ctx.attach_snippet(e, src);

    let value = run_with_document_scope(
        &mut src,
        |src| {
            let (value, locations) =
                crate::de::with_root_redaction(crate::de::YamlDeserializer::new(src, cfg), |de| {
                    de.deserialize_for_validation::<T>(source)
                })?;
            validate(&value, locations)?;
            Ok(value)
        },
        wrap_err,
        synthesized_null_error_should_be_eof,
    )?;

    enforce_single_document_and_finish(&mut src, multiple_documents_hint, wrap_err)?;
    Ok(value)
}

/// Deserialize a single YAML document from a reader with options and validate it with `garde`.
/// Snippets are attached on a best-effort basis for streamed root input, are available for
/// included text sources, and may be unavailable for included reader sources.
#[cfg(feature = "garde")]
pub fn from_reader_with_options_valid<R: std::io::Read, T>(
    reader: R,
    options: Options,
) -> Result<T, Error>
where
    T: DeserializeOwned + garde::Validate,
    <T as garde::Validate>::Context: Default,
{
    from_reader_with_options_validated(
        reader,
        options,
        ValidationSource::Garde,
        |value, locs| {
            Validate::validate(value).map_err(|report| garde_validation_error(&report, locs))
        },
        "use read_valid or read_with_options_valid to obtain the iterator",
    )
}

/// Create an iterator over validated YAML documents from a reader.
/// Null handling and error recovery follow [`read_with_options_valid`].
/// After a syntax error, a later `Ok` can contain a fragment of the failed document.
/// Root streamed input gets snippets on a best-effort basis; included text sources retain full
/// snippets, while included reader sources may not have snippet text available.
#[cfg(feature = "garde")]
pub fn read_valid<'a, R, T>(reader: &'a mut R) -> impl Iterator<Item = Result<T, Error>> + 'a
where
    R: Read + 'a,
    T: DeserializeOwned + garde::Validate + 'a,
    <T as garde::Validate>::Context: Default,
{
    read_with_options_valid(reader, Options::default())
}

/// Return an iterator that skips null documents and validates each remaining value.
///
/// - `reader` is borrowed for the lifetime of the iterator.
/// - `options` specifies parsing, interpolation, and resource-limit policies.
/// - `source` selects the validation backend's enum path convention.
/// - `validate` checks each value using its recorded source paths.
fn read_with_options_validated<'a, R, T, F>(
    reader: &'a mut R,
    options: Options,
    source: ValidationSource,
    validate: F,
) -> impl Iterator<Item = Result<T, Error>> + 'a
where
    R: Read + 'a,
    T: DeserializeOwned + 'a,
    F: Fn(&T, PathMap) -> Result<(), Error> + 'a,
{
    struct ReadValidatedIter<'a, R, T, F> {
        snippet_ctx: ReaderSnippetContext<&'a mut R>,
        src: LiveEvents<'a>, // borrows from `reader`
        cfg: crate::de::Cfg,
        source: ValidationSource,
        validate: F,
        _marker: std::marker::PhantomData<T>,
    }

    impl<'a, R, T, F> Iterator for ReadValidatedIter<'a, R, T, F>
    where
        R: Read + 'a,
        T: DeserializeOwned + 'a,
        F: Fn(&T, PathMap) -> Result<(), Error> + 'a,
    {
        type Item = Result<T, Error>;

        fn next(&mut self) -> Option<Self::Item> {
            loop {
                match self.src.next_stream_document() {
                    Ok(true) => {}
                    Ok(false) => return None,
                    Err(e) => return Some(Err(self.snippet_ctx.attach_snippet(e, &self.src))),
                }
                let value = run_with_document_scope(
                    &mut self.src,
                    |src| {
                        let value = with_root_redaction_unless_null(
                            crate::de::YamlDeserializer::new(src, self.cfg),
                            |de| de.deserialize_for_validation::<T>(self.source),
                        )?;
                        src.finish_root_include()?;
                        let Some((value, locations)) = value else {
                            return Ok(None);
                        };
                        (self.validate)(&value, locations)?;
                        Ok(Some(value))
                    },
                    |e, src| self.snippet_ctx.attach_snippet(e, src),
                    |_| false,
                );
                match value {
                    Ok(Some(value)) => return Some(Ok(value)),
                    Ok(None) => continue,
                    Err(error) => {
                        // Validation runs after the complete value has been read.
                        if !error.without_snippet().is_validation_error() {
                            self.src.abandon_stream_document(&error);
                        }
                        return Some(Err(error));
                    }
                }
            }
        }
    }

    let cfg = crate::de::Cfg::from_options(&options);
    let scope = options.budget_scope.for_reader_iterator();
    let (src, snippet_ctx) = ReaderSnippetContext::from_reader(reader, options, scope);

    ReadValidatedIter::<R, T, F> {
        snippet_ctx,
        src,
        cfg,
        source,
        validate,
        _marker: std::marker::PhantomData,
    }
}

/// Create an iterator over validated YAML documents from a reader with configurable options.
///
/// Empty documents, untagged plain nulls, and `!!null` documents with a null spelling are skipped.
/// `PropertySyntax::DockerComposeWithNulls` also skips interpolated nulls. Application-tagged
/// roots, such as `!Variant null`, are deserialized and validated.
///
/// Error recovery follows [`crate::read_with_options`]. After a syntax error,
/// even a fragment of the failed document can pass validation and yield `Ok`.
/// A validation error yields one `Err` and allows iteration to continue.
///
/// Root streamed input gets snippets on a best-effort basis; included text sources retain full
/// snippets, while included reader sources may not have snippet text available.
#[cfg(feature = "garde")]
pub fn read_with_options_valid<'a, R, T>(
    reader: &'a mut R,
    options: Options,
) -> impl Iterator<Item = Result<T, Error>> + 'a
where
    R: Read + 'a,
    T: DeserializeOwned + garde::Validate + 'a,
    <T as garde::Validate>::Context: Default,
{
    read_with_options_validated(reader, options, ValidationSource::Garde, |value, locs| {
        Validate::validate(value).map_err(|report| garde_validation_error(&report, locs))
    })
}

/// Deserialize a single YAML document from a YAML string and validate it with `validator`.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "validator")]
pub fn from_str_validate<T>(input: &str) -> Result<T, Error>
where
    T: DeserializeOwned + ValidatorValidate,
{
    from_str_with_options_validate(input, Options::default())
}

/// Deserialize a single YAML document with configurable [`Options`] and validate it with `validator`.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "validator")]
pub fn from_str_with_options_validate<T>(input: &str, options: Options) -> Result<T, Error>
where
    T: DeserializeOwned + ValidatorValidate,
{
    from_str_with_options_validated::<T, _>(
        input,
        options,
        ValidationSource::Validator,
        |value, locs| {
            ValidatorValidate::validate(value)
                .map_err(|errors| validator_validation_error(&errors, locs))
        },
    )
}

/// Deserialize multiple YAML documents from a YAML string and validate each with `validator`.
/// Null-document handling follows [`from_multiple_with_options_validate`].
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "validator")]
pub fn from_multiple_validate<T: DeserializeOwned + ValidatorValidate>(
    input: &str,
) -> Result<Vec<T>, Error> {
    from_multiple_with_options_validate(input, Options::default())
}

/// Deserialize multiple YAML documents with configurable [`Options`] and validate each with `validator`.
///
/// Empty documents, untagged plain nulls, and `!!null` documents with a null spelling are skipped.
/// `PropertySyntax::DockerComposeWithNulls` also skips interpolated nulls. Application-tagged
/// roots, such as `!Variant null`, are deserialized and validated.
///
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "validator")]
pub fn from_multiple_with_options_validate<T>(
    input: &str,
    options: Options,
) -> Result<Vec<T>, Error>
where
    T: DeserializeOwned + ValidatorValidate,
{
    from_multiple_with_options_validated(
        input,
        options,
        ValidationSource::Validator,
        |value, locs| {
            ValidatorValidate::validate(value)
                .map_err(|errors| validator_validation_error(&errors, locs))
        },
    )
}

/// Deserialize a single YAML document from bytes and validate it with `validator`.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "validator")]
pub fn from_slice_validate<T: DeserializeOwned + ValidatorValidate>(
    bytes: &[u8],
) -> Result<T, Error> {
    from_slice_with_options_validate(bytes, Options::default())
}

/// Deserialize a single YAML document from bytes and validate it with `validator`.
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "validator")]
pub fn from_slice_with_options_validate<T: DeserializeOwned + ValidatorValidate>(
    bytes: &[u8],
    options: Options,
) -> Result<T, Error> {
    let s = validated_utf8(bytes, &options)?;
    from_str_with_options_validate(s, options)
}

/// Deserialize multiple YAML documents from bytes with options and validate each with `validator`.
/// Null-document handling follows [`from_multiple_with_options_validate`].
/// The error message will contain a snippet with exact location information, and if the
/// invalid value comes from anchor, serde-saphyr will also tell where it is defined.
#[cfg(feature = "validator")]
pub fn from_slice_multiple_with_options_validate<T>(
    bytes: &[u8],
    options: Options,
) -> Result<Vec<T>, Error>
where
    T: DeserializeOwned + ValidatorValidate,
{
    let s = validated_utf8(bytes, &options)?;
    from_multiple_with_options_validate(s, options)
}

/// Deserialize a single YAML document from a reader and validate it with `validator`.
/// Snippets are attached on a best-effort basis for streamed root input, are available for
/// included text sources, and may be unavailable for included reader sources.
#[cfg(feature = "validator")]
pub fn from_reader_validate<R: std::io::Read, T>(reader: R) -> Result<T, Error>
where
    T: DeserializeOwned + ValidatorValidate,
{
    from_reader_with_options_validate(reader, Options::default())
}

/// Deserialize a single YAML document from a reader with options and validate it with `validator`.
/// Snippets are attached on a best-effort basis for streamed root input, are available for
/// included text sources, and may be unavailable for included reader sources.
#[cfg(feature = "validator")]
pub fn from_reader_with_options_validate<R: std::io::Read, T>(
    reader: R,
    options: Options,
) -> Result<T, Error>
where
    T: DeserializeOwned + ValidatorValidate,
{
    from_reader_with_options_validated(
        reader,
        options,
        ValidationSource::Validator,
        |value, locs| {
            ValidatorValidate::validate(value)
                .map_err(|errors| validator_validation_error(&errors, locs))
        },
        "use read_validate or read_with_options_validate to obtain the iterator",
    )
}

/// Create an iterator over validated YAML documents from a reader.
/// Null handling and error recovery follow [`read_with_options_validate`].
/// After a syntax error, a later `Ok` can contain a fragment of the failed document.
/// Root streamed input gets snippets on a best-effort basis; included text sources retain full
/// snippets, while included reader sources may not have snippet text available.
#[cfg(feature = "validator")]
pub fn read_validate<'a, R, T>(reader: &'a mut R) -> impl Iterator<Item = Result<T, Error>> + 'a
where
    R: Read + 'a,
    T: DeserializeOwned + ValidatorValidate + 'a,
{
    read_with_options_validate(reader, Options::default())
}

/// Create an iterator over validated YAML documents from a reader with configurable options.
///
/// Empty documents, untagged plain nulls, and `!!null` documents with a null spelling are skipped.
/// `PropertySyntax::DockerComposeWithNulls` also skips interpolated nulls. Application-tagged
/// roots, such as `!Variant null`, are deserialized and validated.
///
/// Error recovery follows [`crate::read_with_options`]. After a syntax error,
/// even a fragment of the failed document can pass validation and yield `Ok`.
/// A validation error yields one `Err` and allows iteration to continue.
///
/// Root streamed input gets snippets on a best-effort basis; included text sources retain full
/// snippets, while included reader sources may not have snippet text available.
#[cfg(feature = "validator")]
pub fn read_with_options_validate<'a, R, T>(
    reader: &'a mut R,
    options: Options,
) -> impl Iterator<Item = Result<T, Error>> + 'a
where
    R: Read + 'a,
    T: DeserializeOwned + ValidatorValidate + 'a,
{
    read_with_options_validated(
        reader,
        options,
        ValidationSource::Validator,
        |value, locs| {
            ValidatorValidate::validate(value)
                .map_err(|errors| validator_validation_error(&errors, locs))
        },
    )
}
