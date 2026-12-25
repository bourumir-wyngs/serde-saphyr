#![cfg(feature = "deserialize")]

use serde::{Deserialize, de::DeserializeOwned};
use serde_saphyr::{
    NonFiniteFloatPolicy, from_reader_with_options, from_slice_with_options, from_str,
    from_str_with_options, options,
};
use std::collections::BTreeMap;
use std::fmt::Debug;

fn assert_coerces<T: DeserializeOwned + PartialEq + Debug>(yaml: &str, expected: T) {
    assert!(from_str::<T>(yaml).is_err(), "{yaml}");
    assert_eq!(
        from_str_with_options::<T>(yaml, options! { coerce_quoted_scalars: true }).unwrap(),
        expected,
        "{yaml}"
    );
}

#[test]
fn direct_numeric_and_boolean_targets_are_opt_in() {
    assert_coerces("\"-12\"", -12_i8);
    assert_coerces("'-12'", -12_i16);
    assert_coerces("\"-12\"", -12_i32);
    assert_coerces("\"-12\"", -12_i64);
    assert_coerces("\"-12\"", -12_i128);
    assert_coerces("'12'", 12_u8);
    assert_coerces("\"8080\"", 8080_u16);
    assert_coerces("\"12\"", 12_u32);
    assert_coerces("\"12\"", 12_u64);
    assert_coerces("\"12\"", 12_u128);
    assert_coerces("\"1.25\"", 1.25_f32);
    assert_coerces("'1.25'", 1.25_f64);
    assert_coerces("\"true\"", true);
    assert_coerces("'false'", false);
    assert_coerces("|-\n  42\n", 42_u16);
    assert_coerces(">-\n  true\n", true);
}

#[test]
fn helm_settings_work_through_string_slice_reader_and_alias_replay() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Config {
        port: u16,
        copy: u16,
        enabled: bool,
    }

    let yaml = "port: &port \"8080\"\ncopy: *port\nenabled: \"true\"\n";
    let opts = options! {
        coerce_quoted_scalars: true,
        strict_booleans: true,
    };
    let expected = Config {
        port: 8080,
        copy: 8080,
        enabled: true,
    };
    assert!(from_str::<Config>(yaml).is_err());
    assert_eq!(
        from_str_with_options::<Config>(yaml, opts.clone()).unwrap(),
        expected
    );
    assert_eq!(
        from_slice_with_options::<Config>(yaml.as_bytes(), opts.clone()).unwrap(),
        expected
    );
    let actual: Config = from_reader_with_options(yaml.as_bytes(), opts).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn typed_mapping_keys_can_be_coerced() {
    assert_coerces("'8080': true", BTreeMap::from([(8080_u16, true)]));
}

#[test]
fn explicit_tags_and_generic_string_inference_are_unchanged() {
    let opts = options! { coerce_quoted_scalars: true };
    for yaml in ["!!str \"8080\"", "! '8080'", "!custom \"8080\""] {
        assert!(
            from_str_with_options::<u16>(yaml, opts.clone()).is_err(),
            "{yaml}"
        );
    }
    assert!(from_str_with_options::<bool>("!!str \"true\"", opts.clone()).is_err());
    assert_eq!(
        from_str_with_options::<u16>("!!int \"8080\"", opts.clone()).unwrap(),
        8080
    );
    assert!(from_str_with_options::<bool>("!!bool 'true'", opts.clone()).unwrap());
    assert_eq!(
        from_str_with_options::<String>("\"8080\"", opts.clone()).unwrap(),
        "8080"
    );
    let yaml = "[\"8080\", 'true', \"null\"]";
    let value: serde_json::Value = from_str_with_options(yaml, opts.clone()).unwrap();
    assert_eq!(value, serde_json::json!(["8080", "true", "null"]));

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum Scalar {
        Number(u16),
        Text(String),
    }
    assert_eq!(
        from_str_with_options::<Scalar>("\"8080\"", opts).unwrap(),
        Scalar::Text("8080".into())
    );
}

#[test]
fn coercion_respects_existing_validation_policies() {
    let opts = options! {
        coerce_quoted_scalars: true,
        strict_booleans: true,
        allow_numeric_underscores: false,
        lowercase_radix_prefixes_only: true,
        non_finite_float_policy: NonFiniteFloatPolicy::Strict,
    };
    for yaml in [
        "\"65536\"",
        "\"-1\"",
        "\"1_000\"",
        "\"0XFF\"",
        "\"invalid\"",
    ] {
        assert!(
            from_str_with_options::<u16>(yaml, opts.clone()).is_err(),
            "{yaml}"
        );
    }
    assert!(from_str_with_options::<bool>("\"yes\"", opts.clone()).is_err());
    assert!(from_str_with_options::<f64>("\".inf\"", opts.clone()).is_err());
    assert!(from_str_with_options::<f32>("\"1e-50\"", opts.clone()).is_err());
    assert!(from_str_with_options::<Option<u16>>("\"null\"", opts).is_err());

    assert_coerces("\"yes\"", true);
}
