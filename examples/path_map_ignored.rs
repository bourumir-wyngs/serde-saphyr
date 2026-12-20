//! Warn about unknown keys while still loading the settings we understand.
//! Run with `cargo run --example path_map_ignored --features path_map`.
//!
//! The second server has an obsolete setting. Its key is on line 4, but
//! its value starts on line 5. Point the reader at the key to remove.

use serde::Deserialize;
use serde_ignored::Path;
use serde_saphyr::{Error, path_map::PathKey, with_deserializer_from_str};

const YAML: &str = "servers:
  - port: 80
  - port: 443
    old.tls:
      enabled: true
";

#[derive(Deserialize)]
struct Config {
    servers: Vec<Server>,
}

#[derive(Deserialize)]
struct Server {
    port: u16,
}

/// Load both servers and warn about settings that Serde skipped.
///
/// `serde_ignored` reports `old.tls` as one key in the second server.
/// The path map points the warning at that key on line 4, even though its
/// value starts on line 5. Both ports still appear in the output.
fn main() -> Result<(), Error> {
    for (i, line) in YAML.lines().enumerate() {
        println!("{:2} | {line}", i + 1);
    }
    let (config, warnings) = load(YAML)?;
    for warning in warnings {
        println!("{warning}");
    }
    for server in config.servers {
        println!("Configured port {}", server.port);
    }
    Ok(())
}

fn load(yaml: &str) -> Result<(Config, Vec<String>), Error> {
    let mut ignored = Vec::new();
    let (config, paths) = with_deserializer_from_str(yaml, |de| {
        // Run the adapter inside the recorder so both see the same YAML.
        de.with_path_map(|de| {
            serde_ignored::deserialize(de, |path| {
                // The adapter lends us the path only during this callback.
                // Save the key and an owned path for lookup after parsing.
                let lookup = yaml_path(&path);
                if let Path::Map { key, .. } = path {
                    ignored.push((key, lookup));
                }
            })
        })
    })?;

    let mut warnings = Vec::new();
    for (key, path) in ignored {
        let message = format!("Unknown setting {key:?}");
        // A nearby field could be perfectly valid. If we cannot locate the
        // exact key, keep the warning without guessing a line number.
        match path.and_then(|p| paths.key_locations_exact(&p)) {
            Some(site) => {
                let loc = site.reference_location;
                warnings.push(format!("{}:{}: {message}", loc.line(), loc.column()));
            }
            None => warnings.push(message),
        }
    }
    Ok((config, warnings))
}

// Walk the parents first to build the path from the root. Splitting the
// displayed path on dots would turn the single key "old.tls" into two keys.
fn yaml_path(path: &Path<'_>) -> Option<PathKey> {
    match path {
        Path::Root => Some(PathKey::new()),
        Path::Seq { parent, index } => Some(yaml_path(parent)?.join_index(*index)),
        Path::Map { parent, key } => Some(yaml_path(parent)?.join_key(key.as_str())),
        // These Rust wrappers add no YAML segment.
        Path::Some { parent } | Path::NewtypeStruct { parent } => yaml_path(parent),
        // The adapter omits the variant name, which may be a YAML key.
        Path::NewtypeVariant { .. } => None,
    }
}

#[test]
fn warning_points_to_the_dotted_key_above_its_value() {
    let (config, warnings) = load(YAML).unwrap();
    assert_eq!(config.servers[1].port, 443);
    assert_eq!(warnings, [r#"4:5: Unknown setting "old.tls""#]);
}
