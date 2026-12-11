//! Preserve a typed Serde path error and use its YAML location to render a snippet.

use serde::Deserialize;
use serde_saphyr::Error;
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
