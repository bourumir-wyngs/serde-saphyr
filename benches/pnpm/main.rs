//! Run `cargo bench --bench pnpm` to deserialize pnpm's large v9 lockfile.
//!
//! Read the whole document on one thread. pnpm's own benchmark also splits
//! sections across workers and builds its application types. See README.md
//! here for the fixture's provenance and LICENSE for its MIT notice.

use divan::{Bencher, black_box};
use serde::Deserialize;
use std::collections::HashMap;

const YAML: &str = include_str!("lockfile-v9.yaml");

fn main() {
    divan::main();
}

// Model the fields in this fixture without depending on pnpm's workspace.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lockfile {
    lockfile_version: String,
    settings: HashMap<String, bool>,
    importers: HashMap<String, Importer>,
    packages: HashMap<String, Package>,
    snapshots: HashMap<String, Snapshot>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Importer {
    dependencies: HashMap<String, Dependency>,
    dev_dependencies: HashMap<String, Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    specifier: String,
    version: String,
}

#[derive(Deserialize)]
struct Resolution {
    integrity: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Package {
    resolution: Resolution,
    engines: Option<HashMap<String, String>>,
    peer_dependencies: Option<HashMap<String, String>>,
    peer_dependencies_meta: Option<HashMap<String, HashMap<String, bool>>>,
    has_bin: Option<bool>,
    deprecated: Option<String>,
    os: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Snapshot {
    dependencies: HashMap<String, String>,
    optional_dependencies: HashMap<String, String>,
    transitive_peer_dependencies: Vec<String>,
    optional: bool,
}

fn check_fixture(doc: &Lockfile) {
    assert_eq!(doc.lockfile_version, "9.0");
    assert!(doc.settings["autoInstallPeers"]);
    assert_eq!(doc.importers.len(), 1);
    let root = &doc.importers["."];
    assert_eq!(root.dependencies.len(), 109);
    assert_eq!(root.dev_dependencies["nan-as"].specifier, "^1.6.1");
    let autoprefixer = &root.dependencies["autoprefixer"];
    assert_eq!(autoprefixer.version, "10.5.0(postcss@8.5.10)");

    let packages = &doc.packages;
    assert_eq!(packages.len(), 1341);
    let yaml = &packages["yaml@2.8.3"];
    assert!(yaml.resolution.integrity.starts_with("sha512-"));
    assert_eq!(yaml.engines.as_ref().unwrap()["node"], ">= 14.6");
    assert_eq!(yaml.has_bin, Some(true));
    let ajv = &packages["ajv-formats@2.1.1"];
    assert_eq!(ajv.peer_dependencies.as_ref().unwrap()["ajv"], "^8.0.0");
    let meta = ajv.peer_dependencies_meta.as_ref().unwrap();
    assert!(meta["ajv"]["optional"]);
    let fsevents = &packages["fsevents@1.2.13"];
    assert_eq!(fsevents.os.as_ref().unwrap(), &["darwin"]);
    assert!(fsevents.deprecated.is_some());

    let snapshots = &doc.snapshots;
    assert_eq!(snapshots.len(), 1341);
    assert!(snapshots["bindings@1.5.0"].optional);
    let formats = &snapshots["ajv-formats@2.1.1(ajv@8.18.0)"];
    assert_eq!(formats.optional_dependencies["ajv"], "8.18.0");
    let babel = &snapshots["@babel/core@7.29.0"];
    assert_eq!(babel.transitive_peer_dependencies, ["supports-color"]);
    let yargs = &snapshots["yargs@7.1.2"];
    assert_eq!(yargs.dependencies["yargs-parser"], "5.0.1");
}

#[divan::bench]
fn deserialize_lockfile_v9(bencher: Bencher) {
    let parse = || serde_saphyr::from_str::<Lockfile>(black_box(YAML)).unwrap();
    check_fixture(&parse());
    bencher.bench(parse);
}
