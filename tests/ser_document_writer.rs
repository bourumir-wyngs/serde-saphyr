#![cfg(feature = "serialize")]

use std::{fmt, io, rc::Rc};

use serde::Serialize;
use serde_saphyr::{
    DocumentWriter, FmtDocumentWriter, RcAnchor, SerializeError, ser_options,
    to_string_multiple_with_options,
};

#[test]
fn both_writers_match_batch_output() {
    let plain = "1\n---\n2\n";
    let directed = "%YAML 1.2\n---\n1\n...\n%YAML 1.2\n---\n2\n";
    for (options, expected) in [
        (ser_options! {}, plain),
        (ser_options! { yaml_12: true }, directed),
        (
            ser_options! { yaml_12: true, no_lang_directive: true },
            plain,
        ),
    ] {
        let mut bytes = DocumentWriter::with_options(Vec::new(), options.clone()).unwrap();
        let mut text = FmtDocumentWriter::with_options(String::new(), options.clone()).unwrap();
        assert!(bytes.get_ref().is_empty());
        assert!(text.get_ref().is_empty());
        let docs = [1, 2];
        for doc in &docs {
            bytes.write_document(doc).unwrap();
            text.write_document(doc).unwrap();
        }
        assert_eq!(bytes.into_inner(), expected.as_bytes());
        assert_eq!(text.into_inner(), expected);
        assert_eq!(
            to_string_multiple_with_options(&docs, options).unwrap(),
            expected
        );
    }
}

#[test]
#[cfg(feature = "deserialize")]
fn reader_preserves_document_boundaries_and_block_scalar_newlines() {
    let docs = [
        Some("one\n\n".to_owned()),
        None,
        Some("---\n...\n".to_owned()),
    ];
    let mut writer = DocumentWriter::new(Vec::new());
    for doc in &docs {
        writer.write_document(doc).unwrap();
    }

    let mut input = writer.get_ref().as_slice();
    let options = serde_saphyr::options! { skip_null_documents: false };
    let decoded = serde_saphyr::read_with_options::<_, Option<String>>(&mut input, options)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(decoded, docs);
}

#[test]
fn clearing_the_buffer_preserves_boundaries_but_anchors_reset() {
    let shared = Rc::new(42);
    let doc = [RcAnchor(shared.clone()), RcAnchor(shared)];
    let mut bytes = DocumentWriter::new(Vec::new());
    let mut text = FmtDocumentWriter::new(String::new());
    for prefix in ["", "---\n"] {
        bytes.write_document(&doc).unwrap();
        text.write_document(&doc).unwrap();
        let expected = format!("{prefix}- &a1 42\n- *a1\n");
        assert_eq!(bytes.get_ref(), expected.as_bytes());
        assert_eq!(text.get_ref(), &expected);
        bytes.get_mut().clear();
        text.get_mut().clear();
    }
}

#[test]
fn invalid_options_fail_at_construction() {
    let zero = 0;
    let options = ser_options! { indent_step: zero };
    assert!(matches!(
        DocumentWriter::with_options(Vec::new(), options.clone()),
        Err(SerializeError::InvalidOptions(_))
    ));
    assert!(matches!(
        FmtDocumentWriter::with_options(String::new(), options),
        Err(SerializeError::InvalidOptions(_))
    ));
}

#[test]
fn serialization_errors_pass_through() {
    struct Invalid;
    impl Serialize for Invalid {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("bad record"))
        }
    }

    for result in [
        DocumentWriter::new(Vec::new()).write_document(&Invalid),
        FmtDocumentWriter::new(String::new()).write_document(&Invalid),
    ] {
        assert!(matches!(result, Err(SerializeError::Message { msg }) if msg == "bad record"));
    }
}

#[derive(Default)]
struct Sink {
    fail_next: bool,
}

impl io::Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if std::mem::take(&mut self.fail_next) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::TimedOut.into())
    }
}

impl fmt::Write for Sink {
    fn write_str(&mut self, _: &str) -> fmt::Result {
        if std::mem::take(&mut self.fail_next) {
            return Err(fmt::Error);
        }
        Ok(())
    }
}

#[test]
fn body_separator_and_flush_errors_preserve_the_cause() {
    for fail_on_separator in [false, true] {
        let mut bytes = DocumentWriter::new(Sink::default());
        let mut text = FmtDocumentWriter::new(Sink::default());
        if fail_on_separator {
            bytes.write_document(&1).unwrap();
            text.write_document(&1).unwrap();
        }
        bytes.get_mut().fail_next = true;
        text.get_mut().fail_next = true;
        assert!(matches!(
            bytes.write_document(&2),
            Err(SerializeError::IO { error }) if error.kind() == io::ErrorKind::BrokenPipe
        ));
        assert!(matches!(
            text.write_document(&2),
            Err(SerializeError::Format { .. })
        ));
    }
    let mut writer = DocumentWriter::new(Sink::default());
    writer.write_document(&1).unwrap();
    assert!(matches!(
        writer.flush(),
        Err(SerializeError::IO { error }) if error.kind() == io::ErrorKind::TimedOut
    ));
}
