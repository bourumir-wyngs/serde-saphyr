//! Show a detailed YAML snippet or build a diagnostic without displaying input text.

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

    let error = serde_saphyr::with_deserializer_from_str(yaml, |de| {
        serde_path_to_error::deserialize::<_, Config>(de).map_err(|path_error| {
            let locations = path_error.inner().locations();
            Error::from_source(path_error).with_locations(locations)
        })
    })
    .expect_err("port must be a u16");

    // The source retains both the structured field path and the native YAML error.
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

// A missing field has no path segment. Its path ends at the item mapping.
fn deployment_index(path: &Path) -> Option<usize> {
    let mut segments = path.iter();
    let Segment::Map { key } = segments.next()? else {
        return None;
    };
    let Segment::Seq { index } = segments.next()? else {
        return None;
    };
    (key == "deployments" && segments.next().is_none()).then_some(*index)
}

fn parse_lock(yaml: &str) -> Result<Lock, String> {
    let opts = options! { with_snippet: false };
    let mut track = Track::new();

    // Track the path separately so the callback returns the native YAML error.
    with_deserializer_from_str_with_options(yaml, opts, |de| {
        Lock::deserialize(serde_path_to_error::Deserializer::new(de, &mut track))
    })
    .map_err(|err| {
        // Both the formatted error and the path can contain input text.
        // Only recognize the exact path deployments[index] and a known field.
        let index = deployment_index(&track.path());
        let message = match (err.original_error(), index) {
            (Error::SerdeMissingField { field, .. }, Some(i)) if *field == "target" => {
                format!("Deployment {} needs a target", i + 1)
            }
            _ => "Invalid configuration".to_owned(),
        };

        // Read the location from the outer error to retain alias context.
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
