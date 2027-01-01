#![cfg(feature = "path_map")]

use serde::Deserialize;
use serde_saphyr::path_map::{PathKey, PathMap};
use serde_saphyr::{
    DuplicateKeyPolicy, Location, options, with_deserializer_from_str,
    with_deserializer_from_str_with_options,
};
use std::collections::BTreeMap;

fn parse<'de, T: Deserialize<'de>>(yaml: &'de str) -> (T, PathMap) {
    with_deserializer_from_str(yaml, |de| de.deserialize_with_path_map::<T>()).unwrap()
}

fn coordinates(location: Location) -> (u64, u64) {
    (location.line(), location.column())
}

#[test]
fn from_accepts_any_key_convertible_to_string() {
    fn path(key: impl Into<String>) -> PathKey {
        PathKey::from(key)
    }

    let expected = PathKey::from("http.port");
    assert_eq!(path(std::borrow::Cow::Borrowed("http.port")), expected);
    assert_eq!(path(Box::<str>::from("http.port")), expected);
}

#[test]
fn from_treats_borrowed_and_owned_strings_as_one_literal_key() {
    let yaml = "'': empty\n'items[0].name': literal\nitems: [{name: nested}]\n";
    let (_, paths) = parse::<serde_json::Value>(yaml);
    let root = PathKey::new();
    let empty_key = PathKey::from("");
    assert_ne!(empty_key, root);
    assert!(paths.key_locations_exact(&root).is_none());
    assert!(paths.key_locations_exact(&empty_key).is_some());

    let key = String::from("items[0].name");
    let literal = PathKey::from(key.as_str());
    assert_eq!(literal, PathKey::from(&key));
    assert_eq!(literal, PathKey::from(key));
    assert_eq!(literal, root.join_key("items[0].name"));
    let nested = PathKey::from("items").join_index(0).join_key("name");
    assert_eq!(
        paths
            .locations_exact(&literal)
            .unwrap()
            .defined_location
            .line(),
        2
    );
    assert_eq!(
        paths
            .locations_exact(&nested)
            .unwrap()
            .defined_location
            .line(),
        3
    );
}

#[test]
fn timestamp_key_wins_over_a_similarly_spelled_sibling() {
    let yaml = "!!timestamp 2026-12-01: ''\n'20261201': good\n";
    let (models, paths) = parse::<BTreeMap<String, String>>(yaml);
    assert_eq!(models["2026-12-01"], "");

    let date = PathKey::from("2026-12-01");
    let key = paths.key_locations_exact(&date).unwrap();
    let value = paths.locations_exact(&date).unwrap();
    assert_eq!(coordinates(key.defined_location), (1, 13));
    assert_eq!(coordinates(value.defined_location), (1, 25));
    // A missing entry used to make loose matching select the second line.
    assert_eq!(paths.locations_for(&date), Some(value));
    assert_eq!(paths.locations_exact_or_ancestor(&date), Some(value));
}

#[test]
fn tagged_integer_keeps_its_yaml_spelling_and_child_paths() {
    // LastWins buffers integer keys, exercising the replay path as well.
    for policy in [DuplicateKeyPolicy::Error, DuplicateKeyPolicy::LastWins] {
        let yaml = "!!int 0x2A: {count: 7}\n";
        let options = options! { duplicate_keys: policy };
        let (values, paths) = with_deserializer_from_str_with_options(yaml, options, |de| {
            de.deserialize_with_path_map::<BTreeMap<u32, BTreeMap<String, u8>>>()
        })
        .unwrap();
        assert_eq!(values[&42]["count"], 7);

        let hex = PathKey::from("0x2A");
        let key = paths.key_locations_exact(&hex).unwrap();
        let value = paths.locations_exact(&hex).unwrap();
        assert_eq!(coordinates(key.defined_location), (1, 7));
        assert_eq!(coordinates(value.defined_location), (1, 13));
        assert!(!paths.contains_exact(&PathKey::from("42")));

        let count = hex.join_key("count");
        let key = paths.key_locations_exact(&count).unwrap();
        let value = paths.locations_exact(&count).unwrap();
        assert_eq!(coordinates(key.defined_location), (1, 14));
        assert_eq!(coordinates(value.defined_location), (1, 21));
    }
}

#[test]
fn rejected_value_restores_the_parent_path_before_the_next_key() {
    use serde::de::{Deserializer, MapAccess, Visitor};
    use std::num::NonZeroU8;

    struct RetryValue;

    impl<'de> Visitor<'de> for RetryValue {
        type Value = ();

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a mapping with two integer entries")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            assert_eq!(map.next_key::<u8>()?, Some(1));
            // NonZeroU8 consumes the scalar before rejecting it. The failed
            // seed must leave neither an active key nor an active child path.
            assert!(map.next_value::<NonZeroU8>().is_err());
            assert!(map.next_value::<u8>().is_err());
            assert_eq!(map.next_entry::<u8, u8>()?, Some((2, 7)));
            Ok(())
        }
    }

    // Integer keys force buffering under LastWins. Error reads them live.
    for policy in [DuplicateKeyPolicy::Error, DuplicateKeyPolicy::LastWins] {
        let options = options! { duplicate_keys: policy };
        let ((), paths) = with_deserializer_from_str_with_options("1: 0\n2: 7\n", options, |de| {
            de.with_path_map(|de| de.deserialize_map(RetryValue))
        })
        .unwrap();
        let second = paths.locations_exact(&PathKey::from("2")).unwrap();
        assert_eq!(coordinates(second.defined_location), (2, 4));
        assert!(!paths.contains_exact(&PathKey::from("1").join_key("2")));
    }
}

#[test]
fn distinct_tags_can_share_one_text_path() {
    #[derive(Deserialize, Eq, Ord, PartialEq, PartialOrd)]
    enum Key {
        First(u32),
        Second(u32),
    }

    let yaml = "? !First 1\n: 10\n? !Second 1\n: 20\n";
    let (values, paths) = parse::<BTreeMap<Key, u8>>(yaml);
    assert_eq!(values[&Key::First(1)], 10);
    assert_eq!(values[&Key::Second(1)], 20);

    // Both keys have the text "1". Keep the last key and value as a pair.
    let path = PathKey::from("1");
    assert_eq!(
        paths
            .key_locations_exact(&path)
            .unwrap()
            .defined_location
            .line(),
        3
    );
    assert_eq!(
        paths
            .locations_exact(&path)
            .unwrap()
            .defined_location
            .line(),
        4
    );
}

#[test]
fn binary_key_follows_the_string_decoding_option() {
    let yaml = "!!binary b24=: ''\n'ON': good\n";
    for (ignore, name) in [(false, "on"), (true, "b24=")] {
        let options = options! { ignore_binary_tag_for_string: ignore };
        let (models, paths) = with_deserializer_from_str_with_options(yaml, options, |de| {
            de.deserialize_with_path_map::<BTreeMap<String, String>>()
        })
        .unwrap();
        assert_eq!(models[name], "");

        let path = PathKey::from(name);
        let key = paths.key_locations_exact(&path).unwrap();
        let value = paths.locations_exact(&path).unwrap();
        assert_eq!(coordinates(key.defined_location), (1, 10));
        assert_eq!(coordinates(value.defined_location), (1, 16));
        assert_eq!(paths.locations_for(&path), Some(value));
    }
}

#[test]
fn non_utf8_binary_key_keeps_its_base64_spelling() {
    let (data, paths) = parse::<BTreeMap<serde_bytes::ByteBuf, u8>>("!!binary /w==: 7\n");
    assert_eq!(data[&serde_bytes::ByteBuf::from(vec![0xff])], 7);
    let key = PathKey::from("/w==");
    assert_eq!(
        coordinates(paths.key_locations_exact(&key).unwrap().defined_location),
        (1, 10)
    );
    assert_eq!(
        coordinates(paths.locations_exact(&key).unwrap().defined_location),
        (1, 16)
    );
}

#[test]
fn strict_fallback_skips_fuzzy_matches_even_at_intermediate_ancestors() {
    let (_, paths) = parse::<serde_json::Value>("models:\n  model-x: available\n");
    let models = PathKey::from("models");
    let sibling = models.clone().join_key("model-x");
    let missing = models.clone().join_key("model_x");
    assert_eq!(paths.key_locations_exact(&missing), None);
    assert_eq!(paths.locations_exact(&missing), None);
    let parent = paths.locations_exact(&models).unwrap();
    let sibling = paths.locations_exact(&sibling).unwrap();
    assert_ne!(sibling, parent);
    assert_eq!(paths.locations_for(&missing), Some(sibling));
    assert_eq!(paths.locations_exact_or_ancestor(&missing), Some(parent));
    let child = missing.join_key("ports").join_index(0);
    assert_eq!(paths.locations_exact_or_ancestor(&child), Some(parent));
}

#[test]
fn strict_fallback_distinguishes_numeric_keys_from_indices_and_stops_at_the_root() {
    let (_, paths) = parse::<Vec<u8>>("[7]");
    let root = PathKey::new();
    let start = paths.locations_exact(&root).unwrap();
    let index = root.clone().join_index(0);
    let key = root.clone().join_key("0");
    assert_ne!(paths.locations_exact(&index).unwrap(), start);
    assert_eq!(paths.key_locations_exact(&root), None);
    assert_eq!(paths.key_locations_exact(&index), None);
    assert_eq!(paths.locations_exact_or_ancestor(&key), Some(start));
    assert_eq!(paths.locations_exact_or_ancestor(&root), Some(start));

    let (_, empty) = parse::<Option<u8>>("");
    assert_eq!(empty.locations_exact_or_ancestor(&key), None);
    assert_eq!(empty.locations_exact_or_ancestor(&root), None);
}
