// Detect moved and removed configuration keys while loading the current schema.
// Run with `cargo run --example path_map_migration --features path_map`.
//
// This simplified Dufs configuration shows two changes. `sort` moved under
// `set`, and `external-symlinks` replaced `allow-symlink`. Report both
// changes together so the user can fix the file in one edit.

use serde::Deserialize;
use serde_saphyr::{path_map::PathKey, with_deserializer_from_str};

const LEGACY: &str = "sort: null
allow-symlink:
  false
";

const CURRENT: &str = "set:
  sort: size
external-symlinks: false
";

// Let Serde ignore extra keys. With deny_unknown_fields, the first old
// key would stop deserialization before we could collect the diagnostics.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Config {
    set: Settings,
    external_symlinks: bool,
}

#[derive(Debug, Default, Deserialize)]
struct Settings {
    sort: Option<String>,
}

fn main() {
    for yaml in [LEGACY, CURRENT] {
        for (i, line) in yaml.lines().enumerate() {
            println!("{:2} | {line}", i + 1);
        }
        match load(yaml) {
            Ok(config) => {
                let sort = config.set.sort.as_deref().unwrap_or("name");
                let external = config.external_symlinks;
                println!("Sort by {sort}, external symlinks enabled = {external}");
            }
            Err(message) => println!("{message}"),
        }
        println!();
    }
}

fn load(yaml: &str) -> Result<Config, String> {
    let parsed = with_deserializer_from_str(yaml, |de| de.deserialize_with_path_map::<Config>());
    let (config, paths) = parsed.map_err(|err| err.to_string())?;

    // Look up each old name at the root. This catches even `sort: null`
    // and leaves `set.sort` alone. The key tells us where to point when
    // its value starts on a different line.
    let mut problems = Vec::new();
    for (key, advice) in [
        ("sort", "belongs under `set`"),
        (
            "allow-symlink",
            "was removed. Use `external-symlinks` instead",
        ),
    ] {
        if let Some(site) = paths.key_locations_exact(&PathKey::from(key)) {
            let here = site.reference_location;
            let (line, column) = (here.line(), here.column());
            problems.push(format!("{line}:{column}: `{key}` {advice}"));
        }
    }

    if problems.is_empty() {
        Ok(config)
    } else {
        Err(problems.join("\n"))
    }
}
