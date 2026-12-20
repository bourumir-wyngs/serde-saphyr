//! Preserve YAML locations while applying defaults and decoding typed settings.
//! Run with `cargo run --example path_map_settings --features path_map`.
//!
//! Applications often load user overrides into a dynamic map, combine them
//! with built-in defaults, then deserialize the combined values into a
//! settings struct. The second deserializer no longer sees the YAML text,
//! but the original PathMap is still available for error reporting.

use serde::Deserialize;
use serde_json::{Value, json};
use serde_path_to_error::Segment;
use serde_saphyr::{
    Location, options, path_map::PathKey, with_deserializer_from_str_with_options,
};
use std::collections::BTreeMap;

type Values = BTreeMap<String, Value>;

#[derive(Debug, Deserialize, PartialEq)]
struct Settings {
    font_size: u8,
    nickname: Option<String>,
}

fn defaults() -> Values {
    Values::from([
        ("font_size".into(), json!(14)),
        ("nickname".into(), json!("reader")),
    ])
}

/// Apply five independent YAML snippets to the same built-in defaults.
///
/// Compare the first two results. Omitting `nickname` keeps `"reader"`,
/// while an explicit `null` clears it. The remaining snippets show how the
/// original path map locates a type error (`large`), an out-of-range value
/// (`30`), and an unknown key (`obsolete`) at different stages of loading.
fn main() {
    for yaml in [
        "{}",
        "nickname: null",
        "font_size:\n  large",
        "font_size: 30",
        "obsolete:\n  true",
    ] {
        println!("YAML:\n{yaml}");
        match load(yaml, defaults()) {
            Ok(settings) => println!(
                "Font size: {}, nickname: {:?}",
                settings.font_size, settings.nickname
            ),
            Err(problem) => println!("{problem}"),
        }
        println!();
    }
}

fn load(yaml: &str, mut values: Values) -> Result<Settings, String> {
    // Deserialize only the user file here. Defaults must not appear in the
    // path map: they have no source location in that file.
    let opts = options! { strict_booleans: true, reject_unsupported_tags: true };
    let (overrides, paths) = with_deserializer_from_str_with_options(yaml, opts, |de| {
        de.deserialize_with_path_map::<Option<Values>>()
    })
    .map_err(|e| e.to_string())?;

    // An empty or comment-only file means no overrides, but an explicit
    // null document is not a settings mapping.
    let overrides = match overrides {
        Some(overrides) => overrides,
        None if !paths.contains_exact(&PathKey::new()) => Values::new(),
        None => return Err("expected a settings mapping".into()),
    };

    for (key, value) in overrides {
        let Some(slot) = values.get_mut(&key) else {
            // Highlight the unknown key, not its potentially multiline value.
            let site = paths.key_locations_exact(&PathKey::new().join_key(key.as_str()));
            return Err(at(
                site.map(|s| s.reference_location),
                &format!("unknown setting {key:?}"),
            ));
        };
        // Explicit null replaces a default, whereas an omitted key does not.
        *slot = value;
    }

    // The second deserialization reads JSON values, so its error has a
    // structured field path but no YAML location. Join the two using exact
    // key and index segments, not a formatted path split on dots.
    let settings: Settings =
        serde_path_to_error::deserialize(Value::Object(values.into_iter().collect()))
            .map_err(|error| {
                let mut path = PathKey::new();
                for segment in error.path().iter() {
                    path = match segment {
                        Segment::Map { key } => path.join_key(key.as_str()),
                        Segment::Seq { index } => path.join_index(*index),
                        // Do not guess how enum or unknown segments map to YAML.
                        _ => return error.to_string(),
                    };
                }
                // No exact match means no source position is known. In
                // particular, a bad built-in default must not blame nearby YAML.
                let site = paths.locations_exact(&path);
                at(site.map(|s| s.reference_location), &error.to_string())
            })?;

    // A successful typed decode can still fail application-level validation.
    if !(11..=20).contains(&settings.font_size) {
        let site = paths.locations_exact(&PathKey::new().join_key("font_size"));
        return Err(at(
            site.map(|s| s.reference_location),
            "font_size must be between 11 and 20",
        ));
    }
    Ok(settings)
}

fn at(location: Option<Location>, message: &str) -> String {
    match location {
        Some(loc) => format!("{}:{}: {message}", loc.line(), loc.column()),
        None => message.to_owned(),
    }
}

#[test]
fn omitted_fields_keep_defaults_but_explicit_null_overrides_them() {
    for yaml in ["{}", "", "# use defaults\n"] {
        let settings = load(yaml, defaults()).unwrap();
        assert_eq!(settings.font_size, 14);
        assert_eq!(settings.nickname.as_deref(), Some("reader"));
    }
    let settings = load("nickname: null", defaults()).unwrap();
    assert_eq!(settings.font_size, 14);
    assert_eq!(settings.nickname, None);
    assert_eq!(
        load("null", defaults()).unwrap_err(),
        "expected a settings mapping"
    );
}

#[test]
fn errors_use_the_original_yaml_key_or_value_location() {
    let error = load("font_size:\n  large", defaults()).unwrap_err();
    assert!(error.starts_with("2:3: font_size:"), "{error}");
    assert_eq!(
        load("font_size: 30", defaults()).unwrap_err(),
        "1:12: font_size must be between 11 and 20"
    );
    assert_eq!(
        load("obsolete:\n  true", defaults()).unwrap_err(),
        "1:1: unknown setting \"obsolete\""
    );
}

#[test]
fn invalid_defaults_have_no_yaml_location() {
    let mut values = defaults();
    values.insert("font_size".into(), json!("large"));
    let error = load("nickname: null", values).unwrap_err();
    assert!(error.starts_with("font_size:"), "{error}");

    let mut values = defaults();
    values.insert("font_size".into(), json!(30));
    assert_eq!(
        load("nickname: null", values).unwrap_err(),
        "font_size must be between 11 and 20"
    );
}
