use super::flags::Flags;
use super::options::{DuplicateKeyPolicy, MergeKeyPolicy, NonFiniteFloatPolicy, Options};
use super::{Error, Location};
use crate::budget::BudgetBreach;
use crate::parse_scalars::NumericSyntax;

/// Runtime configuration copied into each recursive deserializer.
#[derive(Debug, Copy, Clone)]
pub(crate) struct Cfg {
    /// Policy to apply for duplicate mapping keys.
    pub(crate) dup_policy: DuplicateKeyPolicy,
    /// Policy for YAML merge keys (`<<`).
    pub(crate) merge_keys: MergeKeyPolicy,
    pub(super) flags: Flags,
    /// Effective handling of non-finite floats in `deserialize_any`, with the legacy
    /// boolean already resolved.
    pub(crate) non_finite_float_policy: NonFiniteFloatPolicy,
    /// Recursion limit when a budget is enabled.
    max_depth: u16,
    /// Number of containers and newtypes entered on this path.
    depth: u16,
}

impl Cfg {
    /// Numeric syntax used for scalar values, ambiguity checks, and key fingerprints.
    #[inline]
    pub(crate) fn numeric_syntax(self) -> NumericSyntax {
        let flags = self.flags;
        NumericSyntax {
            legacy_octal: flags.contains(Flags::LEGACY_OCTAL_NUMBERS),
            allow_underscores: flags.contains(Flags::ALLOW_NUMERIC_UNDERSCORES),
            lowercase_radix_prefixes_only: flags.contains(Flags::LOWERCASE_RADIX_PREFIXES_ONLY),
            leading_zero_numbers_as_strings: flags.contains(Flags::LEADING_ZERO_NUMBERS_AS_STRINGS),
            #[cfg(feature = "robotics")]
            angle_conversions: flags.contains(Flags::ANGLE_CONVERSIONS),
        }
    }

    #[inline]
    #[allow(deprecated)] // Resolve the compatibility default using the legacy flag.
    pub(crate) fn from_options(options: &Options) -> Self {
        Self {
            dup_policy: options.duplicate_keys,
            merge_keys: options.merge_keys,
            flags: Flags::from_options(options),
            non_finite_float_policy: match options.non_finite_float_policy {
                NonFiniteFloatPolicy::Default if options.reject_non_finite_typeless_float => {
                    NonFiniteFloatPolicy::Reject
                }
                NonFiniteFloatPolicy::Default => NonFiniteFloatPolicy::AsString,
                policy => policy,
            },
            max_depth: options.budget.as_ref().map_or(0, |budget| {
                u16::try_from(budget.max_depth).unwrap_or(u16::MAX)
            }),
            depth: 0,
        }
    }

    /// Buffered keys inherit tag checks only when the destination is a struct.
    pub(super) fn for_mapping_keys(mut self, struct_mode: bool) -> Self {
        if !struct_mode {
            self.flags.remove(Flags::REJECT_TAGGED_FIELD_NAMES);
        }
        self
    }

    pub(crate) fn enter_container(self, location: Location) -> Result<Self, Error> {
        if self.depth >= self.max_depth {
            if self.flags.contains(Flags::UNLIMITED_DEPTH) {
                return Ok(self);
            }
            // Widen first so the error can report an attempted depth of 65,536.
            let depth = usize::from(self.depth).saturating_add(1);
            return Err(crate::de_error::budget_error(BudgetBreach::Depth { depth })
                .with_location(location));
        }
        // depth < max_depth <= u16::MAX.
        Ok(Self {
            depth: self.depth + 1,
            ..self
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // This guards the layout of Cfg alone. To compare recursive deserialization
    // costs at the same depth, run `cargo bench --bench yaml -- deep_nesting`.
    #[test]
    fn cfg_stays_compact() {
        let bytes = size_of::<Cfg>();
        assert!(bytes <= 10, "Cfg grew to {bytes} bytes");
    }

    #[test]
    fn finite_depth_limits_do_not_wrap() {
        let loc = Location::new(2, 3);
        for max_depth in [65_535, 65_536, usize::MAX] {
            let options = Options {
                budget: Some(crate::Budget {
                    max_depth,
                    ..Default::default()
                }),
                ..Default::default()
            };
            // Exercise the boundary without recursing on the test thread's stack.
            let mut cfg = Cfg::from_options(&options);
            cfg.depth = u16::MAX - 1;
            let last = cfg.enter_container(loc).unwrap();
            assert_eq!(last.depth, u16::MAX);
            let err = last.enter_container(loc).unwrap_err();
            assert!(matches!(
                err.budget_breach(),
                Some(BudgetBreach::Depth { depth: 65_536 })
            ));
            assert_eq!(err.location(), Some(loc));
        }
    }

    #[test]
    fn zero_depth_limit_is_distinct_from_no_budget() {
        let loc = Location::new(1, 1);
        let mut options = Options {
            budget: Some(crate::Budget {
                max_depth: 0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let err = Cfg::from_options(&options).enter_container(loc).unwrap_err();
        assert!(matches!(
            err.budget_breach(),
            Some(BudgetBreach::Depth { depth: 1 })
        ));

        options.budget = None;
        let cfg = Cfg::from_options(&options);
        assert!(cfg.enter_container(loc).is_ok());
    }
}
