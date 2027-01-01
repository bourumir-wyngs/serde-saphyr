use serde_saphyr::{Hex, Octal};
#[cfg(feature = "deserialize")]
use serde_saphyr::{from_str, from_str_with_options, options};
#[cfg(feature = "serialize")]
use serde_saphyr::{to_string, to_string_with_options};

#[cfg(feature = "serialize")]
#[test]
fn prefixed_integers_stay_plain_even_when_strings_are_quoted() {
    let options = serde_saphyr::ser_options! { quote_all: true };
    let yaml = to_string_with_options(&Octal(0o700u32), options).unwrap();
    assert_eq!(yaml, "0o700\n");
    assert_eq!(to_string(&448u32).unwrap(), "448\n");
    assert_eq!(to_string(&Octal(0u8)).unwrap(), "0o0\n");
    assert!(to_string(&Octal(-1i32)).is_err());

    let options = serde_saphyr::ser_options! { quote_all: true };
    let yaml = to_string_with_options(&Hex(0xABu32), options).unwrap();
    assert_eq!(yaml, "0xab\n");
    assert_eq!(to_string(&Hex(0u8)).unwrap(), "0x0\n");
    assert!(to_string(&Hex(-1i32)).is_err());
}

#[cfg(feature = "deserialize")]
#[test]
fn requires_yaml_octal_even_with_permissive_options() {
    for input in [
        // Other integer spellings.
        "448",
        "700",
        "0700",
        "0",
        "0O700",
        "0x1C0",
        "0b111",
        // Invalid octal syntax.
        "0o",
        "0o8",
        "0o_7",
        "0o7_0",
        "+0o7",
        "-0o7",
        "0o+7",
        "0o7.0",
        // Different types and explicit tags.
        "null",
        "true",
        "[]",
        "{}",
        "'0o7'",
        "\"0o7\"",
        "|-\n  0o7\n",
        "!!str 0o7",
        "! 0o7",
        "!other '0o7'",
        "!other 7",
        "!!int 7",
    ] {
        let options = options! { legacy_octal_numbers: true, coerce_quoted_scalars: true };
        assert!(
            from_str_with_options::<Octal<u32>>(input, options).is_err(),
            "accepted {input:?}"
        );
    }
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
fn hex_requires_lowercase_prefix_and_accepts_either_digit_case() {
    assert_eq!(from_str::<Hex<u8>>("0x00aF").unwrap(), Hex(175));
    assert_eq!(from_str::<Hex<i8>>("!!int '0x7F'").unwrap(), Hex(127));
    assert!(from_str::<Hex<i8>>("0x80").is_err());
    assert!(from_str::<Hex<u8>>("0x100").is_err());
    let overflow = format!("{:#x}0", u128::MAX);
    assert!(from_str::<Hex<u128>>(&overflow).is_err());

    for input in [
        "255",
        "0o377",
        "0XFF",
        "0x",
        "0xG",
        "0xF_F",
        "0x+1",
        "+0xff",
        "-0xff",
        "'0xff'",
        "!!str 0xff",
        "! 0xff",
        "!other '0xff'",
        "!other 255",
    ] {
        let options = options! { coerce_quoted_scalars: true };
        assert!(
            from_str_with_options::<Hex<u32>>(input, options).is_err(),
            "accepted {input:?}"
        );
    }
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

        assert_eq!(octal("$N", "0o755").unwrap(), Octal(0o755));
        assert!(octal("$N", "493").is_err());
        assert_eq!(octal("!other $N", "0o755").unwrap(), Octal(0o755));
        assert!(octal("! $N", "0o755").is_err());
        assert_eq!(hex("$N", "0xAf").unwrap(), Hex(0xaf));
        assert!(hex("$N", "175").is_err());
        assert_eq!(hex("!other $N", "0xAf").unwrap(), Hex(0xaf));
        assert!(hex("!!str $N", "0xAf").is_err());
    }
}

#[cfg(feature = "deserialize")]
#[test]
fn invalid_spelling_and_overflow_point_to_the_scalar() {
    for input in ["- 0o7\n- 448\n", "- 0o7\n- 0o400\n"] {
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
        assert!(from_str::<Settings>("mode: 448\ncount: 448").is_err());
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
        assert!(from_str::<Map>("448: 0o644").is_err());
    }

    #[test]
    fn hex_keys_and_octal_values_use_their_own_radix() {
        type Map = BTreeMap<Hex<u128>, Octal<u16>>;
        let map = Map::from([(Hex(u128::MAX), Octal(0o644))]);
        let yaml = "{0xffffffffffffffffffffffffffffffff: 0o644}";
        assert_eq!(from_str::<Map>(yaml).unwrap(), map);
        assert_eq!(to_string(&FlowMap(&map)).unwrap().trim(), yaml);
        assert!(from_str::<Map>("255: 0o644").is_err());
    }

    #[test]
    fn aliases_and_flow_sequences_preserve_octal_values() {
        let modes: Vec<Octal<i32>> = from_str("[&mode 0o755, *mode]").unwrap();
        assert_eq!(modes, [Octal(0o755), Octal(0o755)]);
        let yaml = to_string(&FlowSeq(modes)).unwrap();
        assert_eq!(yaml.trim(), "[0o755, 0o755]");
    }
}
