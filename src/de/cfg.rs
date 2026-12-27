use super::options::{DuplicateKeyPolicy, MergeKeyPolicy, NonFiniteFloatPolicy, Options};
use super::{Error, Location};
use crate::budget::BudgetBreach;
use crate::parse_scalars::NumericSyntax;

/// Small immutable runtime configuration that `YamlDeserializer` needs.
#[derive(Copy, Clone)]
pub(crate) struct Cfg {
    /// Policy to apply for duplicate mapping keys.
    pub(crate) dup_policy: DuplicateKeyPolicy,
    /// Policy for YAML merge keys (`<<`).
    pub(crate) merge_keys: MergeKeyPolicy,
    /// If true, accept legacy octal numbers that start with `0`.
    pub(crate) legacy_octal_numbers: bool,
    /// Reject redundant-zero decimal integer spellings in all numeric parsers.
    pub(crate) leading_zero_numbers_as_strings: bool,
    /// Allow underscore digit separators in numeric parsing. Default: true.
    pub(crate) allow_numeric_underscores: bool,
    /// Reject uppercase radix prefixes during integer parsing. Default: false.
    pub(crate) lowercase_radix_prefixes_only: bool,
    /// If true, accept only the six YAML 1.2 Core boolean spellings.
    pub(crate) strict_booleans: bool,
    /// Allow untagged quoted and block scalars for direct numeric and boolean targets.
    pub(crate) coerce_quoted_scalars: bool,
    /// Preserve null-like text for strings and keys, and accept omitted nodes as empty collections.
    pub(crate) null_as_string: bool,
    /// If true, ROS-compliant angle resolver is enabled
    pub(crate) angle_conversions: bool,
    /// Ignore !!binary for string
    pub(crate) ignore_binary_tag_for_string: bool,
    /// Preserve byte identity unless Serde's buffers should receive text.
    pub(crate) buffer_binary_as_bytes: bool,
    /// Do not take into String type that looks like number or boolean (require quoting)
    pub(crate) no_schema: bool,
    /// In `deserialize_any`, use the local tag name as the map key
    /// and the tagged node as its value.
    pub(crate) local_tags_as_maps: bool,
    /// Reject tags other than standard string tags on Rust struct field names.
    pub(crate) reject_tagged_field_names: bool,
    /// Effective handling of non-finite floats in `deserialize_any`, with the legacy
    /// boolean already resolved.
    pub(crate) non_finite_float_policy: NonFiniteFloatPolicy,
    /// Maximum container depth from the configured budget. `None` means budget enforcement
    /// is disabled for deserializer recursion.
    pub(crate) max_depth: Option<u32>,
    /// Current container depth for the recursive Serde deserializer.
    pub(crate) depth: u32,
}

impl Cfg {
    /// Numeric syntax used for scalar values, ambiguity checks, and key fingerprints.
    #[inline]
    pub(crate) fn numeric_syntax(self) -> NumericSyntax {
        NumericSyntax {
            legacy_octal: self.legacy_octal_numbers,
            allow_underscores: self.allow_numeric_underscores,
            lowercase_radix_prefixes_only: self.lowercase_radix_prefixes_only,
            leading_zero_numbers_as_strings: self.leading_zero_numbers_as_strings,
            #[cfg(feature = "robotics")]
            angle_conversions: self.angle_conversions,
        }
    }

    #[inline]
    #[allow(deprecated)] // Resolve the compatibility default using the legacy flag.
    pub(crate) fn from_options(options: &Options) -> Self {
        Self {
            dup_policy: options.duplicate_keys,
            merge_keys: options.merge_keys,
            legacy_octal_numbers: options.legacy_octal_numbers,
            leading_zero_numbers_as_strings: options.leading_zero_numbers_as_strings,
            allow_numeric_underscores: options.allow_numeric_underscores,
            lowercase_radix_prefixes_only: options.lowercase_radix_prefixes_only,
            strict_booleans: options.strict_booleans,
            coerce_quoted_scalars: options.coerce_quoted_scalars,
            null_as_string: options.null_as_string,
            angle_conversions: options.angle_conversions,
            ignore_binary_tag_for_string: options.ignore_binary_tag_for_string,
            buffer_binary_as_bytes: !options.ignore_binary_tag_for_string
                && !options.buffer_binary_as_string,
            no_schema: options.no_schema,
            local_tags_as_maps: options.local_tags_as_maps,
            reject_tagged_field_names: options.reject_tagged_field_names,
            non_finite_float_policy: match options.non_finite_float_policy {
                NonFiniteFloatPolicy::Default if options.reject_non_finite_typeless_float => {
                    NonFiniteFloatPolicy::Reject
                }
                NonFiniteFloatPolicy::Default => NonFiniteFloatPolicy::AsString,
                policy => policy,
            },
            max_depth: options
                .budget
                .as_ref()
                .map(|budget| u32::try_from(budget.max_depth).unwrap_or(u32::MAX)),
            depth: 0,
        }
    }

    pub(crate) fn enter_container(self, location: Location) -> Result<Self, Error> {
        let depth = self.depth.saturating_add(1);
        if let Some(max_depth) = self.max_depth
            && depth > max_depth
        {
            return Err(crate::de_error::budget_error(BudgetBreach::Depth {
                depth: depth as usize,
            })
            .with_location(location));
        }
        Ok(Self { depth, ..self })
    }
}
