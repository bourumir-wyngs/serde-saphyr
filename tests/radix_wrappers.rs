use serde_saphyr::{Hex, Octal};
#[cfg(feature = "deserialize")]
use serde_saphyr::{Options, from_str, from_str_with_options, options};
#[cfg(feature = "serialize")]
use serde_saphyr::{to_string, to_string_with_options};

#[derive(Debug, PartialEq, serde::Deserialize)]
struct Permissions {
    mode: Octal<u32>,
    mask: Hex<u16>,
}

// This must also compile when only the YAML serializer is enabled.
#[test]
fn json_input_uses_decimal_integers() {
    let p: Permissions = serde_json::from_str(r#"{"mode":440,"mask":255}"#).unwrap();
    assert_eq!(p.mode, Octal(0o670));
    assert_eq!(p.mask, Hex(0xff));
}

#[cfg(feature = "deserialize")]
#[test]
fn flattened_fields_and_untagged_variants_read_prefixed_integers() {
    #[derive(serde::Deserialize)]
    struct Flat {
        #[serde(flatten)]
        permissions: Permissions,
    }

    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Name(String),
        Bits(Permissions),
    }

    let yaml = "mode: 0o440\nmask: 0xff\n";
    let expected = Permissions {
        mode: Octal(0o440),
        mask: Hex(0xff),
    };
    assert_eq!(from_str::<Flat>(yaml).unwrap().permissions, expected);
    assert_eq!(from_str::<Entry>(yaml).unwrap(), Entry::Bits(expected));
}

#[cfg(feature = "serialize")]
#[test]
fn prefixed_integers_stay_plain_even_when_strings_are_quoted() {
    let options = serde_saphyr::ser_options! { quote_all: true };
    let yaml = to_string_with_options(&Octal(0o700u32), options).unwrap();
    assert_eq!(yaml, "0o700\n");
    assert_eq!(to_string(&448u32).unwrap(), "448\n");
    assert_eq!(to_string(&Octal(0u8)).unwrap(), "0o0\n");
    assert_eq!(to_string(&Octal(-448i32)).unwrap(), "-448\n");

    let options = serde_saphyr::ser_options! { quote_all: true };
    let yaml = to_string_with_options(&Hex(0xABu32), options).unwrap();
    assert_eq!(yaml, "0xab\n");
    assert_eq!(to_string(&Hex(0u8)).unwrap(), "0x0\n");
    assert_eq!(to_string(&Hex(-255i32)).unwrap(), "-255\n");
}

/// Check that `input` under `options` gives `expected` for all three types.
/// An expected value of `None` means all three reads must fail.
#[cfg(feature = "deserialize")]
fn check_input(input: &str, options: Options, expected: Option<u16>) {
    let plain = from_str_with_options::<u16>(input, options.clone());
    let octal = from_str_with_options::<Octal<u16>>(input, options.clone());
    let hex = from_str_with_options::<Hex<u16>>(input, options);
    assert_eq!(plain.ok(), expected, "u16: {input:?}");
    assert_eq!(octal.ok(), expected.map(Octal), "Octal: {input:?}");
    assert_eq!(hex.ok(), expected.map(Hex), "Hex: {input:?}");
}

#[cfg(feature = "deserialize")]
#[test]
fn both_wrappers_read_ordinary_integer_spellings() {
    check_input("440", Options::default(), Some(0o670));
    for input in [
        "448",
        "0o700",
        "0x1C0",
        "0b111000000",
        "0O700",
        "0X1C0",
        "0o7_00",
        "0x1_c0",
        "+0o700",
        "!!int 448",
        "!other 448",
    ] {
        check_input(input, Options::default(), Some(448));
    }
    for input in ["!!int '0o7 '", "!!int |\n  0o7\n"] {
        let n = from_str::<u32>(input).unwrap();
        assert_eq!(n, 7);
        assert_eq!(from_str::<Octal<u32>>(input).unwrap(), Octal(n));
        assert_eq!(from_str::<Hex<u32>>(input).unwrap(), Hex(n));
    }
    for input in [
        "0o",
        "0o8",
        "0o+7",
        "0o7.0",
        "0x",
        "0xG",
        "0x+1",
        "-0xff",
        "null",
        "true",
        "[]",
        "{}",
        "'0o7'",
        "!!str 0xff",
        "! 0o7",
        "!other '0xff'",
    ] {
        check_input(input, Options::default(), None);
    }
    assert_eq!(from_str::<Octal<i8>>("-1").unwrap(), Octal(-1));
    assert_eq!(from_str::<Hex<i8>>("-0o10").unwrap(), Hex(-8));
}

#[cfg(feature = "deserialize")]
#[test]
fn legacy_octal_is_opt_in_for_both_wrappers() {
    check_input("0700", Options::default(), None);
    let legacy = options! { legacy_octal_numbers: true };
    check_input("0700", legacy.clone(), Some(448));
    check_input("0789", legacy.clone(), None);
    check_input("0o_7", legacy, Some(7));
    let strings = options! { legacy_octal_numbers: true, leading_zero_numbers_as_strings: true };
    check_input("0700", strings, None);
}

#[cfg(feature = "deserialize")]
#[test]
fn both_wrappers_honor_integer_options() {
    let strict = options! { lowercase_radix_prefixes_only: true, allow_numeric_underscores: false };
    check_input("0XFF", strict.clone(), None);
    check_input("0o7_0", strict, None);
    let coerce = options! { coerce_quoted_scalars: true };
    check_input("'0xff'", coerce.clone(), Some(255));
    check_input("|-\n  0o7\n", coerce.clone(), Some(7));
    check_input("!other '0o7'", coerce.clone(), None);
    check_input("!!str 0o7", coerce, None);
}

#[cfg(feature = "deserialize")]
#[test]
fn accepts_octal_integers_and_checks_the_target_range() {
    assert_eq!(from_str::<Octal<u8>>("0o00377").unwrap(), Octal(255));
    assert_eq!(from_str::<Octal<i8>>("!!int 0o177").unwrap(), Octal(127));
    assert_eq!(from_str::<Octal<u8>>("!!int '0o7'").unwrap(), Octal(7));
    assert!(from_str::<Octal<i8>>("0o200").is_err());
    assert!(from_str::<Octal<u8>>("0o400").is_err());
    let overflow = format!("{:#o}0", u128::MAX);
    assert!(from_str::<Octal<u128>>(&overflow).is_err());
}

#[cfg(feature = "deserialize")]
#[test]
fn accepts_hex_integers_and_checks_the_target_range() {
    assert_eq!(from_str::<Hex<u8>>("0x00aF").unwrap(), Hex(175));
    assert_eq!(from_str::<Hex<i8>>("!!int '0x7F'").unwrap(), Hex(127));
    assert!(from_str::<Hex<i8>>("0x80").is_err());
    assert!(from_str::<Hex<u8>>("0x100").is_err());
    let overflow = format!("{:#x}0", u128::MAX);
    assert!(from_str::<Hex<u128>>(&overflow).is_err());
}

#[cfg(feature = "deserialize")]
#[test]
fn application_tags_on_plain_integers_respect_tag_policy() {
    use serde_saphyr::TagPolicy;

    assert_eq!(from_str::<Octal<u8>>("!other 0o7").unwrap(), Octal(7));
    assert_eq!(from_str::<Hex<u8>>("!other 0xff").unwrap(), Hex(255));

    let strict = options! { tag_policy: TagPolicy::RejectUnsupported };
    assert!(from_str_with_options::<Octal<u8>>("!other 0o7", strict).is_err());
    let reject = options! { tag_policy: TagPolicy::Reject };
    assert!(from_str_with_options::<Hex<u8>>("!other 0xff", reject).is_err());
}

#[cfg(feature = "properties")]
#[test]
fn compose_checks_the_source_tag_and_the_expanded_digits() {
    use serde_saphyr::PropertySyntax;
    use std::collections::HashMap;

    for syntax in [
        PropertySyntax::DockerCompose,
        PropertySyntax::DockerComposeWithNulls,
    ] {
        let opts = |value: &str| {
            let vars = HashMap::from([("N".to_owned(), value.to_owned())]);
            let options = options! { property_syntax: syntax };
            options.with_properties(vars)
        };
        let octal = |input, value| from_str_with_options::<Octal<u32>>(input, opts(value));
        let hex = |input, value| from_str_with_options::<Hex<u32>>(input, opts(value));

        let n = from_str_with_options::<u32>("$N", opts("0o7\n")).unwrap();
        assert_eq!(n, 7);
        assert_eq!(octal("$N", "0o7\n").unwrap(), Octal(n));
        assert_eq!(hex("$N", "0o7\n").unwrap(), Hex(n));
        assert_eq!(octal("$N", "0o755").unwrap(), Octal(0o755));
        assert_eq!(octal("$N", "493").unwrap(), Octal(493));
        assert_eq!(octal("!other $N", "0o755").unwrap(), Octal(0o755));
        assert!(octal("! $N", "0o755").is_err());
        assert_eq!(hex("$N", "0xAf").unwrap(), Hex(0xaf));
        assert_eq!(hex("$N", "175").unwrap(), Hex(175));
        assert_eq!(hex("!other $N", "0xAf").unwrap(), Hex(0xaf));
        assert!(hex("!!str $N", "0xAf").is_err());
    }
}

#[cfg(feature = "deserialize")]
#[test]
fn invalid_spelling_and_overflow_point_to_the_scalar() {
    for input in ["- 0o7\n- 0o8\n", "- 0o7\n- 0o400\n"] {
        let err = from_str::<Vec<Octal<u8>>>(input).unwrap_err();
        let location = err.location().unwrap();
        assert_eq!((location.line(), location.column()), (2, 3));
    }
}

#[cfg(all(feature = "serialize", feature = "deserialize"))]
mod round_trip {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Serialize};
    use serde_saphyr::{FlowMap, FlowSeq, Tagged};

    use super::*;

    #[test]
    fn bincode_preserves_integer_width_and_signedness() {
        use bincode::Options as _;

        type Record = (Octal<u32>, u32, u32, Hex<i32>);
        let record: Record = (Octal(0o700), 1000, 1001, Hex(448));
        let plain = (0o700u32, 1000u32, 1001u32, 448i32);

        // Widening the mode shifts the two IDs in a fixed-width record.
        let bytes = bincode::serialize(&record).unwrap();
        assert_eq!(bytes, bincode::serialize(&plain).unwrap());
        assert_eq!(bincode::deserialize::<Record>(&bytes).unwrap(), record);

        // Signed varints use ZigZag even for positive values.
        let varint = bincode::DefaultOptions::new();
        let bytes = varint.serialize(&record).unwrap();
        assert_eq!(bytes, varint.serialize(&plain).unwrap());
        assert_eq!(varint.deserialize::<Record>(&bytes).unwrap(), record);
    }

    #[test]
    fn nonnegative_signed_keys_and_values_keep_their_prefixes() {
        let map = BTreeMap::from([(Hex(255i16), Octal(448i32))]);
        assert_eq!(to_string(&map).unwrap(), "0xff: 0o700\n");
    }

    #[test]
    fn all_primitive_integers_round_trip() {
        macro_rules! check {
            ($($ty:ty),+) => {
                $(
                    let pair = (Octal(<$ty>::MAX), Hex(<$ty>::MIN));
                    let yaml = to_string(&pair).unwrap();
                    assert_eq!(from_str::<(Octal<$ty>, Hex<$ty>)>(&yaml).unwrap(), pair);
                )+
            };
        }
        check!(
            u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize
        );
    }

    #[test]
    fn tagged_integers_preserve_the_tag_and_radix() {
        let mode = Tagged(Octal(0o700u32), Some("!mode".into()));
        let yaml = to_string(&mode).unwrap();
        assert_eq!(yaml, "!mode 0o700\n");
        assert_eq!(from_str::<Tagged<Octal<u32>>>(&yaml).unwrap(), mode);

        let mask = Tagged(Hex(0xffu8), Some("!mask".into()));
        let yaml = to_string(&mask).unwrap();
        assert_eq!(yaml, "!mask 0xff\n");
        assert_eq!(from_str::<Tagged<Hex<u8>>>(&yaml).unwrap(), mask);
    }

    #[test]
    fn negative_keys_and_tagged_values_round_trip_in_decimal() {
        type Map = BTreeMap<Hex<i128>, Tagged<Octal<i128>>>;
        let min = i128::MIN;
        let map = Map::from([(Hex(min), Tagged(Octal(min), Some("!delta".into())))]);
        let pair = format!("{min}: !delta {min}");

        let block = to_string(&map).unwrap();
        assert_eq!(block, format!("{pair}\n"));
        assert_eq!(from_str::<Map>(&block).unwrap(), map);

        let flow = to_string(&FlowMap(&map)).unwrap();
        assert_eq!(flow.trim(), format!("{{{pair}}}"));
        assert_eq!(from_str::<Map>(&flow).unwrap(), map);
    }

    #[test]
    fn optional_unix_permissions_are_local_to_the_field() {
        #[derive(Debug, Deserialize, PartialEq, Serialize)]
        struct Settings {
            mode: Option<Octal<u32>>,
            count: u32,
        }

        let yaml = "mode: 0o700\ncount: 448\n";
        let settings: Settings = from_str(yaml).unwrap();
        assert_eq!(settings.mode, Some(Octal(448)));
        assert_eq!(to_string(&settings).unwrap(), yaml);
        let decimal: Settings = from_str("mode: 448\ncount: 448").unwrap();
        assert_eq!(decimal, settings);
        let unset: Settings = from_str("mode: null\ncount: 0").unwrap();
        assert_eq!(unset.mode, None);
        assert_eq!(to_string(&unset).unwrap(), "mode: null\ncount: 0\n");
    }

    #[test]
    fn map_keys_and_values_keep_all_128_bits() {
        type Map = BTreeMap<Octal<u128>, Octal<u16>>;
        let map = Map::from([(Octal(u128::MAX), Octal(0o644))]);
        let pair = format!("{:#o}: 0o644", u128::MAX);
        let block = to_string(&map).unwrap();
        assert_eq!(block, format!("{pair}\n"));
        assert_eq!(from_str::<Map>(&block).unwrap(), map);
        let flow = to_string(&FlowMap(&map)).unwrap();
        assert_eq!(flow.trim(), format!("{{{pair}}}"));
        assert_eq!(from_str::<Map>(&flow).unwrap(), map);
        let decimal: Map = from_str("448: 0o644").unwrap();
        assert_eq!(to_string(&decimal).unwrap(), "0o700: 0o644\n");
    }

    #[test]
    fn hex_keys_and_octal_values_use_their_own_radix() {
        type Map = BTreeMap<Hex<u128>, Octal<u16>>;
        let map = Map::from([(Hex(u128::MAX), Octal(0o644))]);
        let yaml = "{0xffffffffffffffffffffffffffffffff: 0o644}";
        assert_eq!(from_str::<Map>(yaml).unwrap(), map);
        assert_eq!(to_string(&FlowMap(&map)).unwrap().trim(), yaml);
        let mixed: Map = from_str("0o377: 0x1a4").unwrap();
        assert_eq!(from_str::<Map>("255: 0o644").unwrap(), mixed);
        assert_eq!(to_string(&mixed).unwrap(), "0xff: 0o644\n");
    }

    #[test]
    fn aliases_and_flow_sequences_preserve_octal_values() {
        let modes: Vec<Octal<i32>> = from_str("[&mode 0o755, *mode]").unwrap();
        assert_eq!(modes, [Octal(0o755), Octal(0o755)]);
        let yaml = to_string(&FlowSeq(modes)).unwrap();
        assert_eq!(yaml.trim(), "[0o755, 0o755]");
    }
}
