//! Streaming, chunked character input helpers.
//!
//! This module provides a small adapter to turn any `std::io::Read` into a
//! streaming iterator of UTF-8 `char`s without loading the entire input into
//! memory. It is used to feed `granit_parser` incrementally, while allowing the
//! upstream `encoding_rs_io` to auto-detect and decode common Unicode encodings
//! (BOM-aware), then buffering via `BufReader`.

use encoding_rs_io::{DecodeReaderBytes, DecodeReaderBytesBuilder};
use granit_parser::{ErrorKind as ParserErrorKind, FallibleBufferedInput, InputIoError};
use std::cell::Cell;
use std::io::{self, BufRead, BufReader, Read};
use std::rc::Rc;

type DynReader<'a> = Box<dyn Read + 'a>;

/// Streaming YAML input backed by a reader.
///
/// This does **not** support zero-copy borrowing of scalar slices, so
/// [`granit_parser::BorrowedInput::slice_borrowed`] always returns `None`.
pub type ReaderInput<'a> = FallibleBufferedInput<ChunkedChars<DynReader<'a>>>;

pub(crate) type ReaderInputBytesRead = Rc<Cell<usize>>;

/// Read into `buf` and return the bytes supplied, rejecting a count that exceeds its length.
pub(super) fn read_chunk<'a>(reader: &mut impl Read, buf: &'a mut [u8]) -> io::Result<&'a [u8]> {
    let count = reader.read(buf)?;
    buf.get(..count).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "reader returned more bytes than the supplied buffer can hold",
        )
    })
}

/// Validate byte counts before the BOM detector or transcoder uses them.
pub(crate) struct CheckedReader<R>(R);

impl<R: Read> Read for CheckedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(read_chunk(&mut self.0, buf)?.len())
    }
}

pub(crate) type DecodedReader<R> = DecodeReaderBytes<CheckedReader<R>, Vec<u8>>;

/// Decode BOM-marked input once, before any snippet buffering or line counting.
pub(super) fn decode_reader<R: Read>(reader: R) -> DecodedReader<R> {
    DecodeReaderBytesBuilder::new()
        .encoding(None)
        .bom_override(true)
        .build(CheckedReader(reader))
}

pub struct ChunkedChars<R: Read> {
    /// Optional hard cap on total decoded UTF-8 bytes yielded by this iterator.
    max_bytes: Option<usize>,
    /// Running count of decoded bytes yielded so far across all readers sharing this budget.
    bytes_read: ReaderInputBytesRead,
    /// Buffers decoded UTF-8 so complete code points can be read in place.
    reader: BufReader<R>,
    /// Prevent the source from being polled after EOF or its first error.
    finished: bool,
}

impl<R: Read> ChunkedChars<R> {
    pub fn new(reader: R, max_bytes: Option<usize>, bytes_read: ReaderInputBytesRead) -> Self {
        Self {
            max_bytes,
            bytes_read,
            reader: BufReader::new(reader),
            finished: false,
        }
    }

    // Keep the multibyte path out of the ASCII iterator loop.
    #[inline(never)]
    fn read_multibyte_char(&mut self, first: u8) -> Result<(char, usize), ParserErrorKind> {
        let needed = if first & 0b1110_0000 == 0b1100_0000 {
            2
        } else if first & 0b1111_0000 == 0b1110_0000 {
            3
        } else if first & 0b1111_1000 == 0b1111_0000 {
            4
        } else {
            return Err(ParserErrorKind::InputDecoding {
                message: "invalid UTF-8 leading byte".to_owned(),
            });
        };
        let ch = if let Some(bytes) = self.reader.buffer().get(..needed) {
            let ch = decode_char(bytes);
            self.reader.consume(needed);
            ch
        } else {
            self.read_split_char(needed)
        }?;
        Ok((ch, needed))
    }

    // Assemble a single code point when it spans more than one buffer.
    fn read_split_char(&mut self, needed: usize) -> Result<char, ParserErrorKind> {
        let mut bytes = [0; 4];
        let mut read = 0;
        while read < needed {
            match self.reader.read(&mut bytes[read..needed]) {
                Ok(0) => {
                    return Err(ParserErrorKind::InputDecoding {
                        message: "unexpected EOF in middle of UTF-8 codepoint".to_owned(),
                    });
                }
                Ok(n) => read += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(ParserErrorKind::InputIo {
                        error: InputIoError::from(e),
                    });
                }
            }
        }
        decode_char(&bytes[..needed])
    }
}

// The caller supplies exactly one code point's expected width.
fn decode_char(bytes: &[u8]) -> Result<char, ParserErrorKind> {
    let text = std::str::from_utf8(bytes).map_err(|e| ParserErrorKind::InputDecoding {
        message: e.to_string(),
    })?;
    Ok(text.chars().next().expect("a UTF-8 code point is nonempty"))
}

impl<R: Read> Iterator for ChunkedChars<R> {
    type Item = Result<char, ParserErrorKind>;

    /// Returns the next Unicode scalar value, a terminal source error, or `None` on clean EOF.
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }

        // Peek at the first byte without copying it through Read::read.
        let first = loop {
            match self.reader.fill_buf() {
                Ok([]) => {
                    self.finished = true;
                    return None;
                }
                Ok([first, ..]) => break *first,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    // Retry after interrupted reads.
                }
                Err(error) => {
                    self.finished = true;
                    return Some(Err(ParserErrorKind::InputIo {
                        error: InputIoError::from(error),
                    }));
                }
            }
        };

        let (ch, needed) = if first.is_ascii() {
            self.reader.consume(1);
            (char::from(first), 1)
        } else {
            match self.read_multibyte_char(first) {
                Ok(decoded) => decoded,
                Err(error) => {
                    self.finished = true;
                    return Some(Err(error));
                }
            }
        };

        let total_bytes = self.bytes_read.get();
        if let Some(limit) = self.max_bytes
            && needed > limit.saturating_sub(total_bytes)
        {
            self.finished = true;
            return Some(Err(ParserErrorKind::InputByteLimitExceeded { limit }));
        }
        self.bytes_read.set(total_bytes.saturating_add(needed));

        Some(Ok(ch))
    }
}

/// Decode an included `reader` using the root's `max_bytes` limit and shared
/// `bytes_read` counter. Returns the parser input for the included source.
#[cfg(any(feature = "include", test))]
pub fn buffered_input_from_reader_with_limit_shared<'a, R: Read + 'a>(
    reader: R,
    max_bytes: Option<usize>,
    bytes_read: ReaderInputBytesRead,
) -> ReaderInput<'a> {
    buffered_input_from_decoded_reader(decode_reader(reader), max_bytes, bytes_read)
}

/// Return parser input for an already decoded UTF-8 `reader`. Charge only bytes
/// consumed as characters to `bytes_read`, subject to the optional `max_bytes` limit.
pub(super) fn buffered_input_from_decoded_reader<'a, R: Read + 'a>(
    reader: R,
    max_bytes: Option<usize>,
    bytes_read: ReaderInputBytesRead,
) -> ReaderInput<'a> {
    let char_iter = ChunkedChars::new(Box::new(reader) as DynReader<'a>, max_bytes, bytes_read);
    ReaderInput::new(char_iter)
}

#[cfg(test)]
mod tests {
    use crate::buffered_input::ChunkedChars;
    use crate::buffered_input::ReaderInput;
    use crate::buffered_input::buffered_input_from_reader_with_limit_shared;
    use granit_parser::{BorrowedInput, ErrorKind, Event, Input, Parser};
    use std::cell::Cell;
    use std::io::{Cursor, Read};
    use std::rc::Rc;

    // Ferris is a 4-byte UTF-8 emoji.
    const FERRIS_EMOJI: char = '\u{1F980}';

    struct InterruptOnceReader {
        bytes: Vec<u8>,
        pos: usize,
        interrupt_at: usize,
        interrupted: bool,
    }

    impl InterruptOnceReader {
        fn new(bytes: Vec<u8>, interrupt_at: usize) -> Self {
            Self {
                bytes,
                pos: 0,
                interrupt_at,
                interrupted: false,
            }
        }
    }

    impl Read for InterruptOnceReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos == self.interrupt_at && !self.interrupted {
                self.interrupted = true;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "interrupted once",
                ));
            }
            if buf.is_empty() || self.pos >= self.bytes.len() {
                return Ok(0);
            }

            buf[0] = self.bytes[self.pos];
            self.pos += 1;
            Ok(1)
        }
    }

    struct ErrorAtReader {
        bytes: Vec<u8>,
        pos: usize,
        error_at: usize,
    }

    impl Read for ErrorAtReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos == self.error_at {
                return Err(std::io::Error::other("injected reader failure"));
            }
            if buf.is_empty() || self.pos >= self.bytes.len() {
                return Ok(0);
            }
            buf[0] = self.bytes[self.pos];
            self.pos += 1;
            Ok(1)
        }
    }

    pub fn buffered_input_from_reader<'a, R: Read + 'a>(reader: R) -> ReaderInput<'a> {
        buffered_input_from_reader_with_limit_shared(reader, None, Default::default())
    }

    // Helper to collect a few core events for assertions without being fragile
    fn gather_core_events<'a>(mut p: Parser<'a, super::ReaderInput<'a>>) -> Vec<Event<'a>> {
        let mut events = Vec::new();
        for item in &mut p {
            match item {
                Ok((ev, _)) => {
                    // Keep only a small subset we care about
                    match &ev {
                        Event::SequenceStart { .. }
                        | Event::SequenceEnd { .. }
                        | Event::Scalar { .. }
                        | Event::StreamStart { .. }
                        | Event::StreamEnd { .. }
                        | Event::DocumentStart { .. }
                        | Event::DocumentEnd { .. } => {
                            events.push(ev.clone());
                        }
                        _ => {}
                    }
                }
                Err(_) => break,
            }
        }
        events
    }

    fn collect_scalars_from_reader_bytes(bytes: Vec<u8>) -> Vec<String> {
        let cursor = Cursor::new(bytes);
        let input = buffered_input_from_reader(cursor);
        let parser = Parser::new(input);
        let events = gather_core_events(parser);

        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::SequenceStart { .. })),
            "no SequenceStart in events: {:?}",
            events
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::SequenceEnd { .. })),
            "no SequenceEnd in events: {:?}",
            events
        );

        events
            .iter()
            .filter_map(|e| match e {
                Event::Scalar { value: v, .. } => Some(v.to_string()),
                _ => None,
            })
            .collect()
    }

    fn encode_utf16(text: &str, big_endian: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        let bom = if big_endian {
            0xFEFFu16.to_be_bytes()
        } else {
            0xFEFFu16.to_le_bytes()
        };
        bytes.extend_from_slice(&bom);
        for unit in text.encode_utf16() {
            let encoded = if big_endian {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            };
            bytes.extend_from_slice(&encoded);
        }
        bytes
    }

    #[test]
    fn buffered_input_supports_utf8_and_utf16_reader_inputs() {
        let yaml = "---\n[foo, bar]\n";
        let cases = [
            ("utf-16le with bom", encode_utf16(yaml, false)),
            ("utf-16be with bom", encode_utf16(yaml, true)),
            ("utf-8 without bom", yaml.as_bytes().to_vec()),
            (
                "utf-8 with bom",
                [b"\xEF\xBB\xBF".as_slice(), yaml.as_bytes()].concat(),
            ),
        ];

        for (label, bytes) in cases {
            let scalars = collect_scalars_from_reader_bytes(bytes);
            assert!(
                scalars.contains(&"foo".to_string()) && scalars.contains(&"bar".to_string()),
                "{label}: expected scalar elements 'foo' and 'bar', got {:?}",
                scalars
            );
        }
    }

    #[test]
    fn utf16_reader_snippets_match_utf8_source_and_caret() {
        fn diagnostic(reader: impl Read) -> String {
            crate::from_reader::<_, std::collections::BTreeMap<String, i32>>(reader)
                .unwrap_err()
                .render()
        }

        let crlf = "k0: 0\r\nk1: 1\r\nk2: 2\r\nk3: oops\r\nk4: 4\r\nk5: 5\r\n";
        // Force eviction. The UTF-16 units for č and Ċ contain 0x0D and 0x0A,
        // and the crab takes a surrogate pair. None of them is a line break.
        let long = "# čĊ🦀 padding\n".repeat(400) + "č: oops\n";
        let cr = long.replace('\n', "\r");
        let long_crlf = long.replace('\n', "\r\n");
        for (text, row) in [
            (crlf, "4 | k3: oops"),
            (long.as_str(), "401 | č: oops"),
            (cr.as_str(), "401 | č: oops"),
            (long_crlf.as_str(), "401 | č: oops"),
        ] {
            let expected = diagnostic(text.as_bytes());
            let mut lines = expected.lines();
            let source = lines.find(|line| line.contains(row)).unwrap();
            let marker = lines.next().unwrap();
            assert_eq!(
                source.chars().position(|ch| ch == 'o'),
                marker.chars().position(|ch| ch == '^')
            );

            for big_endian in [false, true] {
                let bytes = encode_utf16(text, big_endian);
                assert_eq!(diagnostic(bytes.as_slice()), expected);
                // A read may split even the initial BOM.
                let (first, rest) = bytes.split_at(1);
                assert_eq!(diagnostic(first.chain(rest)), expected);
            }
        }
    }

    #[test]
    fn utf16_reader_budget_counts_decoded_bytes_with_and_without_snippets() {
        let text = "č🦀\r\n";
        let bytes = encode_utf16(text, false);
        for with_snippet in [true, false] {
            let mut opts = crate::options! {
                with_snippet: with_snippet,
                budget: crate::budget! { max_reader_input_bytes: Some(text.len()) },
            };
            let value: String =
                crate::from_reader_with_options(bytes.as_slice(), opts.clone()).unwrap();
            assert_eq!(value, "č🦀");

            opts.budget.as_mut().unwrap().max_reader_input_bytes = Some(text.len() - 1);
            let err = crate::from_reader_with_options::<_, String>(bytes.as_slice(), opts)
                .unwrap_err();
            assert!(matches!(
                err.without_snippet(),
                crate::Error::IOError { cause } if cause.kind() == std::io::ErrorKind::FileTooLarge
            ));
        }
    }

    #[test]
    fn chunked_chars_retries_interrupted_first_byte_reads() {
        let bytes_read = Rc::new(Cell::new(0));
        let reader = InterruptOnceReader::new(b"a".to_vec(), 0);
        let mut chars = ChunkedChars::new(reader, None, bytes_read);

        assert_eq!(chars.next(), Some(Ok('a')));
        assert_eq!(chars.next(), None);
        assert_eq!(chars.next(), None);
    }

    #[test]
    fn chunked_chars_retries_interrupted_continuation_reads() {
        let bytes_read = Rc::new(Cell::new(0));
        let reader = InterruptOnceReader::new("é".as_bytes().to_vec(), 1);
        let mut chars = ChunkedChars::new(reader, None, bytes_read);

        assert_eq!(chars.next(), Some(Ok('é')));
    }

    #[test]
    fn reader_input_delegates_direct_reads_bulk_skips_and_borrow_checks() {
        let mut direct = buffered_input_from_reader(Cursor::new(b"abc"));
        assert_eq!(direct.raw_read_ch(), 'a');

        let mut non_break = buffered_input_from_reader(Cursor::new(b"abc"));
        assert_eq!(non_break.raw_read_non_breakz_ch(), Some('a'));

        let mut skipped = buffered_input_from_reader(Cursor::new(b"abcd"));
        skipped.lookahead(4);
        skipped.skip_n(2);
        assert_eq!(skipped.peek(), 'c');
        assert_eq!(skipped.slice_borrowed(0, 1), None);
    }

    #[test]
    fn chunked_chars_handles_four_byte_and_terminal_decoding_cases() {
        let bytes_read = Rc::new(Cell::new(0));
        let mut emoji = ChunkedChars::new(
            Cursor::new(FERRIS_EMOJI.to_string().into_bytes()),
            None,
            bytes_read.clone(),
        );
        assert_eq!(emoji.next(), Some(Ok(FERRIS_EMOJI)));
        assert_eq!(bytes_read.get(), 4);

        let mut invalid_lead = ChunkedChars::new(Cursor::new([0x80]), None, Rc::new(Cell::new(0)));
        assert!(matches!(
            invalid_lead.next(),
            Some(Err(ErrorKind::InputDecoding { .. }))
        ));
        assert_eq!(invalid_lead.next(), None);

        let mut truncated =
            ChunkedChars::new(Cursor::new([0xE2, 0x82]), None, Rc::new(Cell::new(0)));
        assert!(matches!(
            truncated.next(),
            Some(Err(ErrorKind::InputDecoding { .. }))
        ));

        let mut invalid_continuation =
            ChunkedChars::new(Cursor::new([0xC2, b'A']), None, Rc::new(Cell::new(0)));
        assert!(matches!(
            invalid_continuation.next(),
            Some(Err(ErrorKind::InputDecoding { .. }))
        ));
    }

    #[test]
    fn ascii_and_split_utf8_share_one_decoded_byte_limit() {
        let (first, rest) = "a🦀z".as_bytes().split_at(2);
        let count = Rc::new(Cell::new(0));
        let mut chars = ChunkedChars::new(first.chain(rest), Some(5), Rc::clone(&count));

        assert_eq!(chars.next(), Some(Ok('a')));
        assert_eq!(count.get(), 1);
        assert_eq!(chars.next(), Some(Ok('🦀')));
        assert_eq!(count.get(), 5);
        assert_eq!(
            chars.next(),
            Some(Err(ErrorKind::InputByteLimitExceeded { limit: 5 }))
        );
        assert_eq!(count.get(), 5);
        assert_eq!(chars.next(), None);
    }

    #[test]
    fn buffered_and_split_multibyte_decoding_report_the_same_errors() {
        // Include an overlong encoding, a surrogate, and a value above U+10FFFF.
        for invalid in [
            &[0xC0, 0x80][..],
            &[0xED, 0xA0, 0x80],
            &[0xF4, 0x90, 0x80, 0x80],
        ] {
            let expected = std::str::from_utf8(invalid).unwrap_err().to_string();
            let mut input = "é漢🦀".as_bytes().to_vec();
            let valid_len = input.len();
            input.extend_from_slice(invalid);
            for split in 0..=input.len() {
                let (first, rest) = input.split_at(split);
                let count = Rc::new(Cell::new(0));
                let mut chars =
                    ChunkedChars::new(first.chain(rest), Some(valid_len), Rc::clone(&count));
                for ch in "é漢🦀".chars() {
                    assert_eq!(chars.next(), Some(Ok(ch)));
                }
                assert_eq!(
                    chars.next(),
                    Some(Err(ErrorKind::InputDecoding {
                        message: expected.clone()
                    }))
                );
                assert_eq!(count.get(), valid_len);
                assert_eq!(chars.next(), None);
            }
        }
    }

    #[test]
    fn chunked_chars_propagates_reader_errors_between_codepoint_bytes() {
        let reader = ErrorAtReader {
            bytes: "é".as_bytes().to_vec(),
            pos: 0,
            error_at: 1,
        };
        let mut chars = ChunkedChars::new(reader, None, Rc::new(Cell::new(0)));

        assert!(matches!(chars.next(), Some(Err(ErrorKind::InputIo { .. }))));
        assert_eq!(chars.next(), None);
    }

    #[test]
    fn event_gatherer_ignores_non_core_events_and_stops_on_source_errors() {
        let map_input = buffered_input_from_reader(Cursor::new(b"{a: b}"));
        let events = gather_core_events(Parser::new(map_input));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, Event::Scalar { .. }))
        );

        let limited = buffered_input_from_reader_with_limit_shared(
            Cursor::new(b"- value"),
            Some(0),
            Default::default(),
        );
        let _ = gather_core_events(Parser::new(limited));
    }
}
