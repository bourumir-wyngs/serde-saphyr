#![cfg(feature = "deserialize")]

use serde::Deserialize;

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
