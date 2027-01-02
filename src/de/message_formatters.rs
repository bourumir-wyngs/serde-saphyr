use crate::budget::BudgetBreach;
use crate::de_error::{Error, MessageFormatter, UserMessageFormatter, render_message_text};
use crate::localizer::{ExternalMessage, Localizer};
use crate::wrappers::{BINARY_AS_TEXT, EXPECTED_BINARY};

use std::borrow::Cow;
use std::fmt;

#[cfg(any(feature = "garde", feature = "validator"))]
use crate::{
    Location, de_error::ValidationIssue, localizer::ExternalMessageSource, path_map::PathMap,
};

/// Default developer-oriented message formatter.
///
/// This formatter at places produces recommendations on how to adjust settings and API
/// calls for the parsing to work, so normally should not be user-facing. Use `UserMessageFormatter`
/// for user-facing content, or implement custom `MessageFormatter` for full control over output.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultMessageFormatter;

/// Alias for the default developer-oriented formatter.
pub type DeveloperMessageFormatter = DefaultMessageFormatter;

fn display_mapping_key(key: &str) -> &str {
    if key.is_empty() { "''" } else { key }
}

// Both counters advance by one and stop on the first excess. Recover the
// configured limit without adding fields to the public breach variants.
fn count_limit(count: usize) -> usize {
    count.saturating_sub(1)
}

#[cfg(any(feature = "garde", feature = "validator"))]
fn format_validation_issue_lines(
    l10n: &dyn Localizer,
    source: &ExternalMessageSource,
    issues: &[ValidationIssue],
    locations: &PathMap,
) -> Vec<String> {
    let mut lines = Vec::with_capacity(issues.len());
    for issue in issues {
        let entry = issue.display_entry_overridden(l10n, (*source).clone());
        let path_key = &issue.path;
        let (locs, resolved_path) = locations.resolve_for_display(path_key, l10n);

        let loc = if locs.reference_location == Location::UNKNOWN {
            locs.defined_location
        } else {
            locs.reference_location
        };

        lines.push(l10n.validation_issue_line(
            &resolved_path,
            &entry,
            (loc != Location::UNKNOWN).then_some(loc),
        ));
    }
    lines
}

#[cfg(any(feature = "garde", feature = "validator"))]
fn default_validation_issue_lines(l10n: &dyn Localizer, err: &Error) -> Option<Vec<String>> {
    let Error::ValidationError {
        source,
        issues,
        locations,
    } = err
    else {
        return None;
    };
    Some(format_validation_issue_lines(
        l10n,
        &source.external_message_source(),
        issues,
        locations,
    ))
}

fn default_format_message<'a>(formatter: &dyn MessageFormatter, err: &'a Error) -> Cow<'a, str> {
    match err {
        Error::WithSnippet { error, .. } => default_format_message(formatter, error),
        Error::ExternalMessage {
            source,
            msg,
            code,
            params,
            ..
        } => {
            let l10n = formatter.localizer();
            l10n.override_external_message(ExternalMessage {
                source: source.as_ref().clone(),
                original: msg.as_str(),
                code: code.as_deref(),
                params,
            })
            .unwrap_or(Cow::Borrowed(msg.as_str()))
        }
        Error::Message { msg, .. }
        | Error::InvalidOptions { msg, .. }
        | Error::HookError { msg, .. }
        | Error::SerdeVariantId { msg, .. } => Cow::Borrowed(msg.as_str()),
        Error::UnresolvedProperty { name, .. } => Cow::Owned(format!("missing property `{name}`")),
        Error::InvalidPropertyName { name, .. } => Cow::Owned(format!("Invalid name: '{name}'")),
        Error::PropertyRequiredButUnset { name, message, .. } if message.is_empty() => {
            Cow::Owned(format!("missing property `{name}`"))
        }
        Error::PropertyRequiredButUnset { name, message, .. } => {
            Cow::Owned(format!("missing property `{name}`: {message}"))
        }
        Error::PropertyRequiredButEmpty { name, message, .. } if message.is_empty() => {
            Cow::Owned(format!("empty property `{name}`"))
        }
        Error::PropertyRequiredButEmpty { name, message, .. } => {
            Cow::Owned(format!("empty property `{name}`: {message}"))
        }
        Error::Budget {
            breach: BudgetBreach::PropertyExpansionDepth { depth, max_depth },
            ..
        } => Cow::Owned(format!(
            "property expansion nesting depth {depth} exceeds limit {max_depth}"
        )),
        Error::Budget {
            breach: BudgetBreach::PropertyInterpolationWork { work, max_work },
            ..
        } => Cow::Owned(format!(
            "property interpolation work {work} exceeds limit {max_work}"
        )),
        Error::Eof { .. } => Cow::Borrowed("unexpected end of input"),
        Error::MultipleDocuments { hint, .. } => {
            Cow::Owned(format!("multiple YAML documents detected; {hint}"))
        }
        Error::Unexpected { expected, .. } => Cow::Owned(format!("expected {expected}")),
        Error::MergeValueNotMapOrSeqOfMaps { .. } => {
            Cow::Borrowed("YAML merge value must be mapping or sequence of mappings")
        }
        Error::MergeKeyNotAllowed { .. } => {
            Cow::Borrowed("YAML merge keys are not allowed by configured policy")
        }
        Error::TagNotAllowed { tag, .. } => formatter.localizer().tag_not_allowed(tag),
        Error::UnsupportedTag { tag, .. } => Cow::Owned(format!("unsupported tag `{tag}`")),
        Error::RoboticsTagDisabled { tag, .. } => {
            let required = if cfg!(feature = "robotics") {
                "`angle_conversions: true`"
            } else {
                "the `robotics` Cargo feature and `angle_conversions: true`"
            };
            Cow::Owned(format!("tag `{tag}` requires {required}"))
        }
        Error::TaggedStructFieldName { tag, .. } => Cow::Owned(format!(
            "tag `{tag}` on a struct field name is not allowed by configured policy"
        )),
        Error::InvalidBinaryBase64 { .. } => Cow::Borrowed("invalid !!binary base64"),
        Error::InvalidUtf8Input => Cow::Borrowed("input is not valid UTF-8"),
        Error::BinaryNotUtf8 { .. } => Cow::Borrowed(
            "The decoded !!binary data is not valid UTF-8. \
             For Binary<T> in an enum or flattened field, set \
             `preserve_binary_in_enums_and_flatten: true`. \
             To keep the base64 text instead, set `ignore_binary_tag_for_string: true`.",
        ),
        Error::TaggedScalarCannotDeserializeIntoString { .. } => {
            Cow::Borrowed("cannot deserialize tagged scalar into string")
        }
        Error::UnexpectedSequenceEnd { .. } => Cow::Borrowed("unexpected sequence end"),
        Error::UnexpectedMappingEnd { .. } => Cow::Borrowed("unexpected mapping end"),
        Error::InvalidBooleanStrict { .. } => {
            Cow::Borrowed("invalid boolean (strict mode expects true/false)")
        }
        Error::InvalidCharNull { .. } => {
            Cow::Borrowed("invalid char: cannot deserialize null; use Option<char>")
        }
        Error::InvalidCharNotSingleScalar { .. } => {
            Cow::Borrowed("invalid char: expected a single Unicode scalar value")
        }
        Error::NullIntoString { .. } => {
            Cow::Borrowed("cannot deserialize null into string; use Option<String>")
        }
        Error::BytesNotSupportedMissingBinaryTag { .. } => {
            Cow::Borrowed("bytes not supported (missing !!binary tag)")
        }
        Error::UnexpectedValueForUnit { .. } => Cow::Borrowed("unexpected value for unit"),
        Error::ExpectedEmptyMappingForUnitStruct { .. } => {
            Cow::Borrowed("expected empty mapping for unit struct")
        }
        Error::UnexpectedContainerEndWhileSkippingNode { .. } => {
            Cow::Borrowed("unexpected container end while skipping node")
        }
        Error::InternalSeedReusedForMapKey { .. } => {
            Cow::Borrowed("internal error: seed reused for map key")
        }
        Error::ValueRequestedBeforeKey { .. } => Cow::Borrowed("value requested before key"),
        Error::ExpectedStringKeyForExternallyTaggedEnum { .. } => {
            Cow::Borrowed("expected string key for externally tagged enum")
        }
        Error::ExternallyTaggedEnumExpectedScalarOrMapping { .. } => {
            Cow::Borrowed("externally tagged enum expected scalar or mapping")
        }
        Error::UnexpectedValueForUnitEnumVariant { .. } => {
            Cow::Borrowed("unexpected value for unit enum variant")
        }
        Error::AliasReplayCounterOverflow { .. } => Cow::Borrowed("alias replay counter overflow"),
        Error::AliasReplayLimitExceeded {
            total_replayed_events,
            max_total_replayed_events,
            ..
        } => Cow::Owned(format!(
            "alias replay limit exceeded: total_replayed_events={total_replayed_events} > {max_total_replayed_events}"
        )),
        Error::AliasExpansionLimitExceeded {
            anchor_id,
            expansions,
            max_expansions_per_anchor,
            ..
        } => Cow::Owned(format!(
            "alias expansion limit exceeded for anchor id {anchor_id}: {expansions} > {max_expansions_per_anchor}"
        )),
        Error::AliasReplayStackDepthExceeded {
            depth, max_depth, ..
        } => Cow::Owned(format!(
            "alias replay stack depth exceeded: depth={depth} > {max_depth}"
        )),
        Error::FoldedBlockScalarMustIndentContent { .. } => {
            Cow::Borrowed("folded block scalars must indent their content")
        }
        Error::InternalDepthUnderflow { .. } => Cow::Borrowed("internal depth underflow"),
        Error::InternalRecursionStackEmpty { .. } => {
            Cow::Borrowed("internal recursion stack empty")
        }
        Error::RecursiveReferencesRequireWeakTypes { .. } => {
            Cow::Borrowed("recursive references require weak recursion types")
        }
        Error::InvalidScalar { ty, .. } => Cow::Owned(format!("invalid {ty}")),
        Error::NumericUnderscoresDisabled { .. } => {
            Cow::Borrowed("Underscores are disabled in configuration")
        }
        Error::UppercaseRadixPrefixDisabled { .. } => {
            Cow::Borrowed("Uppercase radix prefixes are disabled in configuration")
        }
        Error::NonFiniteFloat { value, .. } => Cow::Owned(format!(
            "non-finite float `{value}` rejected by the configured policy"
        )),
        Error::FloatUnderflow { value, .. } => Cow::Owned(format!(
            "float underflow `{value}` rejected by the configured policy"
        )),
        Error::SerdeInvalidType {
            unexpected,
            expected,
            ..
        } if expected == EXPECTED_BINARY && unexpected == BINARY_AS_TEXT => Cow::Borrowed(
            "Expected a !!binary scalar but received a string. \
             If the YAML already has this tag, set `preserve_binary_in_enums_and_flatten: true` \
             for enum variants and flattened fields.",
        ),
        Error::SerdeInvalidType {
            unexpected,
            expected,
            ..
        } => Cow::Owned(format!("invalid type: {unexpected}, expected {expected}")),
        Error::SerdeInvalidValue {
            unexpected,
            expected,
            ..
        } => Cow::Owned(format!("invalid value: {unexpected}, expected {expected}")),
        Error::SerdeInvalidLength { len, expected, .. } => {
            Cow::Owned(format!("invalid length {len}, expected {expected}"))
        }
        Error::SerdeUnknownVariant {
            variant, expected, ..
        } => Cow::Owned(if expected.is_empty() {
            format!("unknown variant `{variant}`, there are no variants")
        } else {
            format!(
                "unknown variant `{variant}`, expected {}",
                ExpectedNames(expected)
            )
        }),
        Error::SerdeUnknownField {
            field, expected, ..
        } => Cow::Owned(if expected.is_empty() {
            format!("unknown field `{field}`, there are no fields")
        } else {
            format!(
                "unknown field `{field}`, expected {}",
                ExpectedNames(expected)
            )
        }),
        Error::SerdeMissingField { field, .. } => Cow::Owned(format!("missing field `{field}`")),
        Error::UnexpectedContainerEndWhileReadingKeyNode { .. } => {
            Cow::Borrowed("unexpected container end while reading key")
        }
        Error::DuplicateMappingKey { key, .. } => match key.as_deref().map(display_mapping_key) {
            Some(k) => Cow::Owned(format!(
                "duplicate mapping key: {k}, set DuplicateKeyPolicy in Options if acceptable"
            )),
            None => Cow::Borrowed(
                "duplicate mapping key, set DuplicateKeyPolicy in Options if acceptable",
            ),
        },
        Error::TaggedEnumMismatch { tagged, target, .. } => Cow::Owned(format!(
            "tagged enum `{tagged}` does not match target enum `{target}`",
        )),
        Error::ExpectedMappingEndAfterEnumVariantValue { .. } => {
            Cow::Borrowed("expected end of mapping after enum variant value")
        }
        Error::ContainerEndMismatch { .. } => Cow::Borrowed("list or mapping end with no start"),
        Error::UnknownAnchor { .. } => Cow::Borrowed("alias references unknown anchor"),
        Error::CyclicInclude { id, stack, .. } => {
            let mut full_msg = format!("cyclic include detected: {id}");
            if !stack.is_empty() {
                full_msg.push_str("\nwhile processing include from ");
                full_msg.push_str(&stack.join(" -> "));
            }
            Cow::Owned(full_msg)
        }
        Error::UnsupportedIncludeForm { .. } => {
            Cow::Borrowed("!include currently only supports the scalar form: !include <path>")
        }
        Error::ResolverError {
            target,
            error,
            stack,
            ..
        } => {
            let mut full_msg = format!("failed to resolve include {target:?}");
            if !stack.is_empty() {
                full_msg.push_str("\nwhile processing include from ");
                full_msg.push_str(&stack.join(" -> "));
            }
            full_msg.push('\n');
            let msg = match error {
                crate::input_source::IncludeResolveError::Io(e) => e.to_string(),
                crate::input_source::IncludeResolveError::Message(m) => m.clone(),
                crate::input_source::IncludeResolveError::SizeLimitExceeded(size, limit) => {
                    format!("include size {size} bytes exceeds remaining size limit {limit} bytes")
                }
                crate::input_source::IncludeResolveError::FileInclude(problem) => {
                    match &**problem {
                        crate::input_source::ResolveProblem::ResolveFailed {
                            spec,
                            base_dir,
                            err,
                        } => {
                            format!("failed to resolve include '{spec}' from '{base_dir}': {err}")
                        }
                        crate::input_source::ResolveProblem::TargetNotRegularFile { target } => {
                            format!("include target '{target}' is not a regular file")
                        }
                        crate::input_source::ResolveProblem::TargetIsRootFile { spec } => {
                            format!(
                                "include target '{spec}' resolves to the configured root file itself"
                            )
                        }
                        crate::input_source::ResolveProblem::ParentIdNotAbsoluteCanonical {
                            parent_id,
                        } => {
                            format!(
                                "SafeFileResolver expected parent include id to be an absolute canonical path, got '{parent_id}'"
                            )
                        }
                        crate::input_source::ResolveProblem::ParentResolveFailed {
                            parent_id,
                            from_name,
                            err,
                        } => {
                            format!(
                                "failed to resolve parent include source '{parent_id}' (from '{from_name}'): {err}"
                            )
                        }
                        crate::input_source::ResolveProblem::ParentNotRegularFile { parent } => {
                            format!("include parent '{parent}' is not a regular file")
                        }
                        crate::input_source::ResolveProblem::ParentHasNoDirectory { parent } => {
                            format!("include parent '{parent}' does not have a parent directory")
                        }
                        crate::input_source::ResolveProblem::ResolvesOutsideRoot { spec, root } => {
                            format!(
                                "include '{spec}' resolves outside the configured root '{root}'"
                            )
                        }
                        crate::input_source::ResolveProblem::TraversesSymlink { spec } => {
                            format!(
                                "include '{spec}' traverses a symlink, which is disabled by policy"
                            )
                        }
                        crate::input_source::ResolveProblem::AbsolutePathNotAllowed { spec } => {
                            format!("absolute include paths are not allowed: {spec}")
                        }
                        crate::input_source::ResolveProblem::EmptyPath => {
                            "include path must not be empty".to_string()
                        }
                        crate::input_source::ResolveProblem::InvalidExtension { spec } => {
                            format!(
                                "include target '{spec}' does not have a valid YAML extension (.yml or .yaml)"
                            )
                        }
                        crate::input_source::ResolveProblem::HiddenFile { spec } => {
                            format!(
                                "include target '{spec}' is a hidden file, which is not allowed"
                            )
                        }
                        crate::input_source::ResolveProblem::EmptyFragment => {
                            "include fragment must not be empty".to_string()
                        }
                        crate::input_source::ResolveProblem::FragmentContainsHash { spec } => {
                            format!("include fragment must not contain '#': {spec}")
                        }
                        crate::input_source::ResolveProblem::NonUtf8Path => {
                            "include target resolves to a non-UTF-8 path, which is not supported"
                                .to_string()
                        }
                    }
                }
            };
            full_msg.push_str(&msg);
            Cow::Owned(full_msg)
        }
        Error::Budget {
            breach: BudgetBreach::Nodes { nodes },
            ..
        } => Cow::Owned(format!(
            "budget breached: YAML node count {nodes} exceeds Budget::max_nodes ({})",
            count_limit(*nodes)
        )),
        Error::Budget {
            breach: BudgetBreach::Events { events },
            ..
        } => Cow::Owned(format!(
            "budget breached: YAML event count {events} exceeds Budget::max_events ({})",
            count_limit(*events)
        )),
        Error::Budget { breach, .. } => Cow::Owned(format!("budget breached: {breach:?}")),
        Error::QuotingRequired { value, .. } => {
            Cow::Owned(format!("The string value [{value}] must be quoted"))
        }
        Error::CannotBorrowTransformedString { reason, .. } => Cow::Owned(format!(
            "input does not contain value verbatim so cannot deserialize into &str ({reason}); use String or Cow<str> instead",
        )),
        Error::IndentationError {
            required, actual, ..
        } => Cow::Owned(format!(
            "indentation error: expected {required}, found {actual} spaces"
        )),
        Error::IOError { .. } => Cow::Borrowed("IO error"),
        Error::DeserializationCallback { .. } => formatter.localizer().callback_failed(),
        Error::AliasError { error, .. } => render_message_text(formatter, error),

        #[cfg(any(feature = "garde", feature = "validator"))]
        Error::ValidationError {
            source,
            issues,
            locations,
        } => {
            let l10n = formatter.localizer();
            Cow::Owned(l10n.join_validation_issues(&format_validation_issue_lines(
                l10n,
                &source.external_message_source(),
                issues,
                locations,
            )))
        }
        #[cfg(any(feature = "garde", feature = "validator"))]
        Error::ValidationErrors { errors, .. } => Cow::Owned(
            formatter
                .localizer()
                .validation_failed_documents(errors.len()),
        ),
    }
}

fn builtin_standalone_message<'a>(
    formatter: &dyn MessageFormatter,
    err: &'a Error,
) -> Cow<'a, str> {
    let message = formatter.format_message(err);
    match err {
        Error::IOError { cause } => Cow::Owned(format!("{message}: {cause}")),
        _ => message,
    }
}

impl MessageFormatter for DefaultMessageFormatter {
    fn format_message<'a>(&self, err: &'a Error) -> Cow<'a, str> {
        default_format_message(self, err)
    }

    fn format_standalone_message<'a>(&self, err: &'a Error) -> Cow<'a, str> {
        builtin_standalone_message(self, err)
    }

    #[cfg(any(feature = "garde", feature = "validator"))]
    fn format_validation_issue_lines(&self, err: &Error) -> Option<Vec<String>> {
        default_validation_issue_lines(self.localizer(), err)
    }
}

struct DefaultMessageFormatterWithLocalizer<'a> {
    localizer: &'a dyn Localizer,
}

impl MessageFormatter for DefaultMessageFormatterWithLocalizer<'_> {
    fn localizer(&self) -> &dyn Localizer {
        self.localizer
    }

    fn format_message<'a>(&self, err: &'a Error) -> Cow<'a, str> {
        default_format_message(self, err)
    }

    fn format_standalone_message<'a>(&self, err: &'a Error) -> Cow<'a, str> {
        builtin_standalone_message(self, err)
    }

    #[cfg(any(feature = "garde", feature = "validator"))]
    fn format_validation_issue_lines(&self, err: &Error) -> Option<Vec<String>> {
        default_validation_issue_lines(self.localizer(), err)
    }
}

impl DefaultMessageFormatter {
    /// Return a formatter that uses a custom [`Localizer`].
    ///
    /// This allows reusing the built-in developer-oriented messages while customizing
    /// wording that is produced outside `format_message` (location suffixes, validation
    /// issue composition, snippet labels, etc.).
    #[must_use]
    pub fn with_localizer<'a>(&self, localizer: &'a dyn Localizer) -> impl MessageFormatter + 'a {
        DefaultMessageFormatterWithLocalizer { localizer }
    }
}

fn user_format_message<'a>(formatter: &dyn MessageFormatter, err: &'a Error) -> Cow<'a, str> {
    if let Error::WithSnippet { error, .. } = err {
        return user_format_message(formatter, error);
    }

    match err {
        // handled by early return above
        Error::WithSnippet { .. } => unreachable!(),

        Error::Eof { .. } => Cow::Borrowed("unexpected end of file"),
        Error::MultipleDocuments { .. } => {
            Cow::Borrowed("only single YAML document expected but multiple found")
        }
        Error::InvalidUtf8Input => Cow::Borrowed("YAML parser input is not valid UTF-8"),
        Error::BinaryNotUtf8 { .. } => {
            Cow::Borrowed("!!binary scalar is not valid UTF-8 so cannot be stored into string.")
        }
        Error::SerdeInvalidType {
            unexpected,
            expected,
            ..
        } if expected == EXPECTED_BINARY && unexpected == BINARY_AS_TEXT => {
            Cow::Borrowed("Expected a !!binary scalar but received a string.")
        }
        Error::InvalidBooleanStrict { .. } => {
            Cow::Borrowed("invalid boolean (true or false expected)")
        }
        Error::NumericUnderscoresDisabled { .. } => Cow::Borrowed("Underscores not allowed"),
        Error::UppercaseRadixPrefixDisabled { .. } => {
            Cow::Borrowed("Uppercase radix prefixes not allowed")
        }
        Error::NullIntoString { .. } | Error::InvalidCharNull { .. } => {
            Cow::Borrowed("null is not allowed here")
        }
        Error::InvalidCharNotSingleScalar { .. } => {
            Cow::Borrowed("only single character allowed here")
        }
        Error::BytesNotSupportedMissingBinaryTag { .. } => Cow::Borrowed("missing !!binary tag"),
        Error::ExpectedEmptyMappingForUnitStruct { .. } => {
            Cow::Borrowed("expected empty mapping here")
        }
        Error::UnexpectedContainerEndWhileSkippingNode { .. } => {
            Cow::Borrowed("unexpected container end")
        }
        Error::AliasReplayCounterOverflow { .. } => {
            Cow::Borrowed("YAML document too large or too complex")
        }
        Error::AliasReplayLimitExceeded {
            total_replayed_events,
            max_total_replayed_events,
            ..
        } => Cow::Owned(format!(
            "YAML document too large or too complex: total_replayed_events={total_replayed_events} > {max_total_replayed_events}"
        )),
        Error::AliasExpansionLimitExceeded {
            anchor_id,
            expansions,
            max_expansions_per_anchor,
            ..
        } => Cow::Owned(format!(
            "YAML document too large or too complex: anchor id {anchor_id}: {expansions} > {max_expansions_per_anchor}"
        )),
        Error::AliasReplayStackDepthExceeded {
            depth, max_depth, ..
        } => Cow::Owned(format!(
            "YAML document too large or too complex: depth={depth} > {max_depth}"
        )),
        Error::UnknownAnchor { .. } => Cow::Borrowed("reference to unknown value"),
        Error::MergeKeyNotAllowed { .. } => Cow::Borrowed("merge key not allowed here"),
        Error::CyclicInclude { .. } => Cow::Borrowed("cyclic include detected"),
        Error::UnsupportedIncludeForm { .. } => {
            Cow::Borrowed("!include currently only supports the scalar form: !include <path>")
        }
        Error::ResolverError { .. } => Cow::Borrowed("failed to resolve include"),
        Error::RecursiveReferencesRequireWeakTypes { .. } => {
            Cow::Borrowed("Recursive reference not allowed here")
        }
        Error::DuplicateMappingKey { key, .. } => match key.as_deref().map(display_mapping_key) {
            Some(k) => Cow::Owned(format!("duplicate mapping key `{k}` is not allowed here")),
            None => Cow::Borrowed("duplicate mapping key not allowed here"),
        },
        Error::QuotingRequired { .. } => Cow::Borrowed("value requires quoting"),
        Error::Budget {
            breach: BudgetBreach::PropertyExpansionDepth { depth, max_depth },
            ..
        } => Cow::Owned(format!(
            "YAML document too large or too complex: property expansion nesting depth {depth} exceeds limit {max_depth}"
        )),
        Error::Budget {
            breach: BudgetBreach::PropertyInterpolationWork { work, max_work },
            ..
        } => Cow::Owned(format!(
            "YAML document too large or too complex: property interpolation work {work} exceeds limit {max_work}"
        )),
        Error::Budget {
            breach: BudgetBreach::Nodes { nodes },
            ..
        } => Cow::Owned(format!(
            "YAML document too large or too complex: node count {nodes} exceeds the limit of {}",
            count_limit(*nodes)
        )),
        Error::Budget {
            breach: BudgetBreach::Events { events },
            ..
        } => Cow::Owned(format!(
            "YAML document too large or too complex: event count {events} exceeds the limit of {}",
            count_limit(*events)
        )),
        Error::Budget { breach, .. } => Cow::Owned(format!(
            "YAML document too large or too complex: limits breached: {breach:?}"
        )),
        Error::CannotBorrowTransformedString { .. } => {
            Cow::Borrowed("Only single string with no escape sequences is allowed here")
        }
        Error::IndentationError {
            required, actual, ..
        } => Cow::Owned(format!(
            "incorrect indentation: expected {required}, found {actual} spaces"
        )),
        Error::NonFiniteFloat { value, .. } => {
            Cow::Owned(format!("value `{value}` is not a finite number"))
        }
        Error::FloatUnderflow { value, .. } => {
            Cow::Owned(format!("value `{value}` underflows to zero"))
        }

        // All cases when the standard message is good enough.
        _ => default_format_message(formatter, err),
    }
}

impl MessageFormatter for UserMessageFormatter {
    fn format_message<'a>(&self, err: &'a Error) -> Cow<'a, str> {
        user_format_message(self, err)
    }

    fn format_standalone_message<'a>(&self, err: &'a Error) -> Cow<'a, str> {
        builtin_standalone_message(self, err)
    }

    #[cfg(any(feature = "garde", feature = "validator"))]
    fn format_validation_issue_lines(&self, err: &Error) -> Option<Vec<String>> {
        default_validation_issue_lines(self.localizer(), err)
    }
}

struct UserMessageFormatterWithLocalizer<'a> {
    localizer: &'a dyn Localizer,
}

impl MessageFormatter for UserMessageFormatterWithLocalizer<'_> {
    fn localizer(&self) -> &dyn Localizer {
        self.localizer
    }

    fn format_message<'a>(&self, err: &'a Error) -> Cow<'a, str> {
        user_format_message(self, err)
    }

    fn format_standalone_message<'a>(&self, err: &'a Error) -> Cow<'a, str> {
        builtin_standalone_message(self, err)
    }

    #[cfg(any(feature = "garde", feature = "validator"))]
    fn format_validation_issue_lines(&self, err: &Error) -> Option<Vec<String>> {
        default_validation_issue_lines(self.localizer(), err)
    }
}

impl UserMessageFormatter {
    /// Return a formatter that uses a custom [`Localizer`].
    ///
    /// This allows reusing the built-in user-facing messages while customizing wording
    /// that is produced outside `format_message` (location suffixes, validation issue
    /// composition, snippet labels, etc.).
    #[must_use]
    pub fn with_localizer<'a>(&self, localizer: &'a dyn Localizer) -> impl MessageFormatter + 'a {
        UserMessageFormatterWithLocalizer { localizer }
    }
}

/// Writes Serde's list of expected fields or variants directly into the
/// surrounding diagnostic without allocating a separate string for the list.
struct ExpectedNames<'a>(&'a [&'a str]);

impl fmt::Display for ExpectedNames<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.len() > 2 {
            f.write_str("one of ")?;
        }
        let separator = if self.0.len() == 2 { " or " } else { ", " };
        for (i, name) in self.0.iter().enumerate() {
            if i != 0 {
                f.write_str(separator)?;
            }
            f.write_str("`")?;
            f.write_str(name)?;
            f.write_str("`")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Location;
    use crate::de_error::{Error, MessageFormatter, TransformReason};
    use crate::location::Locations;

    fn loc() -> Location {
        Location::UNKNOWN
    }

    // -----------------------------------------------------------------------
    // DefaultMessageFormatter – uncovered arms
    // -----------------------------------------------------------------------

    #[rstest::rstest]
    #[case::with_snippet_delegates(
        Error::WithSnippet {
            regions: vec![],
            crop_radius: 3,
            error: Box::new(Error::Eof { location: loc() }),
        },
        "unexpected end of input"
    )]
    #[case::hook_error(
        Error::HookError { msg: "hook msg".to_owned(), location: loc() },
        "hook msg"
    )]
    #[case::serde_variant_id(
        Error::SerdeVariantId { msg: "variant id msg".to_owned(), location: loc() },
        "variant id msg"
    )]
    #[case::invalid_binary_base64(
        Error::InvalidBinaryBase64 { location: loc() },
        "invalid !!binary base64"
    )]
    #[case::merge_key_not_allowed(
        Error::MergeKeyNotAllowed { location: loc() },
        "YAML merge keys are not allowed by configured policy"
    )]
    #[case::duplicate_empty_mapping_key(
        Error::DuplicateMappingKey { key: Some(String::new()), location: loc() },
        "duplicate mapping key: '', set DuplicateKeyPolicy in Options if acceptable"
    )]
    #[case::unexpected_sequence_end(
        Error::UnexpectedSequenceEnd { location: loc() },
        "unexpected sequence end"
    )]
    #[case::unexpected_mapping_end(
        Error::UnexpectedMappingEnd { location: loc() },
        "unexpected mapping end"
    )]
    #[case::unexpected_container_end_while_skipping(
        Error::UnexpectedContainerEndWhileSkippingNode { location: loc() },
        "unexpected container end while skipping node"
    )]
    #[case::internal_seed_reused(
        Error::InternalSeedReusedForMapKey { location: loc() },
        "internal error: seed reused for map key"
    )]
    #[case::value_requested_before_key(
        Error::ValueRequestedBeforeKey { location: loc() },
        "value requested before key"
    )]
    #[case::alias_replay_counter_overflow(
        Error::AliasReplayCounterOverflow { location: loc() },
        "alias replay counter overflow"
    )]
    #[case::folded_block_scalar(
        Error::FoldedBlockScalarMustIndentContent { location: loc() },
        "folded block scalars must indent their content"
    )]
    #[case::internal_depth_underflow(
        Error::InternalDepthUnderflow { location: loc() },
        "internal depth underflow"
    )]
    #[case::internal_recursion_stack_empty(
        Error::InternalRecursionStackEmpty { location: loc() },
        "internal recursion stack empty"
    )]
    #[case::recursive_references_require_weak_types(
        Error::RecursiveReferencesRequireWeakTypes { location: loc() },
        "recursive references require weak recursion types"
    )]
    #[case::unexpected_container_end_while_reading_key(
        Error::UnexpectedContainerEndWhileReadingKeyNode { location: loc() },
        "unexpected container end while reading key"
    )]
    #[case::expected_mapping_end_after_enum_variant(
        Error::ExpectedMappingEndAfterEnumVariantValue { location: loc() },
        "expected end of mapping after enum variant value"
    )]
    #[case::container_end_mismatch(
        Error::ContainerEndMismatch { location: loc() },
        "list or mapping end with no start"
    )]
    #[case::unresolved_property(
        Error::UnresolvedProperty { name: "MISSING".to_owned(), location: loc() },
        "missing property `MISSING`"
    )]
    #[case::invalid_property_name(
        Error::InvalidPropertyName { name: "${ab-cd}".to_owned(), location: loc() },
        "Invalid name: '${ab-cd}'"
    )]
    #[case::property_expansion_depth_limit(
        Error::Budget {
            breach: BudgetBreach::PropertyExpansionDepth {
                depth: 65,
                max_depth: 64,
            },
            location: loc(),
        },
        "property expansion nesting depth 65 exceeds limit 64"
    )]
    #[case::property_expansion_work_limit(
        Error::Budget {
            breach: BudgetBreach::PropertyInterpolationWork {
                work: 101,
                max_work: 100,
            },
            location: loc(),
        },
        "property interpolation work 101 exceeds limit 100"
    )]
    #[case::io_error(
        Error::IOError { cause: std::io::Error::other("disk full") },
        "IO error"
    )]
    fn default_exact_messages(#[case] err: Error, #[case] expected: &str) {
        let formatter = DefaultMessageFormatter;
        assert_eq!(formatter.format_message(&err), expected);
    }

    #[test]
    fn callback_messages_use_the_localizer_without_exposing_the_source() {
        struct German;
        impl Localizer for German {
            fn callback_failed(&self) -> Cow<'static, str> {
                Cow::Borrowed("Fehler im Callback")
            }
        }

        let err = Error::DeserializationCallback {
            source: Box::new(std::io::Error::other("secret in callback error")),
            locations: None,
        };
        assert_eq!(
            DefaultMessageFormatter.format_message(&err),
            "deserialization callback failed"
        );

        let default = DefaultMessageFormatter.with_localizer(&German);
        let user = UserMessageFormatter.with_localizer(&German);
        for formatter in [&default as &dyn MessageFormatter, &user] {
            assert_eq!(formatter.format_message(&err), "Fehler im Callback");
            assert_eq!(
                formatter.format_standalone_message(&err),
                "Fehler im Callback"
            );
        }
    }

    #[rstest::rstest]
    #[case::serde_invalid_value(
        Error::SerdeInvalidValue {
            unexpected: "null".to_owned(),
            expected: "string".to_owned(),
            location: loc(),
        },
        &["invalid value", "null", "string"]
    )]
    #[case::serde_unknown_variant(
        Error::SerdeUnknownVariant {
            variant: "foo".to_owned(),
            expected: vec!["bar", "baz"],
            location: loc(),
        },
        &["unknown variant", "foo"]
    )]
    #[case::serde_unknown_field(
        Error::SerdeUnknownField {
            field: "xyz".to_owned(),
            expected: vec!["a", "b"],
            location: loc(),
        },
        &["unknown field", "xyz"]
    )]
    fn default_contains_messages(#[case] err: Error, #[case] needles: &[&str]) {
        let formatter = DefaultMessageFormatter;
        let msg = formatter.format_message(&err);
        for needle in needles {
            assert!(msg.contains(needle), "got: {msg}, missing: {needle}");
        }
    }

    #[test]
    fn default_resolver_messages_preserve_include_context_and_specific_cause() {
        use crate::input_source::{IncludeResolveError, ResolveProblem};

        let file_problems = [
            (
                ResolveProblem::ResolveFailed {
                    spec: "child.yaml".to_owned(),
                    base_dir: "/config".to_owned(),
                    err: std::io::Error::new(std::io::ErrorKind::NotFound, "missing"),
                },
                "failed to resolve include 'child.yaml' from '/config': missing",
            ),
            (
                ResolveProblem::TargetNotRegularFile {
                    target: "/config/child.yaml".to_owned(),
                },
                "include target '/config/child.yaml' is not a regular file",
            ),
            (
                ResolveProblem::TargetIsRootFile {
                    spec: "root.yaml".to_owned(),
                },
                "include target 'root.yaml' resolves to the configured root file itself",
            ),
            (
                ResolveProblem::ParentIdNotAbsoluteCanonical {
                    parent_id: "relative/root.yaml".to_owned(),
                },
                "expected parent include id to be an absolute canonical path",
            ),
            (
                ResolveProblem::ParentResolveFailed {
                    parent_id: "/config/root.yaml".to_owned(),
                    from_name: "root.yaml".to_owned(),
                    err: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
                },
                "failed to resolve parent include source '/config/root.yaml' (from 'root.yaml'): denied",
            ),
            (
                ResolveProblem::ParentNotRegularFile {
                    parent: "/config".to_owned(),
                },
                "include parent '/config' is not a regular file",
            ),
            (
                ResolveProblem::ParentHasNoDirectory {
                    parent: "root.yaml".to_owned(),
                },
                "include parent 'root.yaml' does not have a parent directory",
            ),
            (
                ResolveProblem::ResolvesOutsideRoot {
                    spec: "../secret.yaml".to_owned(),
                    root: "/config".to_owned(),
                },
                "include '../secret.yaml' resolves outside the configured root '/config'",
            ),
            (
                ResolveProblem::TraversesSymlink {
                    spec: "linked.yaml".to_owned(),
                },
                "include 'linked.yaml' traverses a symlink",
            ),
            (
                ResolveProblem::AbsolutePathNotAllowed {
                    spec: "/etc/secret.yaml".to_owned(),
                },
                "absolute include paths are not allowed: /etc/secret.yaml",
            ),
            (ResolveProblem::EmptyPath, "include path must not be empty"),
            (
                ResolveProblem::InvalidExtension {
                    spec: "child.txt".to_owned(),
                },
                "include target 'child.txt' does not have a valid YAML extension",
            ),
            (
                ResolveProblem::HiddenFile {
                    spec: ".secret.yaml".to_owned(),
                },
                "include target '.secret.yaml' is a hidden file",
            ),
            (
                ResolveProblem::EmptyFragment,
                "include fragment must not be empty",
            ),
            (
                ResolveProblem::FragmentContainsHash {
                    spec: "child.yaml#one#two".to_owned(),
                },
                "include fragment must not contain '#': child.yaml#one#two",
            ),
            (
                ResolveProblem::NonUtf8Path,
                "include target resolves to a non-UTF-8 path",
            ),
        ];

        for (problem, expected_cause) in file_problems {
            let error = Error::ResolverError {
                target: "child.yaml".to_owned(),
                error: IncludeResolveError::FileInclude(Box::new(problem)),
                stack: vec!["root.yaml".to_owned(), "parent.yaml".to_owned()],
                location: loc(),
            };
            let message = DefaultMessageFormatter.format_message(&error);
            assert!(
                message.starts_with("failed to resolve include \"child.yaml\""),
                "got: {message}"
            );
            assert!(
                message.contains("while processing include from root.yaml -> parent.yaml"),
                "got: {message}"
            );
            assert!(message.contains(expected_cause), "got: {message}");
        }

        let direct_causes = [
            (
                IncludeResolveError::Io(std::io::Error::other("reader failed")),
                "reader failed",
            ),
            (
                IncludeResolveError::Message("resolver refused".to_owned()),
                "resolver refused",
            ),
            (
                IncludeResolveError::SizeLimitExceeded(17, 16),
                "include size 17 bytes exceeds remaining size limit 16 bytes",
            ),
        ];
        for (cause, expected_cause) in direct_causes {
            let error = Error::ResolverError {
                target: "child.yaml".to_owned(),
                error: cause,
                stack: Vec::new(),
                location: loc(),
            };
            let message = DefaultMessageFormatter.format_message(&error);
            assert!(message.contains(expected_cause), "got: {message}");
            assert!(!message.contains("while processing include from"));
        }
    }

    #[test]
    fn default_cyclic_include_message_only_adds_a_nonempty_stack() {
        let without_stack = Error::CyclicInclude {
            id: "root.yaml".to_owned(),
            stack: Vec::new(),
            location: loc(),
        };
        assert_eq!(
            DefaultMessageFormatter.format_message(&without_stack),
            "cyclic include detected: root.yaml"
        );

        let with_stack = Error::CyclicInclude {
            id: "root.yaml".to_owned(),
            stack: vec!["root.yaml".to_owned(), "child.yaml".to_owned()],
            location: loc(),
        };
        assert_eq!(
            DefaultMessageFormatter.format_message(&with_stack),
            "cyclic include detected: root.yaml\nwhile processing include from root.yaml -> child.yaml"
        );
    }

    #[rstest::rstest]
    #[case::unset_with_message(
        Error::PropertyRequiredButUnset {
            name: "DB_HOST".to_owned(),
            message: "set DB_HOST in .env".to_owned(),
            location: loc(),
        },
        "missing property `DB_HOST`: set DB_HOST in .env",
    )]
    #[case::unset_empty_message(
        Error::PropertyRequiredButUnset {
            name: "DB_HOST".to_owned(),
            message: String::new(),
            location: loc(),
        },
        "missing property `DB_HOST`",
    )]
    #[case::empty_with_message(
        Error::PropertyRequiredButEmpty {
            name: "DB_HOST".to_owned(),
            message: "must not be blank".to_owned(),
            location: loc(),
        },
        "empty property `DB_HOST`: must not be blank",
    )]
    #[case::empty_empty_message(
        Error::PropertyRequiredButEmpty {
            name: "DB_HOST".to_owned(),
            message: String::new(),
            location: loc(),
        },
        "empty property `DB_HOST`",
    )]
    fn default_property_required_messages(#[case] err: Error, #[case] expected: &str) {
        let formatter = DefaultMessageFormatter;
        assert_eq!(formatter.format_message(&err), expected);
    }

    #[test]
    fn default_non_finite_and_underflow_messages() {
        let formatter = DefaultMessageFormatter;
        let non_finite = Error::NonFiniteFloat {
            value: ".inf".to_owned(),
            location: loc(),
        };
        assert_eq!(
            formatter.format_message(&non_finite),
            "non-finite float `.inf` rejected by the configured policy"
        );
        let underflow = Error::FloatUnderflow {
            value: "1e-400".to_owned(),
            location: loc(),
        };
        assert_eq!(
            formatter.format_message(&underflow),
            "float underflow `1e-400` rejected by the configured policy"
        );
    }

    #[test]
    #[allow(deprecated)] // Populates the legacy msg field when constructing an alias error.
    fn default_alias_error_both_unknown() {
        let formatter = DefaultMessageFormatter;
        let err = Error::AliasError {
            msg: "alias msg".to_owned(),
            error: Box::new(Error::msg("alias msg")),
            locations: Locations::UNKNOWN,
        };
        assert_eq!(formatter.format_message(&err), "alias msg");
    }

    #[test]
    #[allow(deprecated)] // Populates the legacy msg field when constructing an alias error.
    fn default_alias_error_ref_known_def_unknown() {
        let formatter = DefaultMessageFormatter;
        let ref_loc = Location::new(1, 0);
        let err = Error::AliasError {
            msg: "alias msg".to_owned(),
            error: Box::new(Error::msg("alias msg")),
            locations: Locations {
                reference_location: ref_loc,
                defined_location: Location::UNKNOWN,
            },
        };
        assert_eq!(formatter.format_message(&err), "alias msg");
    }

    #[test]
    #[allow(deprecated)] // Populates the legacy msg field when constructing an alias error.
    fn default_alias_error_both_known_different() {
        let formatter = DefaultMessageFormatter;
        let ref_loc = Location::new(1, 0);
        let def_loc = Location::new(5, 0);
        let err = Error::AliasError {
            msg: "alias msg".to_owned(),
            error: Box::new(Error::msg("alias msg")),
            locations: Locations {
                reference_location: ref_loc,
                defined_location: def_loc,
            },
        };
        // Locations belong to the renderer, not the core message.
        assert_eq!(formatter.format_message(&err), "alias msg");
    }

    // -----------------------------------------------------------------------
    // UserMessageFormatter – all arms
    // -----------------------------------------------------------------------

    #[rstest::rstest]
    #[case::with_snippet_delegates(
        Error::WithSnippet {
            regions: vec![],
            crop_radius: 3,
            error: Box::new(Error::Eof { location: loc() }),
        },
        "unexpected end of file"
    )]
    #[case::eof(Error::Eof { location: loc() }, "unexpected end of file")]
    #[case::multiple_documents(
        Error::MultipleDocuments { hint: "use from_str_multidoc", location: loc() },
        "only single YAML document expected but multiple found"
    )]
    #[case::invalid_utf8_input(Error::InvalidUtf8Input, "YAML parser input is not valid UTF-8")]
    #[case::invalid_boolean_strict(
        Error::InvalidBooleanStrict { location: loc() },
        "invalid boolean (true or false expected)"
    )]
    #[case::non_finite_float(
        Error::NonFiniteFloat { value: ".inf".to_owned(), location: loc() },
        "value `.inf` is not a finite number"
    )]
    #[case::float_underflow(
        Error::FloatUnderflow { value: "1e-400".to_owned(), location: loc() },
        "value `1e-400` underflows to zero"
    )]
    #[case::null_into_string(
        Error::NullIntoString { location: loc() },
        "null is not allowed here"
    )]
    #[case::invalid_char_null(
        Error::InvalidCharNull { location: loc() },
        "null is not allowed here"
    )]
    #[case::invalid_char_not_single_scalar(
        Error::InvalidCharNotSingleScalar { location: loc() },
        "only single character allowed here"
    )]
    #[case::bytes_not_supported_missing_binary_tag(
        Error::BytesNotSupportedMissingBinaryTag { location: loc() },
        "missing !!binary tag"
    )]
    #[case::expected_empty_mapping_for_unit_struct(
        Error::ExpectedEmptyMappingForUnitStruct { location: loc() },
        "expected empty mapping here"
    )]
    #[case::unexpected_container_end_while_skipping(
        Error::UnexpectedContainerEndWhileSkippingNode { location: loc() },
        "unexpected container end"
    )]
    #[case::alias_replay_counter_overflow(
        Error::AliasReplayCounterOverflow { location: loc() },
        "YAML document too large or too complex"
    )]
    #[case::unknown_anchor(
        Error::UnknownAnchor { location: loc() },
        "reference to unknown value"
    )]
    #[case::merge_key_not_allowed(
        Error::MergeKeyNotAllowed { location: loc() },
        "merge key not allowed here"
    )]
    #[case::duplicate_empty_mapping_key(
        Error::DuplicateMappingKey { key: Some(String::new()), location: loc() },
        "duplicate mapping key `''` is not allowed here"
    )]
    #[case::recursive_references_require_weak_types(
        Error::RecursiveReferencesRequireWeakTypes { location: loc() },
        "Recursive reference not allowed here"
    )]
    #[case::quoting_required(
        Error::QuotingRequired { value: "yes".to_owned(), location: loc() },
        "value requires quoting"
    )]
    #[case::cannot_borrow_transformed_string(
        Error::CannotBorrowTransformedString {
            reason: TransformReason::EscapeSequence,
            location: loc(),
        },
        "Only single string with no escape sequences is allowed here"
    )]
    #[case::indentation_error(
        Error::IndentationError {
            required: crate::indentation::RequireIndent::Divisible(4),
            actual: 6,
            location: loc(),
        },
        "incorrect indentation: expected divisible by 4, found 6 spaces"
    )]
    fn user_exact_messages(#[case] err: Error, #[case] expected: &str) {
        let formatter = UserMessageFormatter;
        assert_eq!(formatter.format_message(&err), expected);
    }

    #[rstest::rstest]
    #[case::binary_not_utf8(Error::BinaryNotUtf8 { location: loc() }, &["!!binary"])]
    #[case::alias_replay_limit_exceeded(
        Error::AliasReplayLimitExceeded {
            total_replayed_events: 1000,
            max_total_replayed_events: 500,
            location: loc(),
        },
        &["too large or too complex", "1000"]
    )]
    #[case::alias_expansion_limit_exceeded(
        Error::AliasExpansionLimitExceeded {
            anchor_id: 7,
            expansions: 200,
            max_expansions_per_anchor: 100,
            location: loc(),
        },
        &["too large or too complex", "7"]
    )]
    #[case::alias_replay_stack_depth_exceeded(
        Error::AliasReplayStackDepthExceeded {
            depth: 50,
            max_depth: 20,
            location: loc(),
        },
        &["too large or too complex", "50"]
    )]
    #[case::duplicate_mapping_key_with_key(
        Error::DuplicateMappingKey { key: Some("mykey".to_owned()), location: loc() },
        &["mykey", "duplicate"]
    )]
    #[case::duplicate_mapping_key_without_key(
        Error::DuplicateMappingKey { key: None, location: loc() },
        &["duplicate"]
    )]
    #[case::node_budget(
        Error::Budget {
            breach: BudgetBreach::Nodes { nodes: 1 },
            location: loc(),
        },
        &["too large or too complex", "node count 1 exceeds the limit of 0"]
    )]
    #[case::event_budget(
        Error::Budget {
            breach: crate::budget::BudgetBreach::Events { events: 9999 },
            location: loc(),
        },
        &["too large or too complex", "event count 9999 exceeds the limit of 9998"]
    )]
    #[case::falls_through_to_default_for_unhandled(
        Error::SerdeInvalidType {
            unexpected: "seq".to_owned(),
            expected: "map".to_owned(),
            location: loc(),
        },
        &["invalid type"]
    )]
    fn user_contains_messages(#[case] err: Error, #[case] needles: &[&str]) {
        let formatter = UserMessageFormatter;
        let msg = formatter.format_message(&err);
        for needle in needles {
            assert!(msg.contains(needle), "got: {msg}, missing: {needle}");
        }
    }

    // -----------------------------------------------------------------------
    // UserMessageFormatterWithLocalizer
    // -----------------------------------------------------------------------

    #[test]
    fn user_with_localizer_delegates() {
        use crate::localizer::DefaultEnglishLocalizer;
        let localizer = DefaultEnglishLocalizer;
        let formatter = UserMessageFormatter.with_localizer(&localizer);
        let err = Error::Eof { location: loc() };
        assert_eq!(formatter.format_message(&err), "unexpected end of file");
        assert_eq!(formatter.localizer().root_path_label(), "<root>");
    }

    // -----------------------------------------------------------------------
    // DefaultMessageFormatterWithLocalizer
    // -----------------------------------------------------------------------

    #[test]
    fn default_with_localizer_delegates() {
        use crate::localizer::DefaultEnglishLocalizer;
        let localizer = DefaultEnglishLocalizer;
        let formatter = DefaultMessageFormatter.with_localizer(&localizer);
        let err = Error::Eof { location: loc() };
        assert_eq!(formatter.format_message(&err), "unexpected end of input");
        assert_eq!(formatter.localizer().root_path_label(), "<root>");
    }

    #[cfg(any(feature = "garde", feature = "validator"))]
    #[test]
    fn validation_message_prefers_reference_location() {
        use crate::de_error::{ValidationIssue, ValidationSource};
        use crate::path_map::{PathKey, PathMap};

        let path = PathKey::from("name");
        let mut locations = PathMap::new();
        locations.insert(
            path.clone(),
            Locations {
                reference_location: Location::new(7, 8),
                defined_location: Location::new(2, 3),
            },
        );
        let error = Error::ValidationError {
            source: ValidationSource::Validator,
            issues: vec![ValidationIssue::new(path, "length").with_message("too short")],
            locations,
        };

        assert_eq!(
            DefaultMessageFormatter.format_message(&error),
            "validation error at name: too short at line 7, column 8"
        );
    }

    #[test]
    fn empty_expected_names_render_as_empty_text() {
        assert_eq!(ExpectedNames(&[]).to_string(), "");
    }

    #[test]
    fn expected_names_preserve_empty_names_punctuation_and_duplicates() {
        let names = ["", "a, b", "α", "α"];
        assert_eq!(
            ExpectedNames(&names).to_string(),
            "one of ``, `a, b`, `α`, `α`"
        );
    }

    #[rstest::rstest]
    #[case::none(vec![], "unknown field `x`, there are no fields")]
    #[case::one(vec!["a"], "unknown field `x`, expected `a`")]
    #[case::two(vec!["a", "b"], "unknown field `x`, expected `a` or `b`")]
    #[case::three(vec!["a", "b", "c"], "unknown field `x`, expected one of `a`, `b`, `c`")]
    fn unknown_field_names_render_as_serde_does(
        #[case] expected: Vec<&'static str>,
        #[case] message: &str,
    ) {
        let err = Error::SerdeUnknownField {
            field: "x".to_owned(),
            expected,
            location: loc(),
        };
        assert_eq!(DefaultMessageFormatter.format_message(&err), message);
    }

    #[rstest::rstest]
    #[case::none(vec![], "unknown variant `x`, there are no variants")]
    #[case::one(vec!["a"], "unknown variant `x`, expected `a`")]
    #[case::two(vec!["a", "b"], "unknown variant `x`, expected `a` or `b`")]
    #[case::three(vec!["a", "b", "c"], "unknown variant `x`, expected one of `a`, `b`, `c`")]
    fn unknown_variant_names_render_as_serde_does(
        #[case] expected: Vec<&'static str>,
        #[case] message: &str,
    ) {
        let err = Error::SerdeUnknownVariant {
            variant: "x".to_owned(),
            expected,
            location: loc(),
        };
        assert_eq!(DefaultMessageFormatter.format_message(&err), message);
    }
}
