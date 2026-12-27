use std::{fmt, io};

use serde_core::Serialize;

use super::{Result, YamlSerializer, options::SerializerOptions};

/// Writes one YAML document per call to an [`io::Write`] destination.
///
/// Documents in the same stream can have different Rust types. Each call to
/// [`write_document`](Self::write_document) accepts any value that implements
/// [`Serialize`]. No common enum is required.
///
/// Pass an owned writer or a mutable reference to one. For a [`String`] or
/// another [`fmt::Write`] destination, use [`FmtDocumentWriter`].
///
/// By default, the first document has no leading marker. Each subsequent
/// document starts with `---\n`. When emitting a `%YAML 1.2` directive, the writer
/// ends the previous document with `...\n` before the new directive and its
/// `---\n`. Anchors are local to each document.
///
/// The writer streams directly to the destination. It adds no trailing marker
/// and never flushes automatically. A reader may need the next document or
/// end of input to recognize the last document, even after [`flush`](Self::flush).
///
/// # Writing a header, records from an iterator, and a summary
///
/// The header is a string, each measurement is an integer, and the summary
/// is a struct. The producer need not know the number of records in advance.
///
/// ```rust
/// use serde::Serialize;
/// use serde_saphyr::DocumentWriter;
///
/// #[derive(Serialize)]
/// struct Summary { count: usize }
///
/// let mut writer = DocumentWriter::new(Vec::new());
/// writer.write_document("measurements")?;
/// let mut count = 0;
/// for value in [10, 20] {
///     writer.write_document(&value)?;
///     count += 1;
/// }
/// writer.write_document(&Summary { count })?;
/// writer.flush()?;
/// assert_eq!(writer.into_inner(), b"measurements\n---\n10\n---\n20\n---\ncount: 2\n");
/// # Ok::<(), serde_saphyr::SerializeError>(())
/// ```
///
/// # Transforming a fallible input stream
///
/// With the `deserialize` feature, handle each result from `serde_saphyr::read`
/// before writing it. This example stops on the first input or output error.
/// To preserve `None` entries in a stream of `Option<T>`, use
/// `read_with_options` with `skip_null_documents: false`.
///
/// ```rust
/// # #[cfg(feature = "deserialize")]
/// # {
/// use serde_saphyr::{DocumentWriter, read};
///
/// let mut input = &b"10\n---\n20\n"[..];
/// let mut output = Vec::new();
/// let mut writer = DocumentWriter::new(&mut output);
/// for item in read::<_, u32>(&mut input) {
///     writer.write_document(&(item? / 2))?;
/// }
/// assert_eq!(output, b"5\n---\n10\n");
/// # }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Async producers and destinations
///
/// Serialization is synchronous. For async I/O, reuse one buffer and await
/// the transfer of each chunk before fetching the next value. Keep the writer
/// alive when clearing the buffer so later chunks include their separators.
/// Here `send_all` writes the entire slice to the same output stream.
///
/// ```rust
/// use serde_saphyr::{DocumentWriter, SerializeError};
/// use std::io;
///
/// async fn forward(
///     mut next: impl AsyncFnMut() -> io::Result<Option<u32>>,
///     mut send_all: impl AsyncFnMut(&[u8]) -> io::Result<()>,
/// ) -> Result<(), SerializeError> {
///     let mut writer = DocumentWriter::new(Vec::new());
///     while let Some(value) = next().await? {
///         writer.write_document(&value)?;
///         send_all(writer.get_ref()).await?;
///         writer.get_mut().clear();
///     }
///     Ok(())
/// }
/// ```
pub struct DocumentWriter<W> {
    inner: FmtDocumentWriter<IoAdapter<W>>,
}

impl<W: io::Write> DocumentWriter<W> {
    /// Start a new stream with default options. Writes nothing until the first document.
    #[must_use]
    pub fn new(output: W) -> Self {
        Self {
            inner: FmtDocumentWriter::new(IoAdapter::new(output)),
        }
    }

    /// Validate the options before writing any bytes and use them for all documents.
    pub fn with_options(output: W, options: SerializerOptions) -> Result<Self> {
        Ok(Self {
            inner: FmtDocumentWriter::with_options(IoAdapter::new(output), options)?,
        })
    }

    /// Write one document, which may have a different type from the previous one.
    ///
    /// Returns the serialization error or [`SerializeError::IO`](crate::SerializeError::IO)
    /// for an underlying write failure, including while writing a separator.
    /// An error can leave a partial document in the output. Stop writing to
    /// this stream in that case.
    pub fn write_document<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let result = self.inner.write_document(value);
        match self.inner.get_mut().error.take() {
            Some(error) => Err(error.into()),
            None => result,
        }
    }

    /// Flush the underlying writer, propagating any I/O error.
    pub fn flush(&mut self) -> Result<()> {
        Ok(self.get_mut().flush()?)
    }

    /// Borrow the underlying writer.
    pub fn get_ref(&self) -> &W {
        &self.inner.get_ref().output
    }

    /// Borrow the destination without resetting document boundaries.
    /// Writing unrelated bytes directly to it may invalidate the YAML stream.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner.get_mut().output
    }

    /// Return the destination without flushing it or adding a final marker.
    pub fn into_inner(self) -> W {
        self.inner.into_inner().output
    }
}

// Preserve the I/O error that fmt::Write cannot carry through the serializer.
struct IoAdapter<W> {
    output: W,
    error: Option<io::Error>,
}

impl<W> IoAdapter<W> {
    fn new(output: W) -> Self {
        Self {
            output,
            error: None,
        }
    }
}

impl<W: io::Write> fmt::Write for IoAdapter<W> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.output.write_all(text.as_bytes()).map_err(|error| {
            self.error = Some(error);
            fmt::Error
        })
    }
}

/// Writes successive YAML documents to a [`fmt::Write`] destination.
///
/// Documents in the same stream can have different Rust types. Each call to
/// [`write_document`](Self::write_document) starts a fresh serializer, so anchor
/// names can be reused. Document boundaries follow the same rules as [`DocumentWriter`].
///
/// # Writing a header and records to a string
///
/// ```rust
/// use serde_saphyr::{FmtDocumentWriter, ser_options};
///
/// let options = ser_options! { quote_all: true };
/// let mut writer = FmtDocumentWriter::with_options(String::new(), options)?;
/// writer.write_document("measurements")?;
/// for value in [10, 20] {
///     writer.write_document(&value)?;
/// }
/// assert_eq!(writer.into_inner(), "'measurements'\n---\n10\n---\n20\n");
/// # Ok::<(), serde_saphyr::SerializeError>(())
/// ```
pub struct FmtDocumentWriter<W> {
    output: W,
    options: SerializerOptions,
    wrote_document: bool,
}

impl<W: fmt::Write> FmtDocumentWriter<W> {
    /// Start an empty stream with default options.
    #[must_use]
    pub fn new(output: W) -> Self {
        Self {
            output,
            options: SerializerOptions::default(),
            wrote_document: false,
        }
    }

    /// Validate the options before writing any text and use them for all documents.
    pub fn with_options(output: W, options: SerializerOptions) -> Result<Self> {
        options.consistent()?;
        Ok(Self {
            output,
            options,
            wrote_document: false,
        })
    }

    /// Write one document, returning any serialization or formatting error.
    /// Stop on failure because the output may contain a partial document.
    pub fn write_document<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        if self.wrote_document {
            let emit_directive = self.options.yaml_12 && !self.options.no_lang_directive;
            self.output
                .write_str(if emit_directive { "...\n" } else { "---\n" })?;
        }
        let mut serializer =
            YamlSerializer::from_options_unchecked(&mut self.output, &self.options);
        value.serialize(&mut serializer)?;
        self.wrote_document = true;
        Ok(())
    }

    /// Borrow the underlying writer.
    pub fn get_ref(&self) -> &W {
        &self.output
    }

    /// Borrow the destination without resetting document boundaries.
    /// Writing unrelated text directly to it may invalidate the YAML stream.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.output
    }

    /// Return the destination without adding a final marker.
    pub fn into_inner(self) -> W {
        self.output
    }
}
