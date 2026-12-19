#![cfg(feature = "path_map")]

use serde::Deserialize;
use serde_saphyr::path_map::{PathKey, PathMap};
use serde_saphyr::{Location, with_deserializer_from_str};

#[derive(Debug, Deserialize, PartialEq)]
enum Connection {
    Tcp { port: u16 },
    Range(u16, u16),
    Ports(Vec<u16>),
    Port(u16),
}

#[derive(Deserialize)]
struct Config {
    connection: Connection,
    timeout: u16,
}

fn parse<'de, T: Deserialize<'de>>(yaml: &'de str) -> (T, PathMap) {
    with_deserializer_from_str(yaml, |de| de.deserialize_with_path_map::<T>()).unwrap()
}

fn coordinates(location: Location) -> (u64, u64) {
    (location.line(), location.column())
}

#[test]
fn variant_names_are_path_segments_only_when_written_as_keys() {
    let connection = PathKey::new().join_key("connection");
    let tcp = connection.clone().join_key("Tcp");
    for (yaml, payload, other, port) in [
        (
            "connection:\n  Tcp:\n    port: 8080\ntimeout: 30\n",
            &tcp,
            &connection,
            (3, 11),
        ),
        (
            "connection: !Tcp\n  port: 8080\ntimeout: 30\n",
            &connection,
            &tcp,
            (2, 9),
        ),
    ] {
        let (config, paths) = parse::<Config>(yaml);
        assert_eq!(config.connection, Connection::Tcp { port: 8080 });
        assert_eq!(config.timeout, 30);
        assert!(paths.contains_exact(payload));
        let key = paths.key_locations_exact(payload).unwrap();
        assert_eq!(
            coordinates(key.defined_location),
            if payload == &tcp { (2, 3) } else { (1, 1) }
        );
        if payload == &connection {
            assert_eq!(paths.key_locations_exact(&tcp), None);
        }
        let loc = paths
            .locations_exact(&payload.clone().join_key("port"))
            .unwrap();
        assert_eq!(coordinates(loc.defined_location), port);
        assert!(!paths.contains_exact(&other.clone().join_key("port")));
        assert!(paths.contains_exact(&PathKey::new().join_key("timeout")));
        assert!(!paths.contains_exact(&tcp.clone().join_key("timeout")));
    }
}

#[test]
fn tuple_payload_preserves_alias_locations_in_live_and_replayed_sequences() {
    let connection = PathKey::new().join_key("connection");
    for (yaml, payload, alias) in [
        (
            "timeout: &n 30\nconnection:\n  Range: [*n, 80]\n",
            connection.clone().join_key("Range"),
            (3, 11),
        ),
        (
            "timeout: &n 30\nconnection: !Range [*n, 80]\n",
            connection,
            (2, 21),
        ),
    ] {
        let (config, paths) = parse::<Config>(yaml);
        assert_eq!(config.connection, Connection::Range(30, 80));
        let first = paths
            .locations_exact(&payload.clone().join_index(0))
            .unwrap();
        assert_eq!(coordinates(first.reference_location), alias);
        assert_eq!(coordinates(first.defined_location), (1, 13));
        let second = paths.locations_exact(&payload.join_index(1)).unwrap();
        assert_eq!(second.reference_location, second.defined_location);
    }
}

#[test]
fn root_newtype_records_the_payload_and_its_children() {
    let root = PathKey::new();
    let (value, paths) = parse::<Connection>("Port: 443\n");
    assert_eq!(value, Connection::Port(443));
    let path = root.clone().join_key("Port");
    let key = paths.key_locations_exact(&path).unwrap();
    assert_eq!(coordinates(key.defined_location), (1, 1));
    let port = paths.locations_exact(&path).unwrap();
    assert_eq!(coordinates(port.defined_location), (1, 7));
    assert_eq!(
        coordinates(paths.locations_exact(&root).unwrap().defined_location),
        (1, 1)
    );

    for (yaml, payload) in [
        ("Ports: [80, 443]\n", root.clone().join_key("Ports")),
        ("!Ports [80, 443]\n", root),
    ] {
        let (value, paths) = parse::<Connection>(yaml);
        assert_eq!(value, Connection::Ports(vec![80, 443]));
        assert!(paths.contains_exact(&payload));
        let port = paths.locations_exact(&payload.join_index(1)).unwrap();
        assert_eq!(coordinates(port.defined_location), (1, 13));
    }
}

#[cfg(feature = "garde")]
mod validation {
    use super::coordinates;
    use serde::Deserialize;
    use serde_saphyr::{Error, from_str_valid, path_map::PathKey};

    #[derive(Debug, Deserialize, garde::Validate)]
    enum Endpoint {
        Ports(#[garde(inner(range(min = 1)))] Vec<u16>),
        Group(
            #[garde(inner(range(min = 1)))] Vec<u16>,
            #[garde(range(min = 1))] u16,
        ),
        Tcp {
            #[garde(range(min = 1))]
            port: u16,
        },
    }

    #[track_caller]
    fn assert_location(error: &Error, expected: (u64, u64)) {
        let Error::ValidationError {
            issues, locations, ..
        } = error.without_snippet()
        else {
            panic!("expected validation error, got {error:?}");
        };
        assert_eq!(issues.len(), 1);
        let loc = error.locations().expect("validation location");
        assert_eq!(coordinates(loc.defined_location), expected);
        assert_eq!(locations.locations_for(&issues[0].path), Some(loc));
    }

    #[test]
    fn newtype_slot_does_not_select_the_first_sequence_item() {
        // Garde reports [0][1], but only [1] indexes the YAML sequence.
        for yaml in ["!Ports [80, 0]\n", "Ports: [80, 0]\n"] {
            let error = from_str_valid::<Endpoint>(yaml).unwrap_err();
            assert_location(&error, (1, 13));
        }
    }

    #[test]
    fn tuple_slot_preserves_the_outer_sequence_index() {
        // The same garde path [0][1] now contains two real YAML indices.
        for yaml in ["!Group [[80, 0], 42]\n", "Group: [[80, 0], 42]\n"] {
            let error = from_str_valid::<Endpoint>(yaml).unwrap_err();
            assert_location(&error, (1, 14));
        }
    }

    #[test]
    fn struct_payload_does_not_replace_the_enum_root() {
        let error = from_str_valid::<Endpoint>("Tcp:\n  port: 0\n").unwrap_err();
        assert_location(&error, (2, 9));
        let Error::ValidationError { locations, .. } = error.without_snippet() else {
            panic!("expected validation error, got {error:?}");
        };
        let root = locations.locations_exact(&PathKey::new()).unwrap();
        assert_eq!(coordinates(root.defined_location), (1, 1));
    }

    #[test]
    fn nested_struct_variant_locates_the_field_in_both_yaml_forms() {
        #[derive(Debug, Deserialize, garde::Validate)]
        struct Config {
            #[garde(dive)]
            connection: Endpoint,
        }

        for (yaml, expected) in [
            ("connection:\n  Tcp:\n    port: 0\n", (3, 11)),
            ("connection: !Tcp\n  port: 0\n", (2, 9)),
        ] {
            let error = from_str_valid::<Config>(yaml).unwrap_err();
            assert_location(&error, expected);
        }
    }
}
