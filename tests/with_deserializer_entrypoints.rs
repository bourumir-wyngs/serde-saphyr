#![cfg(feature = "deserialize")]

use serde::Deserialize;

#[cfg(feature = "path_map")]
mod path_map_tests {
    use super::*;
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
        }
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
}
