//! Exercise derive-generated deserializers at the minimum supported Serde version.

use serde::Deserialize;
use serde_saphyr::{Spanned, from_str, from_str_with_options, options};

#[test]
fn flattened_fields_keep_tagged_values_and_wide_integers() {
    #[derive(Debug, Deserialize, PartialEq)]
    enum Shape {
        Circle(u8),
    }

    #[derive(Deserialize)]
    struct Fields {
        shape: Shape,
        number: Spanned<u128>,
    }

    #[derive(Deserialize)]
    struct Flat {
        #[serde(flatten)]
        fields: Fields,
    }

    let flat: Flat = from_str("shape: !Circle 5\nnumber: 7\n").unwrap();
    assert_eq!(flat.fields.shape, Shape::Circle(5));
    assert_eq!(flat.fields.number.value, 7);
}

#[test]
fn a_wide_integer_still_matches_the_first_untagged_variant() {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Wide(Spanned<u128>),
        Narrow(u64),
    }

    match from_str::<Number>("7").unwrap() {
        Number::Wide(value) => assert_eq!(value.value, 7),
        Number::Narrow(value) => panic!("lost wide match for {value}"),
    }
}

#[test]
fn local_tags_leave_the_internal_discriminator_visible() {
    #[derive(Deserialize)]
    #[serde(tag = "kind")]
    enum Config {
        Item { number: Spanned<i128> },
    }

    let opts = options! { local_tags_as_maps: true };
    let yaml = "!Config {kind: Item, number: -7}";
    let Config::Item { number } = from_str_with_options(yaml, opts).unwrap();
    assert_eq!(number.value, -7);
}

#[test]
fn a_flattened_spanned_option_claims_its_fields() {
    #[derive(Debug, Deserialize, PartialEq)]
    struct Limits {
        retries: u32,
    }

    #[derive(Deserialize)]
    struct Config {
        #[serde(flatten)]
        limits: Spanned<Option<Limits>>,
    }

    let config: Config = from_str("retries: 3\n").unwrap();
    assert_eq!(config.limits.value, Some(Limits { retries: 3 }));
    let empty: Config = from_str("{}").unwrap();
    assert_eq!(empty.limits.value, None);
}
