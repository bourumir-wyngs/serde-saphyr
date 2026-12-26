#![cfg(feature = "deserialize")]

use serde::Deserialize;
use serde::de::value::{MapDeserializer, U64Deserializer, UnitDeserializer};
use serde_saphyr::{
    Error, ExternalMessage, ExternalMessageSource, IncludeRequest, Location, NonFiniteFloatPolicy,
    Span, Spanned, budget,
};

#[test]
fn standalone_budget_helper_reports_accept_reject_and_scan_error() {
    assert!(!budget::parse_yaml("answer: 42\n", budget::Budget::default()).unwrap());

    let mut reject_every_event = budget::Budget::default();
    reject_every_event.max_events = 0;
    assert!(budget::parse_yaml("answer: 42\n", reject_every_event).unwrap());

    assert!(budget::parse_yaml("[", budget::Budget::default()).is_err());
}

#[cfg(feature = "serde_derived_types")]
#[test]
fn budget_deserialization_defaults_new_limits() {
    let default = budget::Budget::default();
    let mut json = serde_json::to_value(&default).unwrap();
    let object = json.as_object_mut().unwrap();
    object.remove("max_total_comment_bytes");
    object.remove("max_recorded_anchor_events");
    object.remove("max_recorded_anchor_bytes");
    object.remove("max_buffered_comment_events");
    object.remove("simple_key_max_lookahead");
    object.remove("flow_nesting_limit");
    object.remove("max_property_expansion_depth");
    object.remove("max_total_property_interpolation_work");

    let restored: budget::Budget = serde_json::from_value(json).unwrap();
    #[cfg(feature = "comments")]
    assert_eq!(
        restored.max_total_comment_bytes,
        default.max_total_comment_bytes
    );
    assert_eq!(
        restored.max_recorded_anchor_events,
        default.max_recorded_anchor_events
    );
    assert_eq!(
        restored.max_recorded_anchor_bytes,
        default.max_recorded_anchor_bytes
    );
    #[cfg(feature = "comments")]
    assert_eq!(
        restored.max_buffered_comment_events,
        default.max_buffered_comment_events
    );
    assert_eq!(
        restored.simple_key_max_lookahead,
        default.simple_key_max_lookahead
    );
    assert_eq!(restored.flow_nesting_limit, default.flow_nesting_limit);
    assert_eq!(
        restored.max_property_expansion_depth,
        default.max_property_expansion_depth
    );
    assert_eq!(
        restored.max_total_property_interpolation_work,
        default.max_total_property_interpolation_work
    );
}

#[cfg(feature = "serde_derived_types")]
#[test]
fn options_deserialization_defaults_new_fields() {
    let mut json = serde_json::to_value(serde_saphyr::Options::default()).unwrap();
    let object = json.as_object_mut().unwrap();
    object.remove("emit_comments");
    object.remove("reject_unsupported_tags");
    object.remove("non_finite_float_policy");

    let restored: serde_saphyr::Options = serde_json::from_value(json).unwrap();
    assert_eq!(restored.emit_comments, cfg!(feature = "comments"));
    #[allow(deprecated)]
    let legacy_rejection = restored.reject_unsupported_tags;
    assert!(!legacy_rejection);
    assert_eq!(
        restored.non_finite_float_policy,
        NonFiniteFloatPolicy::Default
    );
    assert_non_finite_json_result(restored, None);
}

#[cfg(feature = "serde_derived_types")]
#[test]
fn options_deserialization_honors_explicit_emit_comments() {
    let mut json = serde_json::to_value(serde_saphyr::Options::default()).unwrap();
    for enabled in [false, true] {
        json["emit_comments"] = serde_json::Value::Bool(enabled);
        let options: serde_saphyr::Options = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(options.emit_comments, enabled);
        let result = serde_saphyr::from_str_with_options::<bool>("true # comment", options);
        if enabled && !cfg!(feature = "comments") {
            assert!(matches!(result, Err(Error::InvalidOptions { .. })));
        } else {
            assert!(result.unwrap());
        }
    }
}

#[cfg(feature = "serde_derived_types")]
#[test]
fn options_deserialization_without_non_finite_flags_preserves_legacy_strings() {
    let mut json = serde_json::to_value(serde_saphyr::Options::default()).unwrap();
    let object = json.as_object_mut().unwrap();
    object.remove("non_finite_float_policy");
    object.remove("reject_non_finite_typeless_float");

    // In 1.3.0, a missing serialized flag defaulted to false, even though
    // Options::default() set it to true. Preserve that distinction for old configs.
    let yaml = json.to_string(); // JSON mappings are also valid YAML.
    for restored in [
        serde_json::from_value::<serde_saphyr::Options>(json).unwrap(),
        serde_saphyr::from_str::<serde_saphyr::Options>(&yaml).unwrap(),
    ] {
        for (literal, canonical) in [
            (".nan", ".nan"),
            (".inf", ".inf"),
            ("+.INF", ".inf"),
            ("-.inf", "-.inf"),
            ("1e999", ".inf"),
            ("-1e999", "-.inf"),
        ] {
            let value =
                serde_saphyr::from_str_with_options::<serde_json::Value>(literal, restored.clone())
                    .unwrap();
            assert_eq!(value, serde_json::Value::String(canonical.to_owned()));
        }
    }
}

// None means rejection; strings are the expected JSON representation of `.nan`.
const NON_FINITE_OPTION_CASES: [(NonFiniteFloatPolicy, bool, Option<&str>); 12] = [
    (NonFiniteFloatPolicy::Default, true, None),
    (NonFiniteFloatPolicy::Default, false, Some("\".nan\"")),
    (NonFiniteFloatPolicy::PassThrough, true, Some("null")),
    (NonFiniteFloatPolicy::PassThrough, false, Some("null")),
    (NonFiniteFloatPolicy::Reject, true, None),
    (NonFiniteFloatPolicy::Reject, false, None),
    (NonFiniteFloatPolicy::AsString, true, Some("\".nan\"")),
    (NonFiniteFloatPolicy::AsString, false, Some("\".nan\"")),
    (NonFiniteFloatPolicy::RejectAlways, true, None),
    (NonFiniteFloatPolicy::RejectAlways, false, None),
    (NonFiniteFloatPolicy::Strict, true, None),
    (NonFiniteFloatPolicy::Strict, false, None),
];

fn assert_non_finite_json_result(options: serde_saphyr::Options, expected_json: Option<&str>) {
    let result = serde_saphyr::from_str_with_options::<serde_json::Value>(".nan", options);
    match expected_json {
        Some(expected) => assert_eq!(result.unwrap().to_string(), expected),
        None => {
            let error = result.expect_err("the effective policy must reject non-finite floats");
            assert!(matches!(
                error.without_snippet(),
                Error::NonFiniteFloat { .. }
            ));
        }
    }
}

#[test]
fn default_options_reject_non_finite_values() {
    assert_non_finite_json_result(serde_saphyr::Options::default(), None);
}

#[test]
#[allow(deprecated)]
fn explicit_non_finite_policies_override_legacy_boolean() {
    for (policy, legacy_reject, expected) in NON_FINITE_OPTION_CASES {
        let mut options = serde_saphyr::options! {
            reject_non_finite_typeless_float: legacy_reject,
        };
        if policy != NonFiniteFloatPolicy::Default {
            options.non_finite_float_policy = policy;
        }
        assert_non_finite_json_result(options, expected);
    }
}

#[cfg(feature = "serde_derived_types")]
#[test]
fn options_deserialization_preserves_legacy_non_finite_behavior() {
    for (legacy_reject, expected) in [(true, None), (false, Some("\".nan\""))] {
        let mut json = serde_json::to_value(serde_saphyr::Options::default()).unwrap();
        let object = json.as_object_mut().unwrap();
        object.remove("non_finite_float_policy");
        object.insert(
            "reject_non_finite_typeless_float".to_owned(),
            legacy_reject.into(),
        );

        let restored: serde_saphyr::Options = serde_json::from_value(json).unwrap();
        assert_eq!(
            restored.non_finite_float_policy,
            NonFiniteFloatPolicy::Default
        );
        assert_non_finite_json_result(restored, expected);
    }
}

#[cfg(feature = "serde_derived_types")]
#[test]
#[allow(deprecated)]
fn options_serde_round_trip_preserves_non_finite_policies_and_legacy_flag() {
    for (policy, legacy_reject, expected) in NON_FINITE_OPTION_CASES {
        let options = serde_saphyr::options! {
            non_finite_float_policy: policy,
            reject_non_finite_typeless_float: legacy_reject,
        };
        let restored: serde_saphyr::Options =
            serde_json::from_value(serde_json::to_value(options).unwrap()).unwrap();
        assert_eq!(restored.non_finite_float_policy, policy);
        assert_eq!(restored.reject_non_finite_typeless_float, legacy_reject);
        assert_non_finite_json_result(restored, expected);
    }
}

#[test]
fn public_message_and_include_builders_keep_attached_metadata() {
    let params = [("minimum".to_owned(), "3".to_owned())];
    let message = ExternalMessage::new(ExternalMessageSource::Validator, "too short")
        .with_code("length")
        .with_params(&params);

    assert_eq!(message.code, Some("length"));
    assert_eq!(message.params, params);

    let request = IncludeRequest::new("child.yaml", "root.yaml", Location::UNKNOWN)
        .with_from_id("/config/root.yaml")
        .with_stack(vec!["root.yaml".to_owned(), "child.yaml".to_owned()])
        .with_size_remaining(128);

    assert_eq!(request.from_id, Some("/config/root.yaml"));
    assert_eq!(request.stack, ["root.yaml", "child.yaml"]);
    assert_eq!(request.size_remaining, Some(128));
}

#[test]
fn location_and_span_reject_invalid_deserializer_shapes() {
    type NumericDeserializer = U64Deserializer<Error>;

    let location_map = [(NumericDeserializer::new(1), NumericDeserializer::new(2))];
    let location_error =
        Location::deserialize(MapDeserializer::<_, Error>::new(location_map.into_iter()))
            .unwrap_err();
    assert!(matches!(location_error, Error::SerdeInvalidType { .. }));

    let span_map = [(NumericDeserializer::new(1), NumericDeserializer::new(2))];
    let span_error =
        Span::deserialize(MapDeserializer::<_, Error>::new(span_map.into_iter())).unwrap_err();
    assert!(matches!(span_error, Error::SerdeInvalidType { .. }));

    let location_shape_error = Location::deserialize(UnitDeserializer::<Error>::new()).unwrap_err();
    assert!(matches!(
        location_shape_error,
        Error::SerdeInvalidType { .. }
    ));

    let span_shape_error = Span::deserialize(UnitDeserializer::<Error>::new()).unwrap_err();
    assert!(matches!(span_shape_error, Error::SerdeInvalidType { .. }));
}

#[cfg(feature = "huge_documents")]
#[test]
fn span_index_deserialization_saturates_values_above_48_bits() {
    let span: Span = serde_json::from_value(serde_json::json!({
        "offset": u64::MAX,
        "len": u64::MAX,
        "byte_info": [u64::MAX, u64::MAX]
    }))
    .unwrap();

    let packed_max = (1_u64 << 48) - 1;
    assert_eq!(span.offset(), packed_max);
    assert_eq!(span.len(), packed_max);
    assert_eq!(span.byte_offset(), None);
    assert_eq!(span.byte_len(), None);
}

#[test]
fn spanned_empty_map_uses_unknown_location_fallback() {
    let empty: Spanned<std::collections::BTreeMap<String, u32>> =
        serde_json::from_str("{}").unwrap();
    assert!(empty.value.is_empty());
    assert_eq!(empty.referenced, Location::UNKNOWN);
    assert_eq!(empty.defined, Location::UNKNOWN);
}

#[cfg(feature = "include")]
#[test]
fn include_tags_reject_sequence_nodes() {
    use serde::de::IgnoredAny;
    use serde_saphyr::{Error, IncludeResolveError, ResolvedInclude};

    let options = serde_saphyr::options! {}.with_include_resolver(
        |_request: IncludeRequest<'_>| -> Result<ResolvedInclude, IncludeResolveError> {
            panic!("invalid include forms must be rejected before resolution")
        },
    );
    let sequence_error =
        serde_saphyr::from_str_with_options::<IgnoredAny>("!include [child.yaml]\n", options)
            .unwrap_err();
    assert!(matches!(
        sequence_error.without_snippet(),
        Error::UnsupportedIncludeForm { .. }
    ));
}

#[cfg(feature = "robotics")]
#[test]
fn robotics_number_parser_reports_deep_and_malformed_sexagesimal_inputs() {
    fn parse_error(input: &str) -> Error {
        let options = serde_saphyr::options! { angle_conversions: true };
        serde_saphyr::from_str_with_options::<f64>(input, options).unwrap_err()
    }

    for input in ["deg(1:2:60)", "deg(1:4294967296)", "deg(1:2:3.)"] {
        let error = parse_error(input);
        assert!(matches!(error.without_snippet(), Error::HookError { .. }));
    }

    let deeply_nested = format!("{}1{}", "(".repeat(257), ")".repeat(257));
    let error = parse_error(&deeply_nested);
    assert!(matches!(error.without_snippet(), Error::HookError { .. }));
}

#[test]
fn scalar_number_edges_cover_legacy_zero_and_signed_underscore_validation() {
    let legacy = serde_saphyr::options! { legacy_octal_numbers: true };
    assert_eq!(
        serde_saphyr::from_str_with_options::<u64>("0", legacy).unwrap(),
        0
    );

    assert!(serde_saphyr::from_str::<u64>("1__0").is_err());
    assert!(serde_saphyr::from_str::<i64>("-1__0").is_err());

    let negative_zero: serde_json::Value = serde_saphyr::from_str("-0").unwrap();
    assert_eq!(negative_zero, serde_json::json!(0));
}
