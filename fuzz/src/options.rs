//! Deserializer options decoded from fuzz input.
//!
//! Targets that read arbitrary YAML spend their first [`CONTROL_BYTES`] bytes
//! on options rather than deriving them from the document itself. The fuzzer
//! can then vary an option without changing the YAML, and a document keeps
//! its meaning while it is minimized.

use serde_saphyr::budget::EnforcingPolicy;
use serde_saphyr::{
    Budget, DuplicateKeyPolicy, MergeKeyPolicy, NonFiniteFloatPolicy, Options, RequireIndent,
    TagPolicy,
};

/// Number of leading input bytes consumed by [`deserializer_options`].
pub const CONTROL_BYTES: usize = 5;

/// Read the control byte at `index`.
///
/// Control bytes count from ASCII `0`, and missing bytes read as zero: a seed
/// can spell the default choice as `0` and stay a text file, while every one
/// of the 256 values remains reachable.
pub fn control(data: &[u8], index: usize) -> u8 {
    data.get(index).map_or(0, |byte| byte.wrapping_sub(b'0'))
}

/// Largest reader input accepted by every budget except [`tiny_budget`].
pub const READER_INPUT_BYTES: usize = 64 * 1024;

/// Limits that keep the work per input small without getting in the way of
/// ordinary documents of up to 64 KiB.
pub fn bounded_budget() -> Budget {
    let mut budget = Budget::default();
    budget.max_reader_input_bytes = Some(READER_INPUT_BYTES);
    budget.max_events = 16_384;
    budget.max_nodes = 8_192;
    budget.max_documents = 64;
    budget.max_anchors = 128;
    budget.max_aliases = 256;
    budget.max_recorded_anchor_events = 16_384;
    budget.max_recorded_anchor_bytes = 1024 * 1024;
    budget.max_total_scalar_bytes = 1024 * 1024;
    budget.max_total_comment_bytes = 64 * 1024;
    budget.max_merge_keys = 64;
    budget
}

/// Limits low enough for a few lines of YAML to breach each of them.
pub fn tiny_budget() -> Budget {
    let mut budget = Budget::default();
    budget.max_reader_input_bytes = Some(1024);
    budget.max_buffered_comment_events = 2;
    budget.simple_key_max_lookahead = 16;
    budget.flow_nesting_limit = 3;
    budget.max_events = 48;
    budget.max_nodes = 16;
    budget.max_depth = 3;
    budget.max_documents = 3;
    budget.max_anchors = 2;
    budget.max_aliases = 3;
    budget.max_recorded_anchor_events = 12;
    budget.max_recorded_anchor_bytes = 32;
    budget.max_total_scalar_bytes = 64;
    budget.max_total_comment_bytes = 32;
    budget.max_merge_keys = 1;
    budget.alias_anchor_min_aliases = 2;
    budget.alias_anchor_ratio_multiplier = 1;
    budget
}

/// Build options from the first [`CONTROL_BYTES`] control bytes of `data`.
/// Zero selects the crate defaults with [`bounded_budget`].
///
/// Property interpolation and include resolution stay unconfigured: they
/// depend on state outside the document and have targets of their own.
pub fn deserializer_options(data: &[u8]) -> Options {
    let [syntax, policies, numbers, layout, limits] = std::array::from_fn(|i| control(data, i));

    let tiny = limits & 0x03 == 1;
    let budget = match limits & 0x03 {
        1 => Some(tiny_budget()),
        // Without a budget only the parser's own nesting limits and the alias
        // limits below bound the work.
        2 => None,
        _ => Some(bounded_budget()),
    };

    serde_saphyr::options! {
        // Keep the original strictness bit for seeds with a digit in the limits byte.
        tag_policy: match (limits >> 6, syntax & 0x01 != 0) {
            (0, false) => TagPolicy::Default,
            (1, false) => TagPolicy::Accept,
            (0 | 1, true) => TagPolicy::RejectUnsupported,
            (2, false) => TagPolicy::RejectBinary,
            (2, true) => TagPolicy::RejectUnsupportedAndBinary,
            _ => TagPolicy::Reject,
        },
        no_schema: syntax & 0x02 != 0,
        strict_booleans: syntax & 0x04 != 0,
        strict_indentation: syntax & 0x08 != 0,
        null_as_string: syntax & 0x10 != 0,
        local_tags_as_maps: syntax & 0x20 != 0,
        reject_tagged_field_names: syntax & 0x40 == 0,
        ignore_binary_tag_for_string: syntax & 0x80 != 0,

        duplicate_keys: match policies & 0x03 {
            0 => DuplicateKeyPolicy::Error,
            1 => DuplicateKeyPolicy::FirstWins,
            2 => DuplicateKeyPolicy::LastWins,
            _ => DuplicateKeyPolicy::PassThrough,
        },
        merge_keys: match (policies >> 2) % 3 {
            0 => MergeKeyPolicy::Merge,
            1 => MergeKeyPolicy::AsOrdinary,
            _ => MergeKeyPolicy::Error,
        },
        non_finite_float_policy: match (policies >> 4) % 6 {
            0 => NonFiniteFloatPolicy::default(),
            1 => NonFiniteFloatPolicy::PassThrough,
            2 => NonFiniteFloatPolicy::Reject,
            3 => NonFiniteFloatPolicy::AsString,
            4 => NonFiniteFloatPolicy::RejectAlways,
            _ => NonFiniteFloatPolicy::Strict,
        },

        legacy_octal_numbers: numbers & 0x01 != 0,
        leading_zero_numbers_as_strings: numbers & 0x02 != 0,
        allow_numeric_underscores: numbers & 0x04 == 0,
        lowercase_radix_prefixes_only: numbers & 0x08 != 0,
        angle_conversions: numbers & 0x10 != 0,
        bom_inside_document_as_content: numbers & 0x20 != 0,
        block_scalar_indent_at_least_one: numbers & 0x40 != 0,
        emit_comments: numbers & 0x80 == 0,

        require_indent: match layout & 0x03 {
            0 => RequireIndent::Unchecked,
            1 => RequireIndent::Even,
            2 => RequireIndent::Divisible(3),
            _ => RequireIndent::Uniform(None),
        },
        with_snippet: layout & 0x04 == 0,
        crop_radius: [64, 0, 1, 2, 7, 16, 200, 4096][usize::from(layout >> 3) % 8],
        budget_scope: match (layout >> 6) % 3 {
            0 => EnforcingPolicy::AllContent,
            1 => EnforcingPolicy::PerDocument,
            _ => EnforcingPolicy::PerDocumentCounting,
        },

        budget: budget,
        alias_limits: serde_saphyr::alias_limits! {
            max_total_replayed_events: if tiny { 24 } else { 16_384 },
            max_replay_stack_depth: if tiny { 2 } else { 16 },
            max_alias_expansions_per_anchor: if tiny { 2 } else { 256 },
        },
    }
}

/// Remove the limit on reader input, which applies to readers only and would
/// make them fail on documents the string entry points accept.
pub fn without_reader_cap(mut options: Options) -> Options {
    if let Some(budget) = options.budget.as_mut() {
        budget.max_reader_input_bytes = None;
    }
    options
}
