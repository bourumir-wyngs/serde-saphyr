#![cfg(feature = "deserialize")]

use serde::Deserialize;
use serde_saphyr::{TagPolicy, from_reader_with_options, from_str, options};

#[test]
fn timestamp_date_is_text_for_string_targets() {
    let yaml = "!!timestamp 2026-12-10";
    assert_eq!(from_str::<String>(yaml).unwrap(), "2026-12-10");
    assert_eq!(from_str::<&str>(yaml).unwrap(), "2026-12-10");
    assert!(from_str::<serde_json::Value>(yaml).is_err());
}

#[derive(Deserialize)]
struct Record {
    at: Option<String>,
}

#[test]
fn optional_timestamp_preserves_fraction_and_offset() {
    let yaml = "at: !<tag:yaml.org,2002:timestamp> '2026-12-10T12:30:00.1200+01:00'";
    let options = options! { tag_policy: TagPolicy::RejectUnsupported };
    let record: Record = from_reader_with_options(yaml.as_bytes(), options).unwrap();
    assert_eq!(record.at.as_deref(), Some("2026-12-10T12:30:00.1200+01:00"));
}

#[test]
fn optional_timestamp_distinguishes_null_from_tagged_text() {
    for yaml in ["{}", "at: null", "at: ~", "at: !!null null"] {
        assert_eq!(from_str::<Record>(yaml).unwrap().at, None);
    }
    assert!(from_str::<Record>("at: !!timestamp null").is_err());
}
