//! Demonstrates snippet rendering for YAML deserialization errors.
//!
//! # Single-location errors
//! Most errors have a single location and render with one snippet showing
//! where the error occurred.
//!
//! # Aliases and anchors
//! Alias errors label the use site and the anchor definition. When both fit
//! in the same excerpt, a caret marks the use and a dash marks the definition.
//! A distant definition gets a separate excerpt. The same layout applies to
//! validation errors when the `garde` feature is enabled.

#[cfg(feature = "garde")]
use garde::Validate;
use serde::Deserialize;
use serde_saphyr::Error;

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Cfg {
    base_scalar: serde_saphyr::Spanned<u64>,
    key: Vec<usize>,
}

fn main() {
    println!("=== Single-location error (standard snippet) ===\n");

    // Intentionally invalid YAML to demonstrate snippet rendering.
    let yaml = r#"
    base_scalar: -z123 # this should be a number
    key: [ 1, 2, 2 ]
"#;

    let cfg: Result<Cfg, Error> = serde_saphyr::from_str(yaml);
    match cfg {
        Ok(cfg) => println!("{:?}", cfg),
        Err(err) => eprintln!("{err}"),
    }

    println!("\n=== Alias error ===\n");

    // The anchor defines a valid value for one field,
    // but when the alias is used for a field expecting a different type, the
    // error shows BOTH locations.

    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Config {
        // First field expects u64 - anchor value 42 works here
        count: u64,
        // Second field expects bool - alias *val fails here
        flag: bool,
    }

    // YAML with anchor and alias - the anchor value (42) is valid for `count`,
    // but when *val is used for `flag` (bool), it fails at the alias site.
    let yaml_with_alias = r#"
count: &val 42
flag: *val
"#;

    println!("Parsing YAML with anchor (&val) and alias (*val):");
    println!("{}", yaml_with_alias);

    let result: Result<Config, Error> = serde_saphyr::from_str(yaml_with_alias);
    match result {
        Ok(cfg) => println!("Parsed: {:?}", cfg),
        Err(err) => {
            eprintln!("{err}");

            // Show the error structure
            println!("\n--- Error details ---");
            if let Some(loc) = err.location() {
                println!(
                    "Primary location: line {}, column {}",
                    loc.line(),
                    loc.column()
                );
            }
            if let Some(locs) = err.locations() {
                println!(
                    "Reference location: line {}, column {}",
                    locs.reference_location.line(),
                    locs.reference_location.column()
                );
                println!(
                    "Defined location: line {}, column {}",
                    locs.defined_location.line(),
                    locs.defined_location.column()
                );
            }
        }
    }

    #[cfg(feature = "garde")]
    validation_error_with_alias();
}

/// Demonstrates an aliased value that fails garde validation.
///
/// When an invalid value is defined with an anchor and referenced via alias,
/// the validation error shows both locations:
/// - Where the alias is used (and validation fails)
/// - Where the anchor originally defined the invalid value
#[cfg(feature = "garde")]
fn validation_error_with_alias() {
    println!("\n=== Validation error at an alias (garde) ===\n");

    // A struct with garde validation: second_string must have length >= 2
    #[derive(Debug, Deserialize, Validate)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    struct ValidatedConfig {
        #[garde(skip)]
        first_string: String,
        #[garde(length(min = 2))]
        second_string: String,
    }

    // YAML where an anchor defines a too-short string "x", and an alias uses it
    // for a field that requires length >= 2. The validation error will show
    // both where the alias is used AND where the anchor defined the value.
    let yaml = r#"
firstString: &short "x"
secondString: *short
"#;

    println!("Parsing YAML with anchor (&short) defining invalid value:");
    println!("{}", yaml);

    let result = serde_saphyr::from_str_valid::<ValidatedConfig>(yaml);
    match result {
        Ok(cfg) => println!("Parsed: {:?}", cfg),
        Err(err) => eprintln!("{err}"),
    }
}
