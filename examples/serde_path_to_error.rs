//! Two ways to combine a Serde path with a YAML source location.
//!
//! A path tells you which part of the Rust value Serde was reading. A location
//! tells you where to look in the YAML. Run both examples with
//! `cargo run --example serde_path_to_error`.
//!
//! - `show_snippet` prints the path and the offending source line. Use this
//!   when the reader is allowed to see the input.
//! - `parse_lock` records the path separately. Compare the raw diagnostics
//!   printed by `main` with the message built by `lock_message`.
//!
//! The inputs here are synthetic. Raw diagnostics can reveal private YAML
//! keys, values and nearby lines. Omit those prints when handling real secrets.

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

    // Compare the middle two inputs. The second deployment stays at index 1
    // even when both mappings share line 1. A line number alone cannot
    // identify which deployment needs attention.
    for yaml in [
        "deployments:\n  - kind: demo\n",
        "deployments:\n  - target: first\n  - kind: demo\n",
        "deployments: [{target: first}, {kind: demo}]\n",
        "deployments:\n  - target: [demo]\n",
    ] {
        // Use a fresh tracker for each document. path() consumes it.
        let mut track = Track::new();
        let err = parse_lock(yaml, &mut track).unwrap_err();
        let path = track.path();

        // For teaching only. The input includes every value, the path can
        // contain user-defined keys, and even a snippet-free error can quote
        // a rejected value. Debug output can expose additional details.
        eprintln!("\nYAML input\n{yaml}Path: {path}");
        eprintln!("Path segments: {path:?}");
        eprintln!("Exact deployment index: {:?}", deployment_index(&path));
        eprintln!("YAML error: {err}");
        eprintln!("Original error: {:?}", err.original_error());
        eprintln!("Locations: {:?}", err.locations());
        if let Some(loc) = err.location() {
            eprintln!("Line {}, column {}", loc.line(), loc.column());
        }

        // Only this message is intended for a UI that must omit YAML text.
        eprintln!("UI message: {}", lock_message(&err, &path));
    }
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
    // A snippet can show unrelated values on neighboring lines, such as
    // the host name next to the invalid port. Compare it with the inner error.
    eprintln!("YAML input\n{yaml}");
    eprintln!("Path: {}", path_error.path());
    eprintln!("Inner YAML error: {}", path_error.inner());
    eprintln!("Locations: {:?}", error.locations());
    eprintln!("With snippet:\n{error}");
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

fn parse_lock(yaml: &str, track: &mut Track) -> Result<Lock, Error> {
    // Disable the excerpt while retaining the location and typed error.
    let opts = options! { with_snippet: false };

    // The adapter borrows the caller's tracker and records the path there
    // on failure. The callback returns the original YAML error unchanged.
    with_deserializer_from_str_with_options(yaml, opts, |de| {
        Lock::deserialize(serde_path_to_error::Deserializer::new(de, track))
    })
}

fn lock_message(err: &Error, path: &Path) -> String {
    // The path identifies the item. The error supplies the missing field.
    // In 3.1, original_error() looks through snippet and alias wrappers.
    // With 3.0.0, match err directly for unwrapped errors and let wrapped
    // errors fall through to the generic message.
    // Only give specific advice when both pieces match our schema.
    let index = deployment_index(path);
    let message = match (err.original_error(), index) {
        (Error::SerdeMissingField { field, .. }, Some(i)) if *field == "target" => {
            // Serde counts from zero. Show the first deployment as 1.
            format!("Deployment {} needs a target", i + 1)
        }
        _ => "Invalid configuration".to_owned(),
    };

    // Ask the outer error for the location to preserve alias context.
    // A missing field has no token of its own, so the location points to
    // the first key in a block mapping or the opening `{` in flow style. This is
    // why the message says "near". Some errors have no location at all.
    match err.location() {
        Some(loc) => format!("{message}, near line {}.", loc.line()),
        None => format!("{message}."),
    }
}

#[cfg(test)]
fn message_for(yaml: &str) -> String {
    let mut track = Track::new();
    let err = parse_lock(yaml, &mut track).unwrap_err();
    lock_message(&err, &track.path())
}

#[test]
fn missing_target_in_second_deployment() {
    let yaml = "deployments:\n  - target: first\n  - private_key: secret\n";
    let message = message_for(yaml);
    assert_eq!(message, "Deployment 2 needs a target, near line 3.");
}

#[test]
fn two_deployments_on_one_line() {
    let yaml = "deployments: [{target: first}, {kind: demo}]\n";
    let message = message_for(yaml);
    assert_eq!(message, "Deployment 2 needs a target, near line 1.");
}

#[test]
fn wrong_type_uses_generic_message() {
    let yaml = "deployments:\n  - target: [secret]\n";
    let message = message_for(yaml);
    assert_eq!(message, "Invalid configuration, near line 2.");
}
