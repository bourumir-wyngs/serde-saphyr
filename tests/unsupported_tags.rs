#![cfg(feature = "deserialize")]

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_saphyr::{
    Error, TagPolicy, UserMessageFormatter, from_reader_with_options, from_str,
    from_str_with_options, options,
};
use std::collections::BTreeMap;
use std::io::Cursor;

fn strict_options() -> serde_saphyr::Options {
    options! { tag_policy: TagPolicy::RejectUnsupported }
}

#[cfg(feature = "robotics")]
fn strict_robotics_options() -> serde_saphyr::Options {
    options! {
        tag_policy: TagPolicy::RejectUnsupported,
        angle_conversions: true,
    }
}

fn assert_unsupported_tag(error: &Error, expected: &str) {
    let error = error.without_snippet();
    assert!(
        matches!(error, Error::UnsupportedTag { tag, .. } if tag == expected),
        "unexpected error: {error:?}"
    );
    assert!(
        error
            .to_string()
            .starts_with(&format!("unsupported tag `{expected}`")),
        "unexpected message: {error}"
    );
    assert!(error.location().is_some());
}

#[test]
fn unsupported_tags_remain_permissive_by_default() {
    assert_eq!(from_str::<String>("!custom value").unwrap(), "value");
    assert_eq!(
        from_str::<Vec<String>>("!custom [one, two]").unwrap(),
        ["one", "two"]
    );
}

#[test]
fn strict_mode_rejects_unknown_tags_on_every_node_kind() {
    for yaml in ["!custom value", "!custom [value]", "!custom {key: value}"] {
        let error = from_str_with_options::<IgnoredAny>(yaml, strict_options()).unwrap_err();
        assert_unsupported_tag(&error, "!custom");
    }
}

#[test]
fn streaming_recovers_after_unsupported_root_and_nested_tags() {
    let mut input = b"a\n--- !bogus b\n---\nk: !bogus b\n---\nc\n".as_slice();
    let mut docs =
        serde_saphyr::read_with_options::<_, serde_json::Value>(&mut input, strict_options());

    assert_eq!(docs.next().unwrap().unwrap(), "a");
    for line in [2, 4] {
        let error = docs.next().unwrap().unwrap_err();
        assert_unsupported_tag(&error, "!bogus");
        assert_eq!(error.location().unwrap().line(), line);
    }
    assert_eq!(docs.next().unwrap().unwrap(), "c");
    assert!(docs.next().is_none());
}

#[test]
fn known_tags_reject_incompatible_node_kinds_in_all_modes() {
    for (yaml, expected_tag) in [
        ("!!int [1]", "!!int"),
        ("!!float {value: 1}", "!!float"),
        ("!!bool [true]", "!!bool"),
        ("!!null {value: null}", "!!null"),
        ("!!timestamp [2026-01-01]", "!!timestamp"),
        ("!!binary {value: SGVsbG8=}", "!!binary"),
        ("!!str [value]", "!!str"),
        ("!!seq scalar", "!!seq"),
        ("!!seq {value: 1}", "!!seq"),
        ("!!map scalar", "!!map"),
        ("!!map [1]", "!!map"),
        ("!!merge [value]", "!!merge"),
        ("!!value {key: value}", "!!value"),
        ("!!degrees [180]", "!!degrees"),
        ("!!radians {value: 0.5}", "!!radians"),
    ] {
        let error = from_str::<IgnoredAny>(yaml).unwrap_err();
        assert_unsupported_tag(&error, expected_tag);

        let error = from_str_with_options::<IgnoredAny>(yaml, strict_options()).unwrap_err();
        assert_unsupported_tag(&error, expected_tag);
    }
}

#[test]
fn include_tag_requires_a_scalar_in_all_modes() {
    for yaml in ["!include [child.yaml]", "!include {path: child.yaml}"] {
        let error = from_str::<IgnoredAny>(yaml).unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            Error::UnsupportedIncludeForm { .. }
        ));

        let error = from_str_with_options::<IgnoredAny>(yaml, strict_options()).unwrap_err();
        assert!(matches!(
            error.without_snippet(),
            Error::UnsupportedIncludeForm { .. }
        ));
    }
}

#[test]
fn strict_mode_accepts_collection_tags_on_compatible_node_kinds() {
    let sequence = from_str_with_options::<Vec<String>>("!!seq [value]", strict_options()).unwrap();
    assert_eq!(sequence, ["value"]);

    let mapping =
        from_str_with_options::<BTreeMap<String, String>>("!!map {key: value}", strict_options())
            .unwrap();
    assert_eq!(mapping.get("key").map(String::as_str), Some("value"));
}

#[test]
fn strict_mode_reports_the_source_tag_spelling() {
    for (yaml, expected) in [
        ("!!unknown value", "!!unknown"),
        (
            "!<tag:example.com,2026:unknown> value",
            "!<tag:example.com,2026:unknown>",
        ),
        (
            "%TAG !e! tag:example.com,2026:\n--- !e!unknown value",
            "!e!unknown",
        ),
        ("!snowman%E2%98%83 value", "!snowman☃"),
    ] {
        let error = from_str_with_options::<IgnoredAny>(yaml, strict_options()).unwrap_err();
        assert_unsupported_tag(&error, expected);
    }
}

#[test]
fn unsupported_tag_messages_escape_decoded_control_characters() {
    for (yaml, decoded, escaped) in [
        ("!evil%0Aforged value", "!evil\nforged", r"!evil\nforged"),
        (
            "!evil%1B%5B31m value",
            "!evil\u{1b}[31m",
            r"!evil\u{1b}[31m",
        ),
        ("!evil%C2%9B31m value", "!evil\u{9b}31m", r"!evil\u{9b}31m"),
        (
            "!evil%E2%80%A8forged value",
            "!evil\u{2028}forged",
            r"!evil\u{2028}forged",
        ),
        (
            "!evil%E2%80%A9forged value",
            "!evil\u{2029}forged",
            r"!evil\u{2029}forged",
        ),
    ] {
        let error = from_str_with_options::<IgnoredAny>(yaml, strict_options()).unwrap_err();

        for rendered in [
            error.to_string(),
            error.render_with_formatter(&UserMessageFormatter),
        ] {
            assert!(rendered.contains(escaped), "{rendered:?}");
            assert!(!rendered.contains(decoded), "{rendered:?}");
        }

        let error = error.without_snippet();
        assert!(
            matches!(error, Error::UnsupportedTag { tag, .. } if tag == decoded),
            "unexpected error: {error:?}"
        );

        for rendered in [
            error.to_string(),
            error.render_with_formatter(&UserMessageFormatter),
        ] {
            assert!(rendered.contains(escaped), "{rendered:?}");
            assert!(!rendered.contains(decoded), "{rendered:?}");
            assert!(
                !rendered
                    .chars()
                    .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')),
                "{rendered:?}"
            );
        }
    }

    let error =
        from_str_with_options::<IgnoredAny>("!evil%250A value", strict_options()).unwrap_err();
    assert_unsupported_tag(&error, "!evil%0A");
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct KnownOnly {
    known: u32,
}

#[test]
fn strict_mode_rejects_unknown_tags_inside_ignored_fields() {
    let error = from_str_with_options::<KnownOnly>(
        "known: 1\nignored: !custom {nested: value}\n",
        strict_options(),
    )
    .unwrap_err();
    assert_unsupported_tag(&error, "!custom");
}

#[test]
fn strict_mode_applies_to_reader_entrypoints() {
    let error =
        from_reader_with_options::<_, IgnoredAny>(Cursor::new("!custom value"), strict_options())
            .unwrap_err();
    assert_unsupported_tag(&error, "!custom");
}

#[test]
fn strict_mode_accepts_merge_and_value_as_exact_scalar_mapping_keys() {
    let ordinary = from_str_with_options::<BTreeMap<String, String>>(
        "!!value =: library.dll\nversion: 1.2\n",
        strict_options(),
    )
    .unwrap();
    assert_eq!(ordinary.get("=").map(String::as_str), Some("library.dll"));
    assert_eq!(ordinary.get("version").map(String::as_str), Some("1.2"));

    let merged = from_str_with_options::<BTreeMap<String, u32>>(
        "!!merge <<: {one: 1}\ntwo: 2\n",
        strict_options(),
    )
    .unwrap();
    assert_eq!(merged.get("one"), Some(&1));
    assert_eq!(merged.get("two"), Some(&2));
}

#[test]
fn strict_mode_accepts_resolved_merge_and_value_key_tag_forms() {
    for yaml in [
        "!<tag:yaml.org,2002:value> '=': data",
        "%TAG !v! tag:yaml.org,2002:\n---\n!v!value =: data",
    ] {
        let value =
            from_str_with_options::<BTreeMap<String, String>>(yaml, strict_options()).unwrap();
        assert_eq!(value.get("=").map(String::as_str), Some("data"));
    }

    for yaml in [
        "!<tag:yaml.org,2002:merge> '<<': {one: 1}",
        "%TAG !m! tag:yaml.org,2002:\n---\n!m!merge <<: {one: 1}",
    ] {
        let value = from_str_with_options::<BTreeMap<String, u32>>(yaml, strict_options()).unwrap();
        assert_eq!(value.get("one"), Some(&1));
    }
}

#[test]
fn strict_mode_rejects_merge_and_value_outside_exact_scalar_mapping_keys() {
    for (yaml, expected) in [
        // Exact value-position examples from issue #180.
        ("x: !!merge foo", "!!merge"),
        ("x: !!value foo", "!!value"),
        // Correct special scalars, including quoted forms, are still invalid as values.
        ("x: !!merge <<", "!!merge"),
        ("x: !!value =", "!!value"),
        ("x: !!merge '<<'", "!!merge"),
        ("x: !!value '='", "!!value"),
        // Mapping keys with the wrong scalar content.
        ("!!merge foo: bar", "!!merge"),
        ("!!value foo: bar", "!!value"),
        // A tagged scalar nested inside a complex key is not itself a mapping key.
        ("? [!!merge <<]\n: value", "!!merge"),
    ] {
        let error = from_str_with_options::<IgnoredAny>(yaml, strict_options()).unwrap_err();
        assert_unsupported_tag(&error, expected);
    }
}

#[test]
fn disabled_global_robotics_tags_report_the_spelling_and_required_switches() {
    for (yaml, expected) in [
        ("!!degrees 90", "!!degrees"),
        (
            "!<tag:yaml.org,2002:degrees> 90",
            "!<tag:yaml.org,2002:degrees>",
        ),
        ("!!time 1.5", "!!time"),
        ("!!radians 0.5", "!!radians"),
        (
            "%TAG !r! tag:yaml.org,2002:\n--- !r!degrees 90",
            "!r!degrees",
        ),
    ] {
        for error in [
            from_str::<f64>(yaml).unwrap_err(),
            from_str::<serde_json::Value>(yaml).unwrap_err(),
            from_str::<String>(yaml).unwrap_err(),
            from_str_with_options::<IgnoredAny>(yaml, strict_options()).unwrap_err(),
        ] {
            let error = error.without_snippet();
            assert!(matches!(
                error,
                Error::RoboticsTagDisabled { tag, .. } if tag == expected
            ));
            let message = error.to_string();
            assert!(message.contains(expected), "{message}");
            assert!(message.contains("angle_conversions: true"), "{message}");
            assert_eq!(message.contains("`robotics`"), !cfg!(feature = "robotics"));
            assert!(error.location().is_some());
        }
    }
}

#[test]
fn disabled_global_tag_allows_recovery_at_the_next_document() {
    let mut reader = Cursor::new("!!degrees 90\n---\n42\n");
    let mut stream = serde_saphyr::read::<_, serde_json::Value>(&mut reader);
    assert!(matches!(
        stream.next(),
        Some(Err(Error::RoboticsTagDisabled { .. }))
    ));
    assert_eq!(stream.next().unwrap().unwrap(), 42);
    assert!(stream.next().is_none());
}

#[test]
fn strict_mode_rejects_inactive_robotics_tags() {
    for (yaml, expected_tag) in [
        ("!time 1.5", "!time"),
        ("!degrees 180", "!degrees"),
        ("!radians 0.5", "!radians"),
        ("!degrees [180]", "!degrees"),
        ("!radians {value: 0.5}", "!radians"),
    ] {
        let error = from_str_with_options::<f64>(yaml, strict_options()).unwrap_err();
        assert_unsupported_tag(&error, expected_tag);
    }
}

#[cfg(feature = "robotics")]
#[test]
fn strict_mode_converts_robotics_tags_when_enabled() {
    for yaml in [
        "!degrees 180",
        "!!degrees 180",
        "!<tag:yaml.org,2002:degrees> 180",
    ] {
        let degrees = from_str_with_options::<f64>(yaml, strict_robotics_options()).unwrap();
        assert!((degrees - std::f64::consts::PI).abs() < 1e-12);
    }

    let radians = from_str_with_options::<f64>("!radians 0.5", strict_robotics_options()).unwrap();
    assert!((radians - 0.5).abs() < f64::EPSILON);

    for (yaml, expected_tag) in [
        ("!degrees [180]", "!degrees"),
        ("!radians {value: 0.5}", "!radians"),
    ] {
        let error =
            from_str_with_options::<IgnoredAny>(yaml, strict_robotics_options()).unwrap_err();
        assert_unsupported_tag(&error, expected_tag);
    }
}

#[cfg(not(feature = "include"))]
#[test]
fn strict_mode_rejects_include_without_compiled_support() {
    let error =
        from_str_with_options::<IgnoredAny>("!include child.yaml", strict_options()).unwrap_err();
    assert_unsupported_tag(&error, "!include");
}

#[cfg(feature = "include")]
#[test]
fn strict_mode_rejects_include_without_configured_resolver() {
    let error =
        from_str_with_options::<IgnoredAny>("!include child.yaml", strict_options()).unwrap_err();
    assert_unsupported_tag(&error, "!include");
}

#[cfg(feature = "include")]
#[test]
fn strict_mode_rejects_non_scalar_include_with_configured_resolver() {
    let options = strict_options().with_include_resolver(|request| {
        Ok(serde_saphyr::ResolvedInclude::new(
            request.spec,
            "unused.yaml",
            serde_saphyr::InputSource::from_string("unused".to_owned()),
        ))
    });
    let error = from_str_with_options::<IgnoredAny>("!include [child.yaml]", options).unwrap_err();
    assert!(matches!(
        error.without_snippet(),
        Error::UnsupportedIncludeForm { .. }
    ));
}

#[test]
fn strict_mode_rechecks_key_only_tags_when_aliases_are_replayed() {
    let error = from_str_with_options::<IgnoredAny>(
        "&tagged !!value =: definition\nmisused: *tagged\n",
        strict_options(),
    )
    .unwrap_err();
    assert!(
        matches!(
            error.without_snippet(),
            Error::AliasError { error, .. }
                if error.to_string().contains("unsupported tag")
                    && error.to_string().contains("value")
        ),
        "unexpected error: {error:?}"
    );
    let locations = error
        .locations()
        .expect("alias error must report locations");
    assert_eq!(locations.reference_location.line(), 2);
    assert_eq!(locations.defined_location.line(), 1);
    assert_eq!(error.location().map(|location| location.line()), Some(2));
}

#[cfg(feature = "include")]
#[test]
fn strict_mode_tracks_key_context_across_resolved_includes() {
    let options = strict_options().with_include_resolver(|request| {
        Ok(serde_saphyr::ResolvedInclude::new(
            request.spec,
            "child.yaml",
            serde_saphyr::InputSource::from_string("!!value =: child-value\n".to_owned()),
        ))
    });

    let value: serde_json::Value = from_str_with_options(
        "included: !include child.yaml\n!!value =: root-value\n",
        options,
    )
    .unwrap();
    assert_eq!(value["included"]["="], "child-value");
    assert_eq!(value["="], "root-value");
}

#[test]
fn strict_mode_rejects_custom_enum_tags() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    enum Tagged {
        Value(String),
    }

    let error = from_str_with_options::<Tagged>("!Value payload", strict_options()).unwrap_err();
    assert_unsupported_tag(&error, "!Value");
}
