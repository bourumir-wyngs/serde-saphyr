//! Report several configuration problems after a single successful YAML parse.
//! Run with `cargo run --example path_map --features path_map`.
//!
//! Each worker pool needs a maximum at least as large as its minimum. A limit
//! of 4 works for the first pool but is too low for the second. The last two
//! pools both deserialize to `max_replicas: None` for different reasons.

use serde::Deserialize;
use serde_saphyr::{Error, Location, path_map::PathKey, with_deserializer_from_str};

const YAML: &str = "pools:
  - minReplicas: 1
    maxReplicas: &limit 4
  - minReplicas: 6
    maxReplicas: *limit
  - minReplicas: 2
    maxReplicas: null
  - minReplicas: 2
";

#[derive(Deserialize)]
struct Config {
    pools: Vec<Pool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pool {
    min_replicas: u16,
    // Accept both null and omission so we can report all problems together.
    max_replicas: Option<u16>,
}

/// Print the numbered YAML, then check every worker pool after one parse.
///
/// The second pool needs at least 6 replicas. Its diagnostic points to
/// `*limit` and to the value 4 defined at `&limit`. The last two pools both
/// have `None` in Rust. The path map locates the explicit `null` exactly
/// and points to the enclosing pool when `maxReplicas` is missing.
fn main() -> Result<(), Error> {
    // Number the sample lines so you can compare them with the diagnostics.
    for (i, line) in YAML.lines().enumerate() {
        println!("{:2} | {line}", i + 1);
    }
    println!();
    for message in check(YAML)? {
        println!("{message}");
    }
    Ok(())
}

fn check(yaml: &str) -> Result<Vec<String>, Error> {
    // Serde reads ordinary Rust types. A type error propagates through `?`.
    // On success we keep both the config and an owned map of YAML locations.
    let (config, paths) =
        with_deserializer_from_str(yaml, |de| de.deserialize_with_path_map::<Config>())?;

    let mut messages = Vec::new();
    for (i, pool) in config.pools.iter().enumerate() {
        // Only build a lookup path when we have a problem to report.
        if pool
            .max_replicas
            .is_some_and(|max| max >= pool.min_replicas)
        {
            continue;
        }

        // Start at the document root. Use zero-based indices and the YAML
        // spelling of each key, including the rename from max_replicas.
        let path = PathKey::new()
            .join_key("pools")
            .join_index(i)
            .join_key("maxReplicas");

        // In this schema only an explicit null has a location when the field
        // is None. A fallback lookup here could mistake the pool for its field.
        let exact = paths.locations_exact(&path);
        let problem = match pool.max_replicas {
            Some(max) => format!("is {max} but minReplicas is {}", pool.min_replicas),
            None if exact.is_some() => "cannot be null".to_owned(),
            None => "is missing".to_owned(),
        };
        let message = format!("pools[{i}].maxReplicas {problem}");

        if let Some(site) = exact {
            // For a literal both locations coincide. For an alias, point at
            // *limit in the failing pool first, then at the 4 after &limit.
            let here = position(site.reference_location);
            if site.reference_location == site.defined_location {
                messages.push(format!("{here}: {message}"));
            } else {
                let origin = position(site.defined_location);
                messages.push(format!("{here}: {message} (value defined at {origin})"));
            }
        } else if let Some(nearby) = paths.locations_exact_or_ancestor(&path) {
            // The field is missing. Point to the enclosing pool without
            // accidentally selecting a similarly spelled setting.
            let here = position(nearby.reference_location);
            messages.push(format!("near {here}: {message}"));
        } else {
            messages.push(message);
        }
    }
    Ok(messages)
}

fn position(location: Location) -> String {
    // Both coordinates start at one. Columns count characters.
    format!("{}:{}", location.line(), location.column())
}

#[test]
fn reports_alias_null_and_omission_in_source_order() {
    assert_eq!(
        check(YAML).unwrap(),
        [
            "5:18: pools[1].maxReplicas is 4 but minReplicas is 6 (value defined at 3:25)",
            "7:18: pools[2].maxReplicas cannot be null",
            "near 8:5: pools[3].maxReplicas is missing",
        ]
    );
}
