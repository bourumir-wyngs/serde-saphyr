#![cfg(feature = "deserialize")]

use serde::Deserialize;

#[cfg(feature = "path_map")]
mod path_map_tests {
    use super::*;
    use serde::de::DeserializeSeed;
    use serde_saphyr::Spanned;
    use serde_saphyr::path_map::PathKey;
    use std::collections::BTreeMap;

    #[test]
    fn borrowed_str_and_slice_keep_nested_value_locations() {
        #[derive(Deserialize)]
        struct Graph<'a> {
            #[serde(borrow)]
            nodes: BTreeMap<&'a str, Vec<&'a str>>,
        }

        let yaml = String::from("nodes:\n  on:\n    - first\n    - second\n");
        let from_str = serde_saphyr::with_deserializer_from_str(&yaml, |de| {
            de.deserialize_with_path_map::<Graph<'_>>()
        })
        .unwrap();
        let from_slice = serde_saphyr::with_deserializer_from_slice(yaml.as_bytes(), |de| {
            de.deserialize_with_path_map::<Graph<'_>>()
        })
        .unwrap();

        let path = PathKey::new()
            .join_key("nodes")
            .join_key("on")
            .join_index(1);
        let missing_child = path.clone().join_key("missing");
        for (graph, map) in [from_str, from_slice] {
            assert_eq!(graph.nodes["on"], ["first", "second"]);
            let offset = yaml.find("second").unwrap();
            assert_eq!(graph.nodes["on"][1].as_ptr(), yaml[offset..].as_ptr());

            let locations = map.locations_for(&path).unwrap();
            let value = locations.reference_location;
            assert_eq!((value.line(), value.column()), (4, 7));
            assert_eq!(map.locations_for(&missing_child), Some(locations));
            assert!(!map.contains_exact(&missing_child));
            assert_eq!(map.locations_exact(&missing_child), None);
        }
    }

    #[test]
    fn ignored_fields_and_exact_yaml_spellings_are_recorded() {
        #[derive(Deserialize)]
        struct Config<'a> {
            #[serde(rename = "userId")]
            user_id: &'a str,
        }

        let yaml = "userId: alice\nextra: null\nitems: []\n";
        let mut ignored = Vec::new();
        let (config, map) = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            de.with_path_map(|de| {
                serde_ignored::deserialize::<_, _, Config<'_>>(de, |path| {
                    ignored.push(path.to_string());
                })
            })
        })
        .unwrap();
        assert_eq!(config.user_id, "alice");
        assert_eq!(ignored, ["extra", "items"]);
        for key in ["extra", "items", "userId"] {
            assert!(map.contains_exact(&PathKey::new().join_key(key)));
        }
        let exact = map
            .locations_exact(&PathKey::new().join_key("userId"))
            .unwrap();
        let rust_name = PathKey::new().join_key("user_id");
        assert_eq!(map.locations_for(&rust_name), Some(exact));
        assert_eq!(map.locations_exact(&rust_name), None);
        assert!(!map.contains_exact(&rust_name));
    }

    #[test]
    fn spanned_preserves_descendant_paths_and_alias_origins() {
        type Settings = BTreeMap<String, Spanned<BTreeMap<String, u16>>>;
        let yaml = "defaults: &settings\n  retries: 3\n  port: 8080\ncopy: *settings\n";
        let (settings, map) = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            de.deserialize_with_path_map::<Settings>()
        })
        .unwrap();
        assert_eq!(settings["copy"].value["port"], 8080);
        let copy = PathKey::new().join_key("copy");
        let path = copy.clone().join_key("port");
        let port = map.locations_exact(&path).unwrap();
        assert_eq!(port.reference_location.line(), 4);
        assert_eq!(port.defined_location.line(), 3);
        let key = map.key_locations_exact(&path).unwrap();
        assert_eq!(key.reference_location, port.reference_location);
        assert_eq!(
            (key.defined_location.line(), key.defined_location.column()),
            (3, 3)
        );
        assert!(!map.contains_exact(&copy.join_key("value")));
    }

    #[test]
    fn a_key_can_be_an_alias_independently_of_its_value() {
        let yaml = "key: &k retries\n*k : 3\n";
        let (config, map) = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            de.deserialize_with_path_map::<BTreeMap<String, String>>()
        })
        .unwrap();
        assert_eq!(config["retries"], "3");
        let path = PathKey::new().join_key("retries");
        let key = map.key_locations_exact(&path).unwrap();
        let usage = key.reference_location;
        let definition = key.defined_location;
        assert_eq!((usage.line(), usage.column()), (2, 1));
        assert_eq!((definition.line(), definition.column()), (1, 9));
        let value = map.locations_exact(&path).unwrap();
        assert_eq!(value.reference_location, value.defined_location);
        let definition = value.defined_location;
        assert_eq!((definition.line(), definition.column()), (2, 6));
    }

    #[test]
    fn last_wins_records_the_surviving_key_and_value() {
        use serde_saphyr::{DuplicateKeyPolicy, options, with_deserializer_from_str_with_options};

        #[derive(Deserialize)]
        struct Config {
            port: u16,
        }

        let opts = options! { duplicate_keys: DuplicateKeyPolicy::LastWins };
        let yaml = "port: 80\nport: 443\n";
        let (config, map) = with_deserializer_from_str_with_options(yaml, opts, |de| {
            de.deserialize_with_path_map::<Config>()
        })
        .unwrap();
        assert_eq!(config.port, 443);
        let path = PathKey::new().join_key("port");
        let key = map.key_locations_exact(&path).unwrap().reference_location;
        let value = map.locations_exact(&path).unwrap().reference_location;
        assert_eq!((key.line(), key.column()), (2, 1));
        assert_eq!((value.line(), value.column()), (2, 7));
    }

    #[test]
    fn tagged_records_children_without_a_tag_segment() {
        use serde_saphyr::Tagged;

        let yaml = "ports: !tcp [80, 443]\n";
        let (config, map) = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            de.deserialize_with_path_map::<BTreeMap<String, Tagged<Vec<u16>>>>()
        })
        .unwrap();
        assert_eq!(config["ports"].1.as_deref(), Some("!tcp"));
        let ports = PathKey::new().join_key("ports");
        let second = map.locations_exact(&ports.clone().join_index(1)).unwrap();
        assert_eq!(second.defined_location.column(), 18);
        assert!(!map.contains_exact(&ports.join_key("tcp")));
    }

    #[cfg(feature = "comments")]
    #[test]
    fn commented_keeps_the_comment_and_records_the_child() {
        use serde_saphyr::Commented;

        let yaml = "ports: # public\n  - 443\n";
        let (config, map) = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            de.deserialize_with_path_map::<BTreeMap<String, Commented<Vec<u16>>>>()
        })
        .unwrap();
        assert_eq!(config["ports"].1, "public");
        let first = PathKey::new().join_key("ports").join_index(0);
        let loc = map.locations_exact(&first).unwrap().defined_location;
        assert_eq!((loc.line(), loc.column()), (2, 5));
    }

    #[test]
    fn merged_fields_use_the_alias_site_and_overrides_keep_their_own_location() {
        let yaml = "defaults: &d\n  port: 80\n  retries: 3\nserver:\n  <<: *d\n  port: 443\n";
        let (config, map) = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            de.deserialize_with_path_map::<BTreeMap<String, BTreeMap<String, u16>>>()
        })
        .unwrap();
        assert_eq!(config["server"]["retries"], 3);
        assert_eq!(config["server"]["port"], 443);

        let server = PathKey::new().join_key("server");
        let retries = server.clone().join_key("retries");
        let inherited = map.locations_exact(&retries).unwrap();
        let usage = inherited.reference_location;
        let definition = inherited.defined_location;
        assert_eq!((usage.line(), usage.column()), (5, 7));
        assert_eq!((definition.line(), definition.column()), (3, 12));
        let key = map.key_locations_exact(&retries).unwrap();
        assert_eq!(key.reference_location, usage);
        assert_eq!(
            (key.defined_location.line(), key.defined_location.column()),
            (3, 3)
        );
        let path = server.clone().join_key("port");
        let key = map.key_locations_exact(&path).unwrap();
        assert_eq!(key.reference_location, key.defined_location);
        assert_eq!(
            (key.defined_location.line(), key.defined_location.column()),
            (6, 3)
        );
        let port = map.locations_exact(&path).unwrap();
        assert_eq!(port.reference_location, port.defined_location);
        assert_eq!(port.defined_location.line(), 6);
        assert!(!map.contains_exact(&server.join_key("<<")));
    }

    #[test]
    fn scalar_root_records_the_value_after_leading_comments() {
        let (_, map) = serde_saphyr::with_deserializer_from_str("# comment\n42\n", |de| {
            de.deserialize_with_path_map::<u8>()
        })
        .unwrap();
        let root = map.locations_exact(&PathKey::new()).unwrap();
        assert_eq!(root.reference_location, root.defined_location);
        assert_eq!(root.defined_location.line(), 2);
        let missing = PathKey::new().join_key("missing");
        assert_eq!(map.locations_exact(&missing), None);
        assert_eq!(map.locations_for(&missing), Some(root));
    }

    #[test]
    fn only_actual_documents_have_a_root() {
        for (yaml, present) in [
            ("", false),
            ("# comment\n", false),
            ("null\n", true),
            ("---\n", true),
        ] {
            let (value, paths) = serde_saphyr::with_deserializer_from_str(yaml, |de| {
                de.deserialize_with_path_map::<Option<u8>>()
            })
            .unwrap();
            assert_eq!(value, None);
            assert_eq!(paths.contains_exact(&PathKey::new()), present, "{yaml:?}");
        }
    }

    #[test]
    fn path_adapter_keeps_the_error_path_when_recording_fails() {
        use serde_saphyr::Error;
        use std::error::Error as _;

        let err = serde_saphyr::with_deserializer_from_str("ports: [80, invalid]", |de| {
            de.with_path_map(|de| {
                serde_path_to_error::deserialize::<_, BTreeMap<String, Vec<u16>>>(de)
                    .map_err(Error::from_source)
            })
        })
        .unwrap_err();
        let source = err
            .source()
            .unwrap()
            .downcast_ref::<serde_path_to_error::Error<Error>>()
            .unwrap();
        assert_eq!(source.path().to_string(), "ports[1]");
    }

    #[test]
    fn stateful_seed_records_sequence_root_and_elements() {
        struct Append<'a>(&'a mut Vec<u8>);

        impl<'de> DeserializeSeed<'de> for Append<'_> {
            type Value = ();

            fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<(), D::Error> {
                self.0.extend(Vec::<u8>::deserialize(de)?);
                Ok(())
            }
        }

        let mut values = vec![1];
        let yaml = b"# comment\n- 2\n- 3\n";
        let ((), map) = serde_saphyr::with_deserializer_from_reader(&yaml[..], |de| {
            de.with_path_map(|de| Append(&mut values).deserialize(de))
        })
        .unwrap();
        assert_eq!(values, [1, 2, 3]);
        let root = PathKey::new();
        let start = map.locations_exact(&root).unwrap();
        assert_eq!(start.defined_location.line(), 2);
        assert_eq!(map.locations_for(&root.clone().join_index(2)), Some(start));
        assert!(!map.contains_exact(&root.clone().join_key("1")));
        let last = map.locations_exact(&root.join_index(1)).unwrap();
        assert_eq!(last.defined_location.line(), 3);
    }

    #[test]
    fn reader_map_preserves_alias_use_and_definition() {
        let yaml = b"original: &setting active\ncopy: *setting\n";
        let (settings, map) = serde_saphyr::with_deserializer_from_reader(&yaml[..], |de| {
            de.deserialize_with_path_map::<BTreeMap<String, String>>()
        })
        .unwrap();

        assert_eq!(settings["copy"], "active");
        let alias = map.locations_for(&PathKey::new().join_key("copy")).unwrap();
        assert_eq!(alias.reference_location.line(), 2);
        assert_eq!(alias.defined_location.line(), 1);
    }

    #[test]
    fn recording_preserves_typed_deserialization_errors() {
        let yaml = "- 8080\n- invalid\n";
        let ordinary =
            serde_saphyr::with_deserializer_from_str(yaml, |de| Vec::<u16>::deserialize(de))
                .unwrap_err();
        let recorded = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            de.deserialize_with_path_map::<Vec<u16>>()
        })
        .unwrap_err();

        assert_eq!(recorded.to_string(), ordinary.to_string());
        assert_eq!(recorded.locations(), ordinary.locations());
        let location = recorded.location().unwrap();
        assert_eq!((location.line(), location.column()), (2, 3));
    }
}

mod with_deserializer_tests {
    use super::*;
    use serde_saphyr::Error;
    use std::error::Error as _;
    use std::io;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Simple {
        x: i32,
    }

    #[test]
    fn from_str_basic() {
        let result: Simple =
            serde_saphyr::with_deserializer_from_str("x: 42", |de| Simple::deserialize(de))
                .unwrap();
        assert_eq!(result, Simple { x: 42 });
    }

    #[test]
    fn from_str_bom() {
        // UTF-8 BOM should be stripped
        let input = "\u{FEFF}x: 99";
        let result: Simple =
            serde_saphyr::with_deserializer_from_str(input, |de| Simple::deserialize(de)).unwrap();
        assert_eq!(result, Simple { x: 99 });
    }

    #[test]
    fn from_slice_basic() {
        let bytes = b"x: 7";
        let result: Simple =
            serde_saphyr::with_deserializer_from_slice(bytes, |de| Simple::deserialize(de))
                .unwrap();
        assert_eq!(result, Simple { x: 7 });
    }

    #[test]
    fn from_slice_invalid_utf8() {
        let bytes: &[u8] = &[0xFF, 0xFE, 0x00];
        let err = serde_saphyr::with_deserializer_from_slice(bytes, |de| Simple::deserialize(de))
            .unwrap_err();
        assert!(matches!(
            err.without_snippet(),
            serde_saphyr::Error::InvalidUtf8Input
        ));
    }

    #[test]
    fn from_reader_basic() {
        let data = b"x: 3";
        let cursor = std::io::Cursor::new(data);
        let result: Simple =
            serde_saphyr::with_deserializer_from_reader(cursor, |de| Simple::deserialize(de))
                .unwrap();
        assert_eq!(result, Simple { x: 3 });
    }

    #[test]
    fn from_str_multiple_documents_error() {
        let input = "x: 1\n---\nx: 2";
        let err = serde_saphyr::with_deserializer_from_str(input, |de| Simple::deserialize(de))
            .unwrap_err();
        assert!(matches!(
            err.without_snippet(),
            serde_saphyr::Error::MultipleDocuments { .. }
        ));
    }

    #[test]
    fn from_str_empty_eof() {
        // Empty input into bool should give EOF error
        let err =
            serde_saphyr::with_deserializer_from_str("", |de| bool::deserialize(de)).unwrap_err();
        assert!(matches!(
            err.without_snippet(),
            serde_saphyr::Error::Eof { .. }
        ));
    }

    #[test]
    fn from_str_with_options() {
        let opts = serde_saphyr::options! {};
        let result: Simple =
            serde_saphyr::with_deserializer_from_str_with_options("x: 5", opts, |de| {
                Simple::deserialize(de)
            })
            .unwrap();
        assert_eq!(result, Simple { x: 5 });
    }

    #[test]
    fn from_slice_with_options() {
        let opts = serde_saphyr::options! {};
        let result: Simple =
            serde_saphyr::with_deserializer_from_slice_with_options(b"x: 8", opts, |de| {
                Simple::deserialize(de)
            })
            .unwrap();
        assert_eq!(result, Simple { x: 8 });
    }

    #[test]
    fn from_reader_with_options() {
        let opts = serde_saphyr::options! {};
        let cursor = std::io::Cursor::new(b"x: 11");
        let result: Simple =
            serde_saphyr::with_deserializer_from_reader_with_options(cursor, opts, |de| {
                Simple::deserialize(de)
            })
            .unwrap();
        assert_eq!(result, Simple { x: 11 });
    }

    #[test]
    fn from_reader_empty_eof_without_snippet() {
        let opts = serde_saphyr::options! {
            with_snippet: false,
        };
        let cursor = std::io::Cursor::new(Vec::<u8>::new());
        let err = serde_saphyr::with_deserializer_from_reader_with_options(cursor, opts, |de| {
            bool::deserialize(de)
        })
        .unwrap_err();
        assert!(matches!(
            err.without_snippet(),
            serde_saphyr::Error::Eof { .. }
        ));
    }

    #[test]
    fn from_reader_multiple_documents_error() {
        let cursor = std::io::Cursor::new(b"x: 1\n---\nx: 2\n");
        let err = serde_saphyr::with_deserializer_from_reader(cursor, |de| Simple::deserialize(de))
            .unwrap_err();
        assert!(matches!(
            err.without_snippet(),
            serde_saphyr::Error::MultipleDocuments { .. }
        ));
    }

    #[test]
    fn from_str_trailing_garbage_after_document_end_errors() {
        let err = serde_saphyr::with_deserializer_from_str(
            "x: 12\n...\n@ not ignored after document end\n",
            |de| Simple::deserialize(de),
        )
        .unwrap_err();
        assert!(!matches!(
            err.without_snippet(),
            serde_saphyr::Error::MultipleDocuments { .. }
        ));
    }

    #[test]
    fn from_str_trailing_garbage_without_document_end_errors() {
        let err =
            serde_saphyr::with_deserializer_from_str("x: 1\n@\n", |de| Simple::deserialize(de))
                .unwrap_err();
        assert!(!err.to_string().is_empty());
    }

    #[test]
    fn callback_source_without_locations_stays_typed_and_private() {
        let err = serde_saphyr::with_deserializer_from_str("x: 42", |de| {
            Simple::deserialize(de)?;
            let err = Error::from_source(io::Error::other("private callback detail"));
            Err::<(), _>(err.with_locations(None))
        })
        .unwrap_err();

        let source = err.source().unwrap().downcast_ref::<io::Error>().unwrap();
        assert_eq!(source.to_string(), "private callback detail");
        assert_eq!(err.location(), None);
        assert_eq!(err.locations(), None);
        let rendered = err.to_string();
        assert!(!rendered.contains("private callback detail"));
        assert!(!rendered.contains("x: 42"));
    }

    #[test]
    fn callback_source_survives_an_empty_document() {
        let err = serde_saphyr::with_deserializer_from_str("", |de| {
            assert_eq!(Option::<Simple>::deserialize(de)?, None);
            Err::<(), _>(Error::from_source(io::Error::other("settings required")))
        })
        .unwrap_err();

        let source = err.source().unwrap().downcast_ref::<io::Error>().unwrap();
        assert_eq!(source.to_string(), "settings required");
    }

    #[test]
    fn unlocated_callback_error_does_not_read_ahead_for_a_snippet() {
        struct Reader<'a> {
            input: &'a [u8],
            callback_returned: &'a std::cell::Cell<bool>,
        }

        impl io::Read for Reader<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                assert!(!self.callback_returned.get(), "read after callback failure");
                self.input.read(buf)
            }
        }

        let callback_returned = std::cell::Cell::new(false);
        let reader = Reader {
            input: b"x: 42\n",
            callback_returned: &callback_returned,
        };
        let err = serde_saphyr::with_deserializer_from_reader(reader, |de| {
            Simple::deserialize(de)?;
            callback_returned.set(true);
            Err::<(), _>(Error::from_source(io::Error::other("settings rejected")))
        })
        .unwrap_err();
        assert!(err.source().unwrap().is::<io::Error>());
    }

    #[test]
    fn callback_path_error_keeps_its_type_and_both_alias_locations() {
        #[derive(Debug, Deserialize)]
        struct Settings {
            #[serde(rename = "defaults")]
            _defaults: String,
            #[serde(rename = "server")]
            _server: Simple,
        }

        let yaml = "defaults: &n eighty\n\n\n\n\nserver:\n  x: *n\n---\nx: 42\n";
        let err = serde_saphyr::with_deserializer_from_str(yaml, |de| {
            serde_path_to_error::deserialize::<_, Settings>(de).map_err(|source| {
                let locations = source.inner().locations();
                Error::from_source(source).with_locations(locations)
            })
        })
        .unwrap_err();

        let source = err
            .source()
            .unwrap()
            .downcast_ref::<serde_path_to_error::Error<Error>>()
            .unwrap();
        assert_eq!(source.path().to_string(), "server.x");
        assert!(matches!(source.inner(), Error::AliasError { .. }));
        let locations = err.locations().expect("copied alias locations");
        assert_eq!(Some(locations), source.inner().locations());
        assert_eq!(locations.defined_location.line(), 1);
        assert_eq!(locations.reference_location.line(), 7);
        assert_eq!(err.location(), Some(locations.reference_location));

        let rendered = err.to_string();
        assert!(rendered.contains("defaults: &n eighty"), "{rendered}");
        assert!(rendered.contains("x: *n"), "{rendered}");
        assert!(rendered.contains('^'), "{rendered}");
    }

    #[test]
    fn missing_field_keeps_sequence_index_and_mapping_location() {
        use serde_path_to_error::{Deserializer, Segment, Track};
        use serde_saphyr::{options, with_deserializer_from_str_with_options};

        #[derive(Debug, Deserialize)]
        struct Lock {
            #[serde(rename = "deployments")]
            _deployments: Vec<Deployment>,
        }

        #[derive(Debug, Deserialize)]
        struct Deployment {
            #[serde(rename = "target")]
            _target: String,
        }

        let yaml = "deployments:\n  - target: first\n  - kind: demo\n    name: second\n";
        let opts = options! { with_snippet: false };
        let mut track = Track::new();
        let err = with_deserializer_from_str_with_options(yaml, opts, |de| {
            Lock::deserialize(Deserializer::new(de, &mut track))
        })
        .unwrap_err();

        let Error::SerdeMissingField { field, .. } = err.original_error() else {
            panic!("expected a missing field, got {err:?}");
        };
        assert_eq!(*field, "target");
        let loc = err.location().unwrap();
        assert_eq!((loc.line(), loc.column()), (3, 5));

        // The absent field has no path segment. The path ends at the second item.
        let path = track.path();
        let mut segments = path.iter();
        assert!(matches!(segments.next(), Some(Segment::Map { key }) if key == "deployments"));
        assert!(matches!(segments.next(), Some(Segment::Seq { index: 1 })));
        assert!(segments.next().is_none());
    }
}
