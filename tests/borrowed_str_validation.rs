#![cfg(all(feature = "serialize", feature = "deserialize"))]
use serde::Deserialize;
use serde_saphyr::{Error, from_str_with_options};

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct BorrowedStr<'a> {
    s: &'a str,
}

#[test]
fn decoded_field_names_and_owned_values_allow_borrowing_a_sibling() {
    #[derive(Deserialize)]
    struct Endpoint<'a> {
        host: &'a str,
        name: String,
    }

    let yaml = "name: !!binary d2Vi\n\"ho\\x73t\": localhost\n";
    let endpoint: Endpoint<'_> = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(endpoint.host, "localhost");
    assert_eq!(endpoint.name, "web");
}

#[test]
fn borrowed_str_respects_no_schema_quoting_rules() {
    let yaml = "s: true\n";
    let opts = serde_saphyr::options! { no_schema: true };

    let err = from_str_with_options::<BorrowedStr<'_>>(yaml, opts).unwrap_err();
    assert!(matches!(
        err.without_snippet(),
        Error::QuotingRequired { value, .. } if value == "true"
    ));
}

#[test]
fn borrowed_str_does_not_accept_raw_binary_payload() {
    let yaml = "s: !!binary aGVsbG8=\n";

    let err = serde_saphyr::from_str::<BorrowedStr<'_>>(yaml).unwrap_err();
    assert!(matches!(
        err.without_snippet(),
        Error::CannotBorrowTransformedString { .. }
    ));
}
