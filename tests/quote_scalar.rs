#![cfg(feature = "serialize")]

use serde_saphyr::quote_scalar;
use std::borrow::Cow;

#[test]
fn borrows_plain_values_without_wrapping() {
    let long = "compiler ".repeat(20);
    for input in ["gcc", "hello world", "a#b", long.trim_end()] {
        assert!(matches!(quote_scalar(input), Cow::Borrowed(s) if s == input));
    }
}

#[test]
fn quotes_ambiguous_values_and_flow_delimiters() {
    for input in ["", ".nan", ".inf", "@cc", "on", "12", "a,b", "a[b]"] {
        let quoted = quote_scalar(input);
        assert!(matches!(quoted, Cow::Owned(_)));
        assert_eq!(quoted, format!("\"{input}\""));
    }
}

#[test]
fn escapes_line_breaks_and_special_characters() {
    let quoted = quote_scalar("a\"b\\c\n\t\0\u{2028}");
    assert_eq!(quoted, r#""a\"b\\c\n\t\0\L""#);
}

#[cfg(feature = "deserialize")]
#[test]
fn round_trips_as_a_string_in_block_and_flow_values() {
    for input in [
        "gcc",
        ".nan",
        ".inf",
        "@cc",
        "on",
        "true",
        "null",
        "12",
        "",
        " a ",
        "a,b",
        "a[b]",
        "a{b}",
        "a: b",
        "a # b",
        "a#b",
        "a\"b\\c\r\n\u{feff}",
    ] {
        let value = quote_scalar(input);
        let yaml = format!("block: {value} # note\nflow: [{value}, tail]\n");
        let parsed: serde_json::Value = serde_saphyr::from_str(&yaml).unwrap();
        let expected = serde_json::json!({"block": input, "flow": [input, "tail"]});
        assert_eq!(parsed, expected, "{yaml}");
    }
}
