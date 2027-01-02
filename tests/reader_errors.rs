#![cfg(feature = "deserialize")]

use serde::Deserialize;
use serde_saphyr::Error;
use std::io::{self, Read};

struct ErrorAfterPrefix {
    prefix: &'static [u8],
    position: usize,
    error: Option<io::Error>,
}

impl ErrorAfterPrefix {
    fn new(prefix: &'static [u8], error: io::Error) -> Self {
        Self {
            prefix,
            position: 0,
            error: Some(error),
        }
    }
}

impl Read for ErrorAfterPrefix {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }

        if self.position < self.prefix.len() {
            let remaining = &self.prefix[self.position..];
            let count = remaining.len().min(output.len());
            output[..count].copy_from_slice(&remaining[..count]);
            self.position += count;
            return Ok(count);
        }

        if let Some(error) = self.error.take() {
            return Err(error);
        }

        Ok(0)
    }
}

fn injected_error(kind: io::ErrorKind) -> io::Error {
    io::Error::new(kind, "injected reader failure")
}

#[track_caller]
fn assert_io_error_source(error: &Error) -> &io::Error {
    match error.without_snippet() {
        Error::IOError { cause } => {
            let source = std::error::Error::source(error)
                .and_then(|source| source.downcast_ref::<io::Error>())
                .expect("the source must expose the original I/O error");
            assert!(std::ptr::eq(source, cause));
            source
        }
        other => panic!("expected reader I/O error, got {other:?}"),
    }
}

#[track_caller]
fn assert_injected_io_error(error: Error, expected_kind: io::ErrorKind) {
    let source = assert_io_error_source(&error);
    assert_eq!(source.kind(), expected_kind);
    assert!(source.to_string().contains("injected reader failure"));

    let report = anyhow::Error::new(error);
    assert_eq!(format!("{report:#}"), "IO error: injected reader failure");
    let debug = format!("{report:?}");
    assert_eq!(
        debug.matches("injected reader failure").count(),
        1,
        "{debug}"
    );
}

#[test]
fn from_reader_propagates_io_error() {
    let error = serde_saphyr::from_reader::<_, serde::de::IgnoredAny>(ErrorAfterPrefix::new(
        b"",
        injected_error(io::ErrorKind::ConnectionReset),
    ))
    .expect_err("reader failure must be returned");

    assert_injected_io_error(error, io::ErrorKind::ConnectionReset);
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "garde", derive(garde::Validate))]
#[cfg_attr(feature = "validator", derive(validator::Validate))]
struct Simple {
    #[allow(dead_code)]
    #[cfg_attr(feature = "garde", garde(range(min = 1)))]
    #[cfg_attr(feature = "validator", validate(range(min = 1)))]
    id: u8,
}

#[cfg(any(feature = "garde", feature = "validator"))]
fn assert_invalid_options_before_reading(options: serde_saphyr::Options) {
    fn check(mut stream: impl Iterator<Item = Result<Simple, Error>>) {
        let err = stream.next().unwrap().unwrap_err();
        assert!(matches!(err, Error::InvalidOptions { .. }));
        assert!(stream.next().is_none());
    }

    let mut reader = io::Cursor::new(b"id: 7");
    #[cfg(feature = "garde")]
    {
        use serde_saphyr::read_with_options_valid;
        check(read_with_options_valid(&mut reader, options.clone()));
        assert_eq!(reader.position(), 0);
    }
    #[cfg(feature = "validator")]
    {
        use serde_saphyr::read_with_options_validate;
        check(read_with_options_validate(&mut reader, options));
        assert_eq!(reader.position(), 0);
    }
}

#[cfg(any(feature = "garde", feature = "validator"))]
#[test]
fn validating_readers_continue_after_syntax_and_validation_errors() {
    fn check(mut documents: impl Iterator<Item = Result<Simple, Error>>) {
        let syntax = documents.next().unwrap().unwrap_err();
        assert_eq!(syntax.location().unwrap().line(), 1);

        let validation = documents.next().unwrap().unwrap_err();
        assert!(matches!(
            validation.without_snippet(),
            Error::ValidationError { .. }
        ));
        assert_eq!(validation.location().unwrap().line(), 3);
        assert!(validation.to_string().contains("3 | id: 0"));

        assert_eq!(documents.next().unwrap().unwrap().id, 7);
        assert!(documents.next().is_none());
    }

    let yaml = b"id: \"\\q\"\n---\nid: 0\n---\nid: 7\n";
    #[cfg(feature = "garde")]
    check(serde_saphyr::read_valid(&mut yaml.as_slice()));
    #[cfg(feature = "validator")]
    check(serde_saphyr::read_validate(&mut yaml.as_slice()));
}

#[cfg(all(feature = "include", any(feature = "garde", feature = "validator")))]
#[test]
fn validating_readers_reject_a_multi_document_root_include_before_yielding() {
    fn check(mut documents: impl Iterator<Item = Result<Simple, Error>>) {
        for source_id in [2, 3] {
            let error = documents.next().unwrap().unwrap_err();
            assert!(matches!(
                error.without_snippet(),
                Error::MultipleDocuments { .. }
            ));
            let location = error.location().unwrap();
            assert_eq!((location.source_id(), location.line()), (source_id, 2));
        }
        assert_eq!(documents.next().unwrap().unwrap().id, 7);
        assert!(documents.next().is_none());
    }

    let options = serde_saphyr::options! {}.with_include_resolver(|req| {
        // Neither a valid value nor a validation error should escape the bad include.
        let id = if req.spec == "valid.yaml" { 1 } else { 0 };
        Ok(serde_saphyr::ResolvedInclude::new(
            req.spec,
            req.spec,
            serde_saphyr::InputSource::from_string(format!("id: {id}\n...\n---\nid: 2\n")),
        ))
    });
    let yaml = b"!include valid.yaml\n--- !include invalid.yaml\n---\nid: 7\n";
    #[cfg(feature = "garde")]
    check(serde_saphyr::read_with_options_valid(
        &mut yaml.as_slice(),
        options.clone(),
    ));
    #[cfg(feature = "validator")]
    check(serde_saphyr::read_with_options_validate(
        &mut yaml.as_slice(),
        options,
    ));
}

#[cfg(any(feature = "garde", feature = "validator"))]
#[test]
fn validating_readers_reject_invalid_indentation_without_reading() {
    assert_invalid_options_before_reading(serde_saphyr::options! {
        require_indent: serde_saphyr::RequireIndent::Divisible(0),
    });
}

#[cfg(all(
    not(feature = "robotics"),
    any(feature = "garde", feature = "validator")
))]
#[test]
fn validating_readers_reject_unavailable_conversions_without_reading() {
    let enabled = true;
    assert_invalid_options_before_reading(serde_saphyr::options! {
        angle_conversions: enabled,
    });
}

#[cfg(feature = "include")]
#[test]
fn late_io_error_in_root_include_prevents_success_and_ends_iteration() {
    let options = serde_saphyr::options! {}.with_include_resolver(|req| {
        let reader = ErrorAfterPrefix::new(
            b"first\n...\n# trailing comment after the included value\n",
            injected_error(io::ErrorKind::ConnectionReset),
        );
        Ok(serde_saphyr::ResolvedInclude::new(
            req.spec,
            req.spec,
            serde_saphyr::InputSource::from_reader(reader),
        ))
    });
    let mut input = b"!include broken.yaml\n---\nlast\n".as_slice();
    let mut docs = serde_saphyr::read_with_options::<_, String>(&mut input, options);
    assert_injected_io_error(
        docs.next().unwrap().unwrap_err(),
        io::ErrorKind::ConnectionReset,
    );
    assert!(docs.next().is_none());
}

#[test]
fn from_reader_does_not_swallow_io_error_after_document_end() {
    let error = serde_saphyr::from_reader::<_, Simple>(ErrorAfterPrefix::new(
        b"id: 7\n...\n",
        injected_error(io::ErrorKind::ConnectionReset),
    ))
    .expect_err("late reader failure must be returned");

    assert_injected_io_error(error, io::ErrorKind::ConnectionReset);
}

#[test]
fn from_reader_does_not_treat_reader_unexpected_eof_as_clean_eof() {
    let error = serde_saphyr::from_reader::<_, Simple>(ErrorAfterPrefix::new(
        b"id: 7\n...\n",
        injected_error(io::ErrorKind::UnexpectedEof),
    ))
    .expect_err("reader-generated UnexpectedEof must be returned");

    assert_injected_io_error(error, io::ErrorKind::UnexpectedEof);
}

#[test]
fn from_reader_preserves_raw_os_error() {
    const RAW_OS_ERROR: i32 = 12_345;

    let error = serde_saphyr::from_reader::<_, Simple>(ErrorAfterPrefix::new(
        b"id: 7\n...\n",
        io::Error::from_raw_os_error(RAW_OS_ERROR),
    ))
    .expect_err("late reader failure must be returned");

    let source = assert_io_error_source(&error);
    assert_eq!(source.raw_os_error(), Some(RAW_OS_ERROR));
}

#[test]
fn read_preserves_raw_os_error_and_stops() {
    const RAW_OS_ERROR: i32 = 12_345;
    let mut reader =
        ErrorAfterPrefix::new(b"id: 7\n...\n", io::Error::from_raw_os_error(RAW_OS_ERROR));
    let mut documents = serde_saphyr::read::<_, Simple>(&mut reader);
    let error = documents
        .by_ref()
        .find_map(Result::err)
        .expect("reader failure must be returned");

    // The original error must be inspectable even while the iterator is alive.
    assert_eq!(
        assert_io_error_source(&error).raw_os_error(),
        Some(RAW_OS_ERROR)
    );
    assert!(documents.next().is_none());
    assert!(documents.next().is_none());
}

#[test]
fn recovery_preserves_the_original_io_error_and_stops() {
    const RAW_OS_ERROR: i32 = 12_345;
    // Keep the I/O error past the scanner's lookahead so it occurs during
    // recovery, after the first call has already reported the syntax error.
    let mut reader = ErrorAfterPrefix::new(
        b"@invalid\n# padding for ordinary scanner lookahead\n",
        io::Error::from_raw_os_error(RAW_OS_ERROR),
    );
    let mut documents = serde_saphyr::read::<_, Simple>(&mut reader);
    let syntax = documents.next().unwrap().unwrap_err();
    assert_eq!(syntax.location().unwrap().line(), 1);

    let error = documents.next().unwrap().unwrap_err();
    assert_eq!(
        assert_io_error_source(&error).raw_os_error(),
        Some(RAW_OS_ERROR)
    );
    assert!(documents.next().is_none());
}

#[derive(Debug)]
struct InjectedCause {
    marker: &'static str,
}

impl std::fmt::Display for InjectedCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.marker)
    }
}

impl std::error::Error for InjectedCause {}

#[test]
fn from_reader_preserves_custom_io_error_cause() {
    let error = serde_saphyr::from_reader::<_, Simple>(ErrorAfterPrefix::new(
        b"id: 7\n...\n",
        io::Error::other(InjectedCause {
            marker: "custom injected cause",
        }),
    ))
    .expect_err("late reader failure must be returned");

    let source = assert_io_error_source(&error);
    assert_eq!(source.kind(), io::ErrorKind::Other);
    let inner = source
        .get_ref()
        .and_then(|error| error.downcast_ref::<InjectedCause>())
        .expect("the original custom error must remain directly inspectable");
    assert_eq!(inner.marker, "custom injected cause");
}
