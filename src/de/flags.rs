//! Boolean options copied into each recursive deserializer.

use super::Options;

bitflags::bitflags! {
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct Flags: u16 {
        const LEGACY_OCTAL_NUMBERS            = 1 << 0;
        const LEADING_ZERO_NUMBERS_AS_STRINGS = 1 << 1;
        const ALLOW_NUMERIC_UNDERSCORES       = 1 << 2;
        const LOWERCASE_RADIX_PREFIXES_ONLY   = 1 << 3;
        const STRICT_BOOLEANS                 = 1 << 4;
        const NULL_AS_STRING                  = 1 << 5;
        const ANGLE_CONVERSIONS               = 1 << 6;
        const IGNORE_BINARY_TAG_FOR_STRING    = 1 << 7;
        const NO_SCHEMA                       = 1 << 8;
        const LOCAL_TAGS_AS_MAPS              = 1 << 9;
        const REJECT_TAGGED_FIELD_NAMES       = 1 << 10;
        // Keep both zero and u16::MAX available as finite depth limits.
        const UNLIMITED_DEPTH                 = 1 << 11;
    }
}

impl Flags {
    /// String values and path keys use the same spelling for binary scalars.
    pub(super) fn decodes_binary_strings(self) -> bool {
        !self.contains(Self::IGNORE_BINARY_TAG_FOR_STRING)
    }

    pub(super) fn from_options(options: &Options) -> Self {
        let mut flags = Self::empty();
        flags.set(Self::LEGACY_OCTAL_NUMBERS, options.legacy_octal_numbers);
        flags.set(
            Self::LEADING_ZERO_NUMBERS_AS_STRINGS,
            options.leading_zero_numbers_as_strings,
        );
        flags.set(
            Self::ALLOW_NUMERIC_UNDERSCORES,
            options.allow_numeric_underscores,
        );
        flags.set(
            Self::LOWERCASE_RADIX_PREFIXES_ONLY,
            options.lowercase_radix_prefixes_only,
        );
        flags.set(Self::STRICT_BOOLEANS, options.strict_booleans);
        flags.set(Self::NULL_AS_STRING, options.null_as_string);
        flags.set(Self::ANGLE_CONVERSIONS, options.angle_conversions);
        flags.set(
            Self::IGNORE_BINARY_TAG_FOR_STRING,
            options.ignore_binary_tag_for_string,
        );
        flags.set(Self::NO_SCHEMA, options.no_schema);
        flags.set(Self::LOCAL_TAGS_AS_MAPS, options.local_tags_as_maps);
        flags.set(
            Self::REJECT_TAGGED_FIELD_NAMES,
            options.reject_tagged_field_names,
        );
        flags.set(Self::UNLIMITED_DEPTH, options.budget.is_none());
        flags
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::de::Cfg;

    #[test]
    fn each_option_has_its_own_bit() {
        let defaults = Cfg::from_options(&Options::default()).flags;
        let mut used = Flags::empty();
        let mut check = |bit: Flags, change: fn(&mut Options)| {
            let mut options = Options::default();
            change(&mut options);
            assert_eq!(Cfg::from_options(&options).flags ^ defaults, bit);
            assert!(bit.bits().is_power_of_two());
            assert!(!used.intersects(bit));
            used.insert(bit);
        };

        check(Flags::LEGACY_OCTAL_NUMBERS, |o| {
            o.legacy_octal_numbers = true;
        });
        check(Flags::LEADING_ZERO_NUMBERS_AS_STRINGS, |o| {
            o.leading_zero_numbers_as_strings = true;
        });
        check(Flags::ALLOW_NUMERIC_UNDERSCORES, |o| {
            o.allow_numeric_underscores = false;
        });
        check(Flags::LOWERCASE_RADIX_PREFIXES_ONLY, |o| {
            o.lowercase_radix_prefixes_only = true;
        });
        check(Flags::STRICT_BOOLEANS, |o| o.strict_booleans = true);
        check(Flags::NULL_AS_STRING, |o| o.null_as_string = true);
        check(Flags::ANGLE_CONVERSIONS, |o| o.angle_conversions = true);
        check(Flags::IGNORE_BINARY_TAG_FOR_STRING, |o| {
            o.ignore_binary_tag_for_string = true;
        });
        check(Flags::NO_SCHEMA, |o| o.no_schema = true);
        check(Flags::LOCAL_TAGS_AS_MAPS, |o| o.local_tags_as_maps = true);
        check(Flags::REJECT_TAGGED_FIELD_NAMES, |o| {
            o.reject_tagged_field_names = false;
        });
        check(Flags::UNLIMITED_DEPTH, |o| o.budget = None);
        assert_eq!(used, Flags::all());
    }

    #[test]
    fn mapping_key_flags_are_local_to_the_destination() {
        let cfg = Cfg::from_options(&Options::default());
        let defaults = Flags::ALLOW_NUMERIC_UNDERSCORES | Flags::REJECT_TAGGED_FIELD_NAMES;
        assert_eq!(cfg.flags, defaults);
        assert_eq!(
            cfg.for_mapping_keys(false).flags,
            Flags::ALLOW_NUMERIC_UNDERSCORES
        );
        assert_eq!(cfg.for_mapping_keys(true).flags, defaults);

        let options = Options {
            reject_tagged_field_names: false,
            ..Default::default()
        };
        let permissive = Cfg::from_options(&options);
        assert_eq!(permissive.for_mapping_keys(true).flags, permissive.flags);
    }
}
