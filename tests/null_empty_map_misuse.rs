#![cfg(feature = "deserialize")]

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::fmt;

#[derive(Debug)]
struct ValueBeforeKey;

impl<'de> Deserialize<'de> for ValueBeforeKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_map(ValueBeforeKeyVisitor)
    }
}

struct ValueBeforeKeyVisitor;

impl<'de> Visitor<'de> for ValueBeforeKeyVisitor {
    type Value = ValueBeforeKey;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a deliberately misordered map visitor")
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let _ = map.next_value::<IgnoredAny>()?;
        Ok(ValueBeforeKey)
    }
}

#[test]
fn empty_stream_map_visitor_misuse_returns_an_error() {
    assert!(serde_saphyr::from_str::<ValueBeforeKey>("").is_err());
}

#[test]
fn only_an_explicit_mapping_has_a_known_size_after_its_end() {
    struct EmptyMapHint;

    impl<'de> Visitor<'de> for EmptyMapHint {
        type Value = Option<usize>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an empty mapping")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            assert_eq!(map.size_hint(), None);
            assert!(map.next_key::<IgnoredAny>()?.is_none());
            assert!(map.next_value::<IgnoredAny>().is_err());
            Ok(map.size_hint())
        }
    }

    for (yaml, expected) in [("", None), ("---\n", None), ("{}", Some(0))] {
        let options = serde_saphyr::options! { null_as_string: true };
        let hint = serde_saphyr::with_deserializer_from_str_with_options(yaml, options, |de| {
            de.deserialize_map(EmptyMapHint)
        })
        .unwrap();
        assert_eq!(hint, expected, "{yaml:?}");
    }
}

#[test]
fn null_is_rejected_before_invoking_map_visitor() {
    let err = serde_saphyr::from_str::<ValueBeforeKey>("~").unwrap_err();

    match inner_error(&err) {
        serde_saphyr::Error::Unexpected { expected, location } => {
            assert_eq!(*expected, "mapping start");
            assert_eq!(location.line(), 1);
            assert_eq!(location.column(), 1);
        }
        other => panic!("expected a mapping type error, got {other:?}"),
    }
}

fn inner_error(err: &serde_saphyr::Error) -> &serde_saphyr::Error {
    match err {
        serde_saphyr::Error::WithSnippet { error, .. } => inner_error(error),
        err => err,
    }
}
