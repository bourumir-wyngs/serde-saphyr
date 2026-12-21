#![cfg(feature = "deserialize")]

use rstest::rstest;
use serde::Deserialize;
use serde::de::{self, MapAccess, Visitor};
use serde_json::Value;
use serde_saphyr::{
    DefaultMessageFormatter, Error, MessageFormatter, NonFiniteFloatPolicy, Spanned, Tagged,
    UserMessageFormatter,
};
use std::collections::BTreeMap;
#[cfg(feature = "properties")]
use std::collections::HashMap;
use std::fmt;

const NON_FINITE_CASES: &[(&str, f64, &str)] = &[
    (".nan", f64::NAN, ".nan"),
    (".NaN", f64::NAN, ".nan"),
    (".NAN", f64::NAN, ".nan"),
    (".inf", f64::INFINITY, ".inf"),
    (".Inf", f64::INFINITY, ".inf"),
    (".INF", f64::INFINITY, ".inf"),
    ("+.INF", f64::INFINITY, ".inf"),
    ("-.inf", f64::NEG_INFINITY, "-.inf"),
    ("-.Inf", f64::NEG_INFINITY, "-.inf"),
    ("1e999", f64::INFINITY, ".inf"),
    ("9e400", f64::INFINITY, ".inf"),
    ("-1e999", f64::NEG_INFINITY, "-.inf"),
    (".5e999", f64::INFINITY, ".inf"),
    ("+.5e999", f64::INFINITY, ".inf"),
    ("-.5e999", f64::NEG_INFINITY, "-.inf"),
];

const POLICIES: [NonFiniteFloatPolicy; 3] = [
    NonFiniteFloatPolicy::Reject,
    NonFiniteFloatPolicy::PassThrough,
    NonFiniteFloatPolicy::AsString,
];

/// A float-capable typeless consumer, such as a YAML value or a shell's value enum.
#[derive(Debug)]
struct AnyFloat(f64);

impl<'de> Deserialize<'de> for AnyFloat {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FloatVisitor;

        impl Visitor<'_> for FloatVisitor {
            type Value = AnyFloat;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a floating point value")
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
                Ok(AnyFloat(value))
            }
        }

        deserializer.deserialize_any(FloatVisitor)
    }
}

fn assert_float(actual: f64, expected: f64, yaml: &str) {
    if expected.is_nan() {
        assert!(actual.is_nan(), "yaml: {yaml}, value: {actual}");
    } else {
        assert_eq!(actual, expected, "yaml: {yaml}");
    }
}

#[test]
fn default_rejects_non_finite_typeless_floats_even_for_float_capable_visitors() {
    for &(yaml, _, _) in NON_FINITE_CASES {
        for err in [
            serde_saphyr::from_str::<AnyFloat>(yaml).unwrap_err(),
            serde_saphyr::from_str::<Value>(yaml).unwrap_err(),
        ] {
            assert!(
                matches!(
                    err.without_snippet(),
                    serde_saphyr::Error::NonFiniteFloat { value, .. } if value == yaml
                ),
                "yaml: {yaml}, error: {err}"
            );
        }
    }
}

#[test]
fn unknown_struct_fields_accept_non_finite_floats() {
    #[derive(Deserialize)]
    struct Package {
        version: String,
    }

    let yaml = "custom_measurement: .nan\n\
                extra: [!!float .inf, {min: -.inf}, 1e999]\n\
                version: 1.2.3\n";
    let package: Package = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(package.version, "1.2.3");
}

#[test]
fn ignored_values_respect_stronger_float_policies() {
    let parse = |yaml: &str, policy| {
        serde_saphyr::from_str_with_options::<de::IgnoredAny>(yaml, opts_with_policy(policy))
    };

    for policy in [
        NonFiniteFloatPolicy::RejectAlways,
        NonFiniteFloatPolicy::Strict,
    ] {
        let err = parse("[{value: .inf}]", policy).unwrap_err();
        assert_non_finite_err(&err, ".inf");
    }
    let err = parse("[1e-400]", NonFiniteFloatPolicy::Strict).unwrap_err();
    assert_underflow_err(&err, "1e-400");
}

#[test]
fn ignored_anchor_does_not_relax_the_policy_for_a_retained_alias() {
    let opts = opts_with_policy(NonFiniteFloatPolicy::Reject);
    let result: Result<(de::IgnoredAny, Value), _> =
        serde_saphyr::from_str_with_options("[&x .nan, *x]", opts);
    assert_non_finite_err(alias_replay_error(&result.unwrap_err()), ".nan");
}

#[test]
fn pass_through_delivers_non_finite_typeless_floats_to_the_visitor() {
    let opts = serde_saphyr::options! {
        non_finite_float_policy: NonFiniteFloatPolicy::PassThrough,
    };
    for &(yaml, expected, _) in NON_FINITE_CASES {
        let value: AnyFloat = serde_saphyr::from_str_with_options(yaml, opts.clone()).unwrap();
        assert_float(value.0, expected, yaml);
    }
}

#[test]
fn pass_through_leaves_non_finite_handling_to_the_json_visitor() {
    // serde_json::Value accepts non-finite floats by converting them to null.
    // Reject remains the default to prevent this loss unless explicitly requested.
    let opts = serde_saphyr::options! {
        non_finite_float_policy: NonFiniteFloatPolicy::PassThrough,
    };
    for &(yaml, _, _) in NON_FINITE_CASES {
        let value: Value = serde_saphyr::from_str_with_options(yaml, opts.clone()).unwrap();
        assert_eq!(value, Value::Null, "yaml: {yaml}");
    }
}

#[test]
fn reject_policy_rejects_non_finite_spellings_and_overflow() {
    let opts = serde_saphyr::options! {
        non_finite_float_policy: NonFiniteFloatPolicy::Reject,
    };
    for &(literal, _, _) in NON_FINITE_CASES {
        let yaml = format!("x: {literal}");
        let err = serde_saphyr::from_str_with_options::<Value>(&yaml, opts.clone())
            .expect_err("Reject should reject non-finite typeless floats");
        assert!(
            matches!(
                err.without_snippet(),
                serde_saphyr::Error::NonFiniteFloat { value, .. } if value == literal
            ),
            "yaml: {yaml}, error: {err}"
        );
        let msg = err.to_string();
        assert!(msg.contains("non-finite float"), "unexpected error: {msg}");
        assert!(msg.contains(literal), "offending value missing: {msg}");
    }
}

#[test]
fn as_string_canonicalizes_non_finite_spellings_and_overflow() {
    let opts = serde_saphyr::options! {
        non_finite_float_policy: NonFiniteFloatPolicy::AsString,
    };
    for &(yaml, _, canonical) in NON_FINITE_CASES {
        let value: Value = serde_saphyr::from_str_with_options(yaml, opts.clone()).unwrap();
        assert_eq!(value, Value::String(canonical.to_owned()), "yaml: {yaml}");
    }
}

#[test]
fn explicit_float_tags_follow_typeless_non_finite_policy() {
    for (literal, expected, canonical) in [
        ("+.NaN", f64::NAN, ".nan"),
        ("+.INF", f64::INFINITY, ".inf"),
        ("-.inf", f64::NEG_INFINITY, "-.inf"),
        ("1e999", f64::INFINITY, ".inf"),
        ("-1e999", f64::NEG_INFINITY, "-.inf"),
    ] {
        for yaml in [
            format!("!!float {literal}"),
            format!("!!float '{literal}'"),
            format!("!!float \"{literal}\""),
            format!("!!float |-\n  {literal}\n"),
            format!("!!float >-\n  {literal}\n"),
        ] {
            let opts = serde_saphyr::options! {
                non_finite_float_policy: NonFiniteFloatPolicy::PassThrough,
            };
            let value: AnyFloat = serde_saphyr::from_str_with_options(&yaml, opts).unwrap();
            assert_float(value.0, expected, &yaml);

            let opts = serde_saphyr::options! {
                non_finite_float_policy: NonFiniteFloatPolicy::Reject,
            };
            let err = serde_saphyr::from_str_with_options::<Value>(&yaml, opts).unwrap_err();
            assert!(
                matches!(
                    err.without_snippet(),
                    serde_saphyr::Error::NonFiniteFloat { value, .. } if value == literal
                ),
                "yaml: {yaml}, error: {err}"
            );

            let opts = serde_saphyr::options! {
                non_finite_float_policy: NonFiniteFloatPolicy::AsString,
            };
            let value: Value = serde_saphyr::from_str_with_options(&yaml, opts).unwrap();
            assert_eq!(value, Value::String(canonical.to_owned()), "yaml: {yaml}");
        }
    }
}

#[test]
fn policies_leave_finite_numbers_and_strings_alone() {
    for policy in POLICIES {
        let opts = serde_saphyr::options! {
            non_finite_float_policy: policy,
        };
        let value: Value = serde_saphyr::from_str_with_options("2.5", opts.clone()).unwrap();
        assert_eq!(value, Value::from(2.5));

        // A hostname must not be mistaken for an overflowing numeral.
        let value: Value =
            serde_saphyr::from_str_with_options("inf.example.com", opts.clone()).unwrap();
        assert_eq!(value, Value::String("inf.example.com".to_owned()));

        for literal in [".nan", "+.INF", "-.inf", "1e999", ".5e999"] {
            for yaml in [
                format!("'{literal}'"),
                format!("\"{literal}\""),
                format!("|-\n  {literal}\n"),
                format!(">-\n  {literal}\n"),
                format!("!!str {literal}"),
            ] {
                let value: Value =
                    serde_saphyr::from_str_with_options(&yaml, opts.clone()).unwrap();
                assert_eq!(value, Value::String(literal.to_owned()), "yaml: {yaml}");
            }
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FloatOrString {
    Float(f64),
    String(String),
}

#[test]
fn pass_through_preserves_non_finite_floats_in_untagged_enums() {
    let opts = serde_saphyr::options! {
        non_finite_float_policy: NonFiniteFloatPolicy::PassThrough,
    };
    for &(yaml, expected, _) in NON_FINITE_CASES {
        let value: FloatOrString = serde_saphyr::from_str_with_options(yaml, opts.clone()).unwrap();
        let FloatOrString::Float(value) = value else {
            panic!("expected a float for {yaml}, got {value:?}");
        };
        assert_float(value, expected, yaml);
    }

    let value: FloatOrString = serde_saphyr::from_str_with_options("'.nan'", opts).unwrap();
    assert!(matches!(value, FloatOrString::String(value) if value == ".nan"));
}

#[test]
fn pass_through_preserves_non_finite_floats_in_flattened_maps() {
    #[derive(Debug, Deserialize)]
    struct Flattened {
        #[serde(flatten)]
        values: BTreeMap<String, f64>,
    }

    let opts = serde_saphyr::options! {
        non_finite_float_policy: NonFiniteFloatPolicy::PassThrough,
    };
    let value: Flattened =
        serde_saphyr::from_str_with_options("nan: .nan\npositive: .inf\nnegative: -.inf\n", opts)
            .unwrap();
    assert!(value.values["nan"].is_nan());
    assert_eq!(value.values["positive"], f64::INFINITY);
    assert_eq!(value.values["negative"], f64::NEG_INFINITY);
}

#[test]
fn pass_through_preserves_non_finite_aliases_from_reader_and_slice() {
    let yaml = b"[&value .nan, *value, &negative -.inf, *negative]";
    let opts = serde_saphyr::options! {
        non_finite_float_policy: NonFiniteFloatPolicy::PassThrough,
    };
    let reader_values: Vec<AnyFloat> =
        serde_saphyr::from_reader_with_options(&yaml[..], opts.clone()).unwrap();
    let slice_values: Vec<AnyFloat> = serde_saphyr::from_slice_with_options(yaml, opts).unwrap();
    for values in [reader_values, slice_values] {
        assert_eq!(values.len(), 4);
        assert!(values[0].0.is_nan());
        assert!(values[1].0.is_nan());
        assert_eq!(values[2].0, f64::NEG_INFINITY);
        assert_eq!(values[3].0, f64::NEG_INFINITY);
    }
}

#[test]
fn policies_do_not_affect_concrete_float_targets() {
    // These policies govern deserialize_any. Concrete float targets continue to
    // accept YAML non-finite spellings and reject overflowing decimal literals.
    for policy in POLICIES {
        let opts = serde_saphyr::options! {
            non_finite_float_policy: policy,
        };
        for (yaml, expected) in [
            (".nan", f64::NAN),
            (".inf", f64::INFINITY),
            ("-.inf", f64::NEG_INFINITY),
        ] {
            let value: f64 = serde_saphyr::from_str_with_options(yaml, opts.clone()).unwrap();
            assert_float(value, expected, yaml);
            let value: f32 = serde_saphyr::from_str_with_options(yaml, opts.clone()).unwrap();
            assert_float(f64::from(value), expected, yaml);
        }

        let err = serde_saphyr::from_str_with_options::<f64>("1e999", opts.clone())
            .expect_err("overflow remains invalid for a concrete f64 target");
        assert!(err.to_string().contains("invalid floating point"), "{err}");
        for yaml in ["1e999", "1e40"] {
            let err = serde_saphyr::from_str_with_options::<f32>(yaml, opts.clone())
                .expect_err("overflow remains invalid for a concrete f32 target");
            assert!(err.to_string().contains("invalid floating point"), "{err}");
        }
    }
}

#[cfg(feature = "properties")]
#[test]
fn reject_policy_reports_raw_interpolated_scalar() {
    let mut props = HashMap::new();
    props.insert("TIMEOUT".to_string(), "1e999".to_string());

    let opts = serde_saphyr::options! {
        non_finite_float_policy: NonFiniteFloatPolicy::Reject,
    }
    .with_properties(props);

    let err = serde_saphyr::from_str_with_options::<Value>("${TIMEOUT}\n", opts)
        .expect_err("resolved overflowing literal should error");

    let msg = err.to_string();
    assert!(msg.contains("${TIMEOUT}"), "raw scalar missing: {msg}");
    assert!(!msg.contains("1e999"), "resolved value leaked: {msg}");
}

const ALL_POLICIES: [NonFiniteFloatPolicy; 6] = [
    NonFiniteFloatPolicy::Default,
    NonFiniteFloatPolicy::PassThrough,
    NonFiniteFloatPolicy::Reject,
    NonFiniteFloatPolicy::AsString,
    NonFiniteFloatPolicy::RejectAlways,
    NonFiniteFloatPolicy::Strict,
];

const ALL_YAML_NON_FINITE_SPELLINGS: &[&str] = &[
    ".inf", ".Inf", ".INF", "+.inf", "+.Inf", "+.INF", "-.inf", "-.Inf", "-.INF", ".nan", ".NaN",
    ".NAN",
];

const SIGNED_NAN_SPELLINGS: &[&str] = &["+.nan", "+.NaN", "+.NAN", "-.nan", "-.NaN", "-.NAN"];

const LITERAL_ZERO_FLOAT_INPUTS: &[&str] = &[
    "0",
    "-0",
    "+0",
    "0.0",
    "-0.0",
    "+0.0",
    ".0",
    "0.",
    "0e10",
    "0e-400",
    "0.000e-5",
    "-0.000E+999",
    "0x0",
    "-0x0",
    "+0X0",
    "0o0",
    "-0o0",
    "0b0",
    "-0b0",
    "0x0_0",
    "0o0_0",
    "0b0_0",
];

const F64_UNDERFLOW_INPUTS: &[&str] = &[
    "1e-400",
    "-1e-400",
    "+1e-400",
    "0.0001e-350",
    ".1e-400",
    "1.e-400",
    "1e-324",
    "2.4e-324",
];

const F32_ONLY_UNDERFLOW_INPUTS: &[&str] = &["1e-50", "-1e-50", "+1e-50", "1e-46", "5e-46"];

const F64_SUBNORMAL_INPUTS: &[&str] = &["1e-320", "-1e-320", "5e-324", "2.5e-324"];

const F32_SUBNORMAL_INPUTS: &[&str] = &["1e-40", "-1e-40", "1.4e-45", "1e-45"];

fn opts_with_policy(policy: NonFiniteFloatPolicy) -> serde_saphyr::Options {
    serde_saphyr::options! {
        non_finite_float_policy: policy,
    }
}

fn assert_non_finite_err(err: &Error, expected_value: &str) {
    assert!(
        matches!(
            err.without_snippet(),
            Error::NonFiniteFloat { value, .. } if value == expected_value
        ),
        "expected NonFiniteFloat({expected_value:?}), got: {err}"
    );
}

fn assert_underflow_err(err: &Error, expected_value: &str) {
    assert!(
        matches!(
            err.without_snippet(),
            Error::FloatUnderflow { value, .. } if value == expected_value
        ),
        "expected FloatUnderflow({expected_value:?}), got: {err}"
    );
}

#[derive(Debug)]
struct FloatKeyMap<K>(Vec<(K, String)>);

impl<'de, K: Deserialize<'de>> Deserialize<'de> for FloatKeyMap<K> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FloatKeyMapVisitor<K>(std::marker::PhantomData<K>);

        impl<'de, K: Deserialize<'de>> Visitor<'de> for FloatKeyMapVisitor<K> {
            type Value = FloatKeyMap<K>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map with float keys")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some((k, v)) = map.next_entry::<K, String>()? {
                    entries.push((k, v));
                }
                Ok(FloatKeyMap(entries))
            }
        }

        deserializer.deserialize_map(FloatKeyMapVisitor(std::marker::PhantomData))
    }
}

#[rstest]
#[case::default(NonFiniteFloatPolicy::Default, false, true)]
#[case::pass_through(NonFiniteFloatPolicy::PassThrough, false, false)]
#[case::reject(NonFiniteFloatPolicy::Reject, false, true)]
#[case::as_string(NonFiniteFloatPolicy::AsString, false, false)]
#[case::reject_always(NonFiniteFloatPolicy::RejectAlways, true, true)]
#[case::strict(NonFiniteFloatPolicy::Strict, true, true)]
fn non_finite_policy_matrix_across_targets(
    #[case] policy: NonFiniteFloatPolicy,
    #[case] rejects_typed: bool,
    #[case] rejects_any: bool,
) {
    let opts = opts_with_policy(policy);
    for &literal in ALL_YAML_NON_FINITE_SPELLINGS {
        let f64_res: Result<f64, _> = serde_saphyr::from_str_with_options(literal, opts.clone());
        let f32_res: Result<f32, _> = serde_saphyr::from_str_with_options(literal, opts.clone());
        let opt_f64_res: Result<Option<f64>, _> =
            serde_saphyr::from_str_with_options(literal, opts.clone());
        let opt_f32_res: Result<Option<f32>, _> =
            serde_saphyr::from_str_with_options(literal, opts.clone());

        if rejects_typed {
            assert_non_finite_err(&f64_res.unwrap_err(), literal);
            assert_non_finite_err(&f32_res.unwrap_err(), literal);
            assert_non_finite_err(&opt_f64_res.unwrap_err(), literal);
            assert_non_finite_err(&opt_f32_res.unwrap_err(), literal);
        } else {
            assert!(!f64_res.unwrap().is_finite(), "{policy:?} {literal}");
            assert!(!f32_res.unwrap().is_finite(), "{policy:?} {literal}");
            assert!(
                !opt_f64_res.unwrap().unwrap().is_finite(),
                "{policy:?} {literal}"
            );
            assert!(
                !opt_f32_res.unwrap().unwrap().is_finite(),
                "{policy:?} {literal}"
            );
        }

        let any_res: Result<Value, _> = serde_saphyr::from_str_with_options(literal, opts.clone());
        let any_float_res: Result<AnyFloat, _> =
            serde_saphyr::from_str_with_options(literal, opts.clone());
        if rejects_any {
            assert_non_finite_err(&any_res.unwrap_err(), literal);
            assert_non_finite_err(&any_float_res.unwrap_err(), literal);
        } else {
            assert!(any_res.is_ok(), "{policy:?} {literal}: {any_res:?}");
            if policy == NonFiniteFloatPolicy::PassThrough {
                assert!(!any_float_res.unwrap().0.is_finite());
            }
        }
    }
}

#[rstest]
#[case::default(NonFiniteFloatPolicy::Default, false, true)]
#[case::pass_through(NonFiniteFloatPolicy::PassThrough, false, false)]
#[case::reject(NonFiniteFloatPolicy::Reject, false, true)]
#[case::as_string(NonFiniteFloatPolicy::AsString, false, false)]
#[case::reject_always(NonFiniteFloatPolicy::RejectAlways, true, true)]
#[case::strict(NonFiniteFloatPolicy::Strict, true, true)]
fn signed_nan_policy_matrix_across_targets(
    #[case] policy: NonFiniteFloatPolicy,
    #[case] rejects_typed: bool,
    #[case] rejects_tagged_any: bool,
) {
    let opts = opts_with_policy(policy);
    for &literal in SIGNED_NAN_SPELLINGS {
        // Plain signed NaN always infers as string in deserialize_any.
        let any_val: Value = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
        assert_eq!(any_val, Value::String(literal.to_owned()));

        // Direct f64/f32 and explicit !!float parse signed NaN as float.
        for yaml in [literal.to_owned(), format!("!!float {literal}")] {
            let f64_res: Result<f64, _> = serde_saphyr::from_str_with_options(&yaml, opts.clone());
            let f32_res: Result<f32, _> = serde_saphyr::from_str_with_options(&yaml, opts.clone());
            if rejects_typed {
                assert_non_finite_err(&f64_res.unwrap_err(), literal);
                assert_non_finite_err(&f32_res.unwrap_err(), literal);
            } else {
                assert!(f64_res.unwrap().is_nan(), "{policy:?} {yaml}");
                assert!(f32_res.unwrap().is_nan(), "{policy:?} {yaml}");
            }
        }

        let tagged_yaml = format!("!!float {literal}");
        let tagged_any: Result<Value, _> =
            serde_saphyr::from_str_with_options(&tagged_yaml, opts.clone());
        if rejects_tagged_any {
            assert_non_finite_err(&tagged_any.unwrap_err(), literal);
        } else {
            assert!(tagged_any.is_ok(), "{policy:?} {tagged_yaml}");
        }
    }
}

#[rstest]
#[case::default(NonFiniteFloatPolicy::Default, false)]
#[case::pass_through(NonFiniteFloatPolicy::PassThrough, false)]
#[case::reject(NonFiniteFloatPolicy::Reject, false)]
#[case::as_string(NonFiniteFloatPolicy::AsString, false)]
#[case::reject_always(NonFiniteFloatPolicy::RejectAlways, false)]
#[case::strict(NonFiniteFloatPolicy::Strict, true)]
fn underflow_policy_matrix_across_targets(
    #[case] policy: NonFiniteFloatPolicy,
    #[case] rejects_underflow: bool,
) {
    let opts = opts_with_policy(policy);
    let long_decimal = format!("0.{}1", "0".repeat(400));

    // Literals that underflow to zero in both f64 and f32.
    for literal in F64_UNDERFLOW_INPUTS
        .iter()
        .copied()
        .chain(std::iter::once(long_decimal.as_str()))
    {
        let f64_res: Result<f64, _> = serde_saphyr::from_str_with_options(literal, opts.clone());
        let f32_res: Result<f32, _> = serde_saphyr::from_str_with_options(literal, opts.clone());
        let opt_f64_res: Result<Option<f64>, _> =
            serde_saphyr::from_str_with_options(literal, opts.clone());
        let opt_f32_res: Result<Option<f32>, _> =
            serde_saphyr::from_str_with_options(literal, opts.clone());
        let any_res: Result<Value, _> = serde_saphyr::from_str_with_options(literal, opts.clone());
        let any_float_res: Result<AnyFloat, _> =
            serde_saphyr::from_str_with_options(literal, opts.clone());

        if rejects_underflow {
            assert_underflow_err(&f64_res.unwrap_err(), literal);
            assert_underflow_err(&f32_res.unwrap_err(), literal);
            assert_underflow_err(&opt_f64_res.unwrap_err(), literal);
            assert_underflow_err(&opt_f32_res.unwrap_err(), literal);
            assert_underflow_err(&any_res.unwrap_err(), literal);
            assert_underflow_err(&any_float_res.unwrap_err(), literal);
        } else {
            assert_eq!(f64_res.unwrap(), 0.0, "{policy:?} {literal}");
            assert_eq!(f32_res.unwrap(), 0.0, "{policy:?} {literal}");
            assert_eq!(opt_f64_res.unwrap(), Some(0.0), "{policy:?} {literal}");
            assert_eq!(opt_f32_res.unwrap(), Some(0.0), "{policy:?} {literal}");
            assert_eq!(any_res.unwrap().as_f64(), Some(0.0), "{policy:?} {literal}");
            assert_eq!(any_float_res.unwrap().0, 0.0, "{policy:?} {literal}");
        }
    }

    // Literals that are finite normal in f64 but underflow to zero in f32.
    for &literal in F32_ONLY_UNDERFLOW_INPUTS {
        let f64_val: f64 = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
        assert_ne!(f64_val, 0.0, "{policy:?} {literal}");
        let any_val: Value = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
        assert_ne!(any_val.as_f64().unwrap(), 0.0, "{policy:?} {literal}");

        let f32_res: Result<f32, _> = serde_saphyr::from_str_with_options(literal, opts.clone());
        let opt_f32_res: Result<Option<f32>, _> =
            serde_saphyr::from_str_with_options(literal, opts.clone());
        if rejects_underflow {
            assert_underflow_err(&f32_res.unwrap_err(), literal);
            assert_underflow_err(&opt_f32_res.unwrap_err(), literal);
        } else {
            assert_eq!(f32_res.unwrap(), 0.0, "{policy:?} {literal}");
            assert_eq!(opt_f32_res.unwrap(), Some(0.0), "{policy:?} {literal}");
        }
    }
}

#[test]
fn subnormals_literal_zeros_and_radix_integers_stay_accepted_under_all_policies() {
    for policy in ALL_POLICIES {
        let opts = opts_with_policy(policy);

        // f64 subnormals remain accepted for f64 and deserialize_any.
        for &literal in F64_SUBNORMAL_INPUTS {
            let f64_val: f64 = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
            assert!(f64_val.is_subnormal(), "{policy:?} {literal}");
            let any_val: AnyFloat =
                serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
            assert!(any_val.0.is_subnormal(), "{policy:?} {literal}");
        }

        // f32 subnormals remain accepted for f32.
        for &literal in F32_SUBNORMAL_INPUTS {
            let f32_val: f32 = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
            assert!(f32_val.is_subnormal(), "{policy:?} {literal}");
        }

        // Literal zeros in decimal, scientific, signed, radix, and underscored forms.
        for &literal in LITERAL_ZERO_FLOAT_INPUTS {
            let f64_val: f64 = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
            let f32_val: f32 = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
            assert_eq!(f64_val, 0.0, "{policy:?} {literal}");
            assert_eq!(f32_val, 0.0, "{policy:?} {literal}");
            if literal.starts_with('-') {
                assert!(f64_val.is_sign_negative(), "{policy:?} {literal}");
                assert!(f32_val.is_sign_negative(), "{policy:?} {literal}");
            }
            let any_val: Value =
                serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
            assert!(
                any_val.as_f64() == Some(0.0) || any_val.as_i64() == Some(0),
                "{policy:?} {literal}: {any_val:?}"
            );
        }

        // Legacy octal zero targeting floats.
        let legacy_opts = serde_saphyr::options! {
            legacy_octal_numbers: true,
            non_finite_float_policy: policy,
        };
        for literal in ["00", "-00", "0_0"] {
            let val: f64 =
                serde_saphyr::from_str_with_options(literal, legacy_opts.clone()).unwrap();
            assert_eq!(val, 0.0, "{policy:?} {literal}");
        }

        // Non-zero radix and underscored integers targeting floats.
        for (literal, expected) in [
            ("0x10", 16.0),
            ("-0x1_0", -16.0),
            ("0o20", 16.0),
            ("0b1010", 10.0),
            ("1_000", 1000.0),
        ] {
            let f64_val: f64 = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
            let f32_val: f32 = serde_saphyr::from_str_with_options(literal, opts.clone()).unwrap();
            assert_eq!(f64_val, expected, "{policy:?} {literal}");
            assert_eq!(f32_val, expected as f32, "{policy:?} {literal}");
        }

        // Null into Option<f64> / Option<f32> stays None.
        let opt64: Option<f64> = serde_saphyr::from_str_with_options("null", opts.clone()).unwrap();
        let opt32: Option<f32> = serde_saphyr::from_str_with_options("~", opts.clone()).unwrap();
        assert_eq!(opt64, None);
        assert_eq!(opt32, None);
    }
}

#[test]
fn explicit_float_tags_and_quoted_strings_under_reject_always_and_strict() {
    for policy in [
        NonFiniteFloatPolicy::RejectAlways,
        NonFiniteFloatPolicy::Strict,
    ] {
        let opts = opts_with_policy(policy);
        for literal in [".inf", "-.inf", ".nan", "+.NaN"] {
            for yaml in [
                format!("!!float {literal}"),
                format!("!!float '{literal}'"),
                format!("!!float \"{literal}\""),
                format!("!!float |-\n  {literal}\n"),
                format!("!!float >-\n  {literal}\n"),
            ] {
                assert_non_finite_err(
                    &serde_saphyr::from_str_with_options::<f64>(&yaml, opts.clone()).unwrap_err(),
                    literal,
                );
                assert_non_finite_err(
                    &serde_saphyr::from_str_with_options::<f32>(&yaml, opts.clone()).unwrap_err(),
                    literal,
                );
                assert_non_finite_err(
                    &serde_saphyr::from_str_with_options::<Value>(&yaml, opts.clone()).unwrap_err(),
                    literal,
                );
            }
        }

        // Untagged quoted and !!str scalars stay strings in deserialize_any.
        for literal in [".inf", "-.inf", ".nan", "1e-400", "1e-50"] {
            for yaml in [
                format!("'{literal}'"),
                format!("\"{literal}\""),
                format!("!!str {literal}"),
            ] {
                let value: Value =
                    serde_saphyr::from_str_with_options(&yaml, opts.clone()).unwrap();
                assert_eq!(value, Value::String(literal.to_owned()));
            }
        }

        // Overflowing literals remain rejected for typed f64/f32 and deserialize_any.
        assert!(serde_saphyr::from_str_with_options::<f64>("1e999", opts.clone()).is_err());
        assert!(serde_saphyr::from_str_with_options::<f32>("1e40", opts.clone()).is_err());
        assert_non_finite_err(
            &serde_saphyr::from_str_with_options::<Value>("1e999", opts.clone()).unwrap_err(),
            "1e999",
        );
    }

    // Explicit !!float underflow across styles under Strict.
    let strict = opts_with_policy(NonFiniteFloatPolicy::Strict);
    for (literal, yaml) in [
        ("1e-400", "!!float 1e-400"),
        ("1e-400", "!!float '1e-400'"),
        ("1e-400", "!!float \"1e-400\""),
        ("1e-400", "!!float |-\n  1e-400\n"),
        (" 1e-400 ", "!!float \" 1e-400 \""),
    ] {
        assert_underflow_err(
            &serde_saphyr::from_str_with_options::<f64>(yaml, strict.clone()).unwrap_err(),
            literal,
        );
        assert_underflow_err(
            &serde_saphyr::from_str_with_options::<f32>(yaml, strict.clone()).unwrap_err(),
            literal,
        );
        assert_underflow_err(
            &serde_saphyr::from_str_with_options::<Value>(yaml, strict.clone()).unwrap_err(),
            literal,
        );
    }
}

#[test]
fn composite_containers_enums_wrappers_and_map_keys() {
    #[derive(Debug, Deserialize)]
    struct Config {
        #[allow(dead_code)]
        wide: f64,
        #[allow(dead_code)]
        narrow: f32,
        #[allow(dead_code)]
        opt: Option<f64>,
    }

    #[derive(Debug, Deserialize)]
    enum TaggedEnum {
        F64(f64),
        F32(f32),
    }

    #[derive(Debug, Deserialize)]
    struct Flattened {
        #[serde(flatten)]
        #[allow(dead_code)]
        values: BTreeMap<String, f64>,
    }

    let reject_always = opts_with_policy(NonFiniteFloatPolicy::RejectAlways);
    let strict = opts_with_policy(NonFiniteFloatPolicy::Strict);

    // Struct fields.
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<Config>(
            "wide: .inf\nnarrow: 1.0\nopt: null\n",
            reject_always.clone(),
        )
        .unwrap_err(),
        ".inf",
    );
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<Config>(
            "wide: 1.0\nnarrow: -.inf\nopt: null\n",
            reject_always.clone(),
        )
        .unwrap_err(),
        "-.inf",
    );
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<Config>(
            "wide: 1.0\nnarrow: 1.0\nopt: .nan\n",
            reject_always.clone(),
        )
        .unwrap_err(),
        ".nan",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<Config>(
            "wide: 1.0\nnarrow: 1e-50\nopt: null\n",
            strict.clone(),
        )
        .unwrap_err(),
        "1e-50",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<Config>(
            "wide: 1.0\nnarrow: 1.0\nopt: 1e-400\n",
            strict.clone(),
        )
        .unwrap_err(),
        "1e-400",
    );

    // Sequences.
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<Vec<f64>>("[1.0, .inf]", reject_always.clone())
            .unwrap_err(),
        ".inf",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<Vec<f32>>("[1.0, 1e-50]", strict.clone())
            .unwrap_err(),
        "1e-50",
    );

    // Map values.
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<BTreeMap<String, f64>>(
            "a: 1.0\nb: .nan\n",
            reject_always.clone(),
        )
        .unwrap_err(),
        ".nan",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<BTreeMap<String, f32>>(
            "a: 1.0\nb: 1e-50\n",
            strict.clone(),
        )
        .unwrap_err(),
        "1e-50",
    );

    // Externally tagged enums.
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<TaggedEnum>("F64: .inf", reject_always.clone())
            .unwrap_err(),
        ".inf",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<TaggedEnum>("F32: 1e-50", strict.clone())
            .unwrap_err(),
        "1e-50",
    );
    assert!(matches!(
        serde_saphyr::from_str_with_options::<TaggedEnum>("F64: 1e-50", strict.clone()).unwrap(),
        TaggedEnum::F64(v) if v != 0.0
    ));
    assert!(matches!(
        serde_saphyr::from_str_with_options::<TaggedEnum>("F32: 1e-40", strict.clone()).unwrap(),
        TaggedEnum::F32(v) if v.is_subnormal()
    ));

    // Untagged enums and flattened maps (buffered via deserialize_any).
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<FloatOrString>(".inf", reject_always.clone())
            .unwrap_err(),
        ".inf",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<FloatOrString>("1e-400", strict.clone())
            .unwrap_err(),
        "1e-400",
    );
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<Flattened>("x: .nan\n", reject_always.clone())
            .unwrap_err(),
        ".nan",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<Flattened>("x: 1e-400\n", strict.clone())
            .unwrap_err(),
        "1e-400",
    );

    // Map keys targeting f64, f32, and typeless AnyFloat.
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<FloatKeyMap<f64>>(
            ".inf: a\n",
            reject_always.clone(),
        )
        .unwrap_err(),
        ".inf",
    );
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<FloatKeyMap<f32>>(
            "-.inf: a\n",
            reject_always.clone(),
        )
        .unwrap_err(),
        "-.inf",
    );
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<FloatKeyMap<AnyFloat>>(
            ".nan: a\n",
            reject_always.clone(),
        )
        .unwrap_err(),
        ".nan",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<FloatKeyMap<f64>>("1e-400: a\n", strict.clone())
            .unwrap_err(),
        "1e-400",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<FloatKeyMap<f32>>("1e-50: a\n", strict.clone())
            .unwrap_err(),
        "1e-50",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<FloatKeyMap<AnyFloat>>(
            "1e-400: a\n",
            strict.clone(),
        )
        .unwrap_err(),
        "1e-400",
    );
    let ok_keys: FloatKeyMap<f64> =
        serde_saphyr::from_str_with_options("0.0: zero\n1e-50: tiny\n", strict.clone()).unwrap();
    assert_eq!(ok_keys.0.len(), 2);

    // Wrapper types (Spanned, Tagged, and optionally Commented).
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<Spanned<f64>>(".inf", reject_always.clone())
            .unwrap_err(),
        ".inf",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<Spanned<f64>>("1e-400", strict.clone()).unwrap_err(),
        "1e-400",
    );
    assert_non_finite_err(
        &serde_saphyr::from_str_with_options::<Tagged<f64>>("!!float .nan", reject_always.clone())
            .unwrap_err(),
        ".nan",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<Tagged<f32>>("1e-50", strict.clone()).unwrap_err(),
        "1e-50",
    );
    #[cfg(feature = "comments")]
    {
        assert_non_finite_err(
            &serde_saphyr::from_str_with_options::<serde_saphyr::Commented<f64>>(
                ".inf # note\n",
                reject_always.clone(),
            )
            .unwrap_err(),
            ".inf",
        );
        assert_underflow_err(
            &serde_saphyr::from_str_with_options::<serde_saphyr::Commented<f64>>(
                "1e-400 # note\n",
                strict.clone(),
            )
            .unwrap_err(),
            "1e-400",
        );
    }
}

fn alias_replay_error(err: &Error) -> &Error {
    let Error::AliasError {
        error, locations, ..
    } = err.without_snippet()
    else {
        panic!("expected alias error, got {err}");
    };
    assert_ne!(locations.reference_location, locations.defined_location);
    error
}

#[test]
fn reject_always_checks_non_finite_values_during_alias_replay() {
    let opts = opts_with_policy(NonFiniteFloatPolicy::RejectAlways);
    let err =
        serde_saphyr::from_str_with_options::<(String, f64)>("[&x .inf, *x]", opts).unwrap_err();
    assert_non_finite_err(alias_replay_error(&err), ".inf");
}

#[test]
fn strict_checks_underflow_during_alias_replay() {
    let opts = opts_with_policy(NonFiniteFloatPolicy::Strict);
    let err =
        serde_saphyr::from_str_with_options::<(f64, f32)>("[&x 1e-50, *x]", opts).unwrap_err();
    assert_underflow_err(alias_replay_error(&err), "1e-50");
}

#[test]
fn entry_points_enforce_reject_always_and_strict() {
    let reject_always = opts_with_policy(NonFiniteFloatPolicy::RejectAlways);
    let strict = opts_with_policy(NonFiniteFloatPolicy::Strict);

    // Single-document entry points: from_str, from_slice, from_reader, with_deserializer_*.
    for (opts, yaml, expect_underflow) in [
        (reject_always.clone(), ".inf\n", false),
        (strict.clone(), "1e-400\n", true),
    ] {
        let errs = [
            serde_saphyr::from_str_with_options::<f64>(yaml, opts.clone()).unwrap_err(),
            serde_saphyr::from_slice_with_options::<f64>(yaml.as_bytes(), opts.clone())
                .unwrap_err(),
            serde_saphyr::from_reader_with_options::<_, f64>(yaml.as_bytes(), opts.clone())
                .unwrap_err(),
            serde_saphyr::with_deserializer_from_str_with_options(yaml, opts.clone(), |de| {
                f64::deserialize(de)
            })
            .unwrap_err(),
            serde_saphyr::with_deserializer_from_reader_with_options(
                yaml.as_bytes(),
                opts.clone(),
                |de| f64::deserialize(de),
            )
            .unwrap_err(),
        ];
        for err in errs {
            if expect_underflow {
                assert_underflow_err(&err, "1e-400");
            } else {
                assert_non_finite_err(&err, ".inf");
            }
        }
    }

    // Multi-document entry points: from_multiple and from_slice_multiple.
    let multi_inf = "---\n1.0\n---\n.inf\n";
    assert_non_finite_err(
        &serde_saphyr::from_multiple_with_options::<f64>(multi_inf, reject_always.clone())
            .unwrap_err(),
        ".inf",
    );
    assert_non_finite_err(
        &serde_saphyr::from_slice_multiple_with_options::<f64>(multi_inf.as_bytes(), reject_always)
            .unwrap_err(),
        ".inf",
    );

    let multi_underflow = "---\n1.0\n---\n1e-400\n";
    assert_underflow_err(
        &serde_saphyr::from_multiple_with_options::<f64>(multi_underflow, strict.clone())
            .unwrap_err(),
        "1e-400",
    );
    assert_underflow_err(
        &serde_saphyr::from_slice_multiple_with_options::<f64>(
            multi_underflow.as_bytes(),
            strict.clone(),
        )
        .unwrap_err(),
        "1e-400",
    );

    // Streaming reader entry point: read_with_options recovers to subsequent documents.
    let stream_yaml = "---\n1.5\n---\n.inf\n---\n1e-50\n---\n2.5\n";
    let mut reader = stream_yaml.as_bytes();
    let results: Vec<Result<f32, Error>> =
        serde_saphyr::read_with_options(&mut reader, strict).collect();
    assert_eq!(results.len(), 4);
    assert_eq!(results[0].as_ref().unwrap(), &1.5f32);
    assert_non_finite_err(results[1].as_ref().unwrap_err(), ".inf");
    assert_underflow_err(results[2].as_ref().unwrap_err(), "1e-50");
    assert_eq!(results[3].as_ref().unwrap(), &2.5f32);
}

#[test]
fn non_finite_and_underflow_error_locations_and_formatting() {
    #[derive(Debug, Deserialize)]
    struct Sample {
        #[allow(dead_code)]
        ok: f64,
        #[allow(dead_code)]
        bad: f64,
    }

    let inf_yaml = "ok: 1.0\nbad: .inf\n";
    let err = serde_saphyr::from_str_with_options::<Sample>(
        inf_yaml,
        opts_with_policy(NonFiniteFloatPolicy::RejectAlways),
    )
    .unwrap_err();
    assert_non_finite_err(&err, ".inf");
    let loc = err.location().expect("location should be present");
    assert_eq!((loc.line(), loc.column()), (2, 6));
    assert_eq!(
        DefaultMessageFormatter.format_message(&err),
        "non-finite float `.inf` rejected by the configured policy"
    );
    assert_eq!(
        UserMessageFormatter.format_message(&err),
        "value `.inf` is not a finite number"
    );

    let underflow_yaml = "ok: 1.0\nbad: 1e-400\n";
    let err = serde_saphyr::from_str_with_options::<Sample>(
        underflow_yaml,
        opts_with_policy(NonFiniteFloatPolicy::Strict),
    )
    .unwrap_err();
    assert_underflow_err(&err, "1e-400");
    let loc = err.location().expect("location should be present");
    assert_eq!((loc.line(), loc.column()), (2, 6));
    assert_eq!(
        DefaultMessageFormatter.format_message(&err),
        "float underflow `1e-400` rejected by the configured policy"
    );
    assert_eq!(
        UserMessageFormatter.format_message(&err),
        "value `1e-400` underflows to zero"
    );
    let rendered = err.to_string();
    assert!(
        rendered.contains("float underflow `1e-400`"),
        "rendered error missing message: {rendered}"
    );
}

#[cfg(feature = "properties")]
#[test]
fn reject_always_and_strict_report_raw_interpolated_scalar() {
    let mut props = HashMap::new();
    props.insert("INF_VAL".to_string(), ".inf".to_string());
    props.insert("TINY_VAL".to_string(), "1e-400".to_string());
    props.insert("TINY_F32".to_string(), "1e-50".to_string());

    let reject_always =
        opts_with_policy(NonFiniteFloatPolicy::RejectAlways).with_properties(props.clone());
    let err = serde_saphyr::from_str_with_options::<f64>("${INF_VAL}\n", reject_always)
        .expect_err("interpolated .inf should fail on typed f64");
    assert_non_finite_err(&err, "${INF_VAL}");
    assert!(!err.to_string().contains(".inf"), "leaked value: {err}");

    let strict = opts_with_policy(NonFiniteFloatPolicy::Strict).with_properties(props);
    let err = serde_saphyr::from_str_with_options::<f64>("${TINY_VAL}\n", strict.clone())
        .expect_err("interpolated 1e-400 should fail on typed f64");
    assert_underflow_err(&err, "${TINY_VAL}");
    assert!(!err.to_string().contains("1e-400"), "leaked value: {err}");

    let err = serde_saphyr::from_str_with_options::<f32>("${TINY_F32}\n", strict.clone())
        .expect_err("interpolated 1e-50 should fail on typed f32");
    assert_underflow_err(&err, "${TINY_F32}");
    assert!(!err.to_string().contains("1e-50"), "leaked value: {err}");

    let err = serde_saphyr::from_str_with_options::<Value>("${TINY_VAL}\n", strict)
        .expect_err("interpolated 1e-400 should fail in deserialize_any");
    assert_underflow_err(&err, "${TINY_VAL}");
    assert!(!err.to_string().contains("1e-400"), "leaked value: {err}");
}

#[cfg(feature = "robotics")]
#[test]
fn robotics_angle_conversions_follow_reject_always_and_strict() {
    let reject_always = serde_saphyr::options! {
        angle_conversions: true,
        non_finite_float_policy: NonFiniteFloatPolicy::RejectAlways,
    };
    let strict = serde_saphyr::options! {
        angle_conversions: true,
        non_finite_float_policy: NonFiniteFloatPolicy::Strict,
    };

    for expr in [".inf", "1/0", "nan + 1"] {
        assert_non_finite_err(
            &serde_saphyr::from_str_with_options::<f64>(expr, reject_always.clone()).unwrap_err(),
            expr,
        );
        assert_non_finite_err(
            &serde_saphyr::from_str_with_options::<f32>(expr, strict.clone()).unwrap_err(),
            expr,
        );
    }

    // Literal underflow, underscored literal underflow, and bare-literal degree conversion underflow.
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<f64>("1_0e-400", strict.clone()).unwrap_err(),
        "1_0e-400",
    );
    assert_underflow_err(
        &serde_saphyr::from_str_with_options::<f64>("!degrees 1e-323", strict.clone()).unwrap_err(),
        "1e-323",
    );

    // Expressions (not single numeric literals) are not checked for underflow.
    let expr_f32: f32 = serde_saphyr::from_str_with_options("deg(1e-45)", strict.clone()).unwrap();
    assert_eq!(expr_f32, 0.0);
    let expr_f64: f64 = serde_saphyr::from_str_with_options("deg(1e-400)", strict.clone()).unwrap();
    assert_eq!(expr_f64, 0.0);

    // Exact zero expressions must not be treated as underflow.
    for expr in ["0 * 5", "1 - 1", "deg(0)", "0:0:0"] {
        let v64: f64 = serde_saphyr::from_str_with_options(expr, strict.clone()).unwrap();
        let v32: f32 = serde_saphyr::from_str_with_options(expr, strict.clone()).unwrap();
        assert_eq!(v64, 0.0, "{expr}");
        assert_eq!(v32, 0.0, "{expr}");
    }
}
