//! Two ways to combine a Serde path with a YAML source location.
//!
//! A path tells you which part of the Rust value Serde was reading. A location
//! tells you where to look in the YAML. Run both examples with
//! `cargo run --example serde_path_to_error`.
//!
//! - `show_snippet` prints the path and the offending source line. Use this
//!   when the reader is allowed to see the input.
//! - `parse_lock` builds a message from fixed phrases and numbers. Use this
//!   when the YAML may contain secrets or user-supplied keys.

use serde::Deserialize;
use serde_path_to_error::{Path, Segment, Track};
use serde_saphyr::{Error, options, with_deserializer_from_str_with_options};
use std::error::Error as _;

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Config {
    server: Server,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Server {
    host: String,
    port: u16,
}

fn main() {
    show_snippet();

    // The first item has a `kind` but no `target`. Expect this message:
    // Deployment 1 needs a target, near line 2.
    let error = parse_lock("deployments:\n  - kind: demo\n").unwrap_err();
    eprintln!("{error}");
}

fn show_snippet() {
    // `port` is intentionally invalid: it's a string but we expect `u16`.
    let yaml = r#"
        server:
          host: localhost
          port: "oops"
    "#;

    // The adapter follows Serde through Config and Server. When reading
    // "oops" as a u16 fails, it wraps the YAML error with the path server.port.
    let error = serde_saphyr::with_deserializer_from_str(yaml, |de| {
        serde_path_to_error::deserialize::<_, Config>(de).map_err(|path_error| {
            // The callback must return a serde_saphyr::Error. Keep the adapter's
            // error as its source so callers can still inspect the path. Copy
            // the locations so the outer error can highlight the YAML for us.
            let locations = path_error.inner().locations();
            Error::from_source(path_error).with_locations(locations)
        })
    })
    .expect_err("port must be a u16");

    // source() returns a trait object. We know which concrete error we stored
    // above, so we can downcast it and use path() and inner() again. Formatting
    // the error into a string inside the callback would lose that information.
    let path_error = error
        .source()
        .and_then(|source| source.downcast_ref::<serde_path_to_error::Error<Error>>())
        .expect("the callback preserved its path error");
    assert_eq!(path_error.path().to_string(), "server.port");
    assert_eq!(error.locations(), path_error.inner().locations());
    eprintln!("Field {}\n{error}", path_error.path());
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Lock {
    deployments: Vec<Deployment>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Deployment {
    target: String,
}

// Serde discovers a missing field only after it finishes reading the mapping.
// It never visited a value for `target`, so the path ends at deployments[0].
// By contrast, a present value of the wrong type gives deployments[0].target.
// Match the segments directly so a YAML key containing dots or brackets cannot
// be mistaken for a nested path.
fn deployment_index(path: &Path) -> Option<usize> {
    let mut segments = path.iter();
    let Segment::Map { key } = segments.next()? else {
        return None;
    };
    let Segment::Seq { index } = segments.next()? else {
        return None;
    };
    // Reject longer paths too. A nested object might also require a `target`.
    (key == "deployments" && segments.next().is_none()).then_some(*index)
}

fn parse_lock(yaml: &str) -> Result<Lock, String> {
    // Disabling snippets removes the source excerpt. The error message can
    // still quote a value, and a path can contain arbitrary mapping keys.
    // We therefore never print either one in this example.
    let opts = options! { with_snippet: false };
    let mut track = Track::new();

    // Here we want to match the YAML error directly. The adapter borrows
    // `track` during deserialization and records the path there on failure.
    // The callback can then return the original error unchanged.
    with_deserializer_from_str_with_options(yaml, opts, |de| {
        Lock::deserialize(serde_path_to_error::Deserializer::new(de, &mut track))
    })
    .map_err(|err| {
        // The path identifies the item. The error supplies the missing field.
        // original_error() looks through wrappers such as YAML alias errors.
        // Only give specific advice when both pieces match our schema.
        let index = deployment_index(&track.path());
        let message = match (err.original_error(), index) {
            (Error::SerdeMissingField { field, .. }, Some(i)) if *field == "target" => {
                // Serde counts from zero. Show the first deployment as 1.
                format!("Deployment {} needs a target", i + 1)
            }
            _ => "Invalid configuration".to_owned(),
        };

        // Ask the outer error for the location to preserve alias context.
        // A missing field has no token of its own, so the location points to
        // the start of the item's mapping (the key `kind` in main). This is
        // why the message says "near". Some errors have no location at all.
        match err.location() {
            Some(loc) => format!("{message}, near line {}.", loc.line()),
            None => format!("{message}."),
        }
    })
}

#[test]
fn missing_target_in_second_deployment() {
    let yaml = "deployments:\n  - target: first\n  - private_key: secret\n";
    assert_eq!(
        parse_lock(yaml).unwrap_err(),
        "Deployment 2 needs a target, near line 3."
    );
}

#[test]
fn wrong_type_does_not_expose_input() {
    let yaml = "deployments:\n  - target: [secret]\n";
    assert_eq!(
        parse_lock(yaml).unwrap_err(),
        "Invalid configuration, near line 2."
    );
}
