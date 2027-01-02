//! BOM detection and streaming UTF-8/UTF-16 decoding for reader input.

use super::buffered_input::{DynReader, read_chunk};
use std::io::{self, Read};

const CHUNK_SIZE: usize = 8 * 1024;
const BOM_LEN: usize = 3;

/// How to turn source bytes into UTF-8.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    /// Fewer than `BOM_LEN` bytes have been seen.
    Unknown,
    /// No byte order mark. Pass the bytes through and let the parser input validate them.
    Raw,
    Utf8,
    Utf16Le,
    Utf16Be,
}

/// Reads UTF-8 from a source that may start with a UTF-8 or UTF-16 byte order mark.
///
/// Input with a byte order mark loses the mark, and malformed sequences become
/// U+FFFD. Input without one is passed through unchanged.
pub(crate) struct DecodedReader<'a> {
    source: DynReader<'a>,
    encoding: Encoding,
    /// Reusable input buffer. Only the first `filled` bytes belong to the stream.
    undecoded: Vec<u8>,
    filled: usize,
    /// Reuse the output allocation across chunks, including short reads.
    decoded: String,
    /// Byte offset in the raw prefix or decoded UTF-8, possibly inside a character.
    position: usize,
    at_end: bool,
}

impl<'a> DecodedReader<'a> {
    pub(crate) fn new(source: DynReader<'a>) -> Self {
        Self {
            source,
            encoding: Encoding::Unknown,
            undecoded: Vec::new(),
            filled: 0,
            decoded: String::new(),
            position: 0,
            at_end: false,
        }
    }

    /// Read once into the space after the retained prefix, up to `end`.
    /// Keep the scratch space initialized so a short read doesn't require
    /// zeroing the entire buffer again on the next call.
    fn fetch(&mut self, end: usize) -> io::Result<()> {
        debug_assert!(self.filled < end);
        if self.undecoded.len() < end {
            self.undecoded.resize(end, 0);
        }
        let received = read_chunk(&mut self.source, &mut self.undecoded[self.filled..end])?.len();
        self.at_end = received == 0;
        self.filled += received;
        Ok(())
    }

    /// Match the previous decoder's three-byte probe. Even a UTF-16 BOM
    /// without any following byte passes through as raw input.
    fn detect(&mut self) -> io::Result<()> {
        while self.filled < BOM_LEN && !self.at_end {
            match self.fetch(BOM_LEN) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => result?,
            }
        }
        let (encoding, mark) = match self.undecoded[..self.filled] {
            [0xEF, 0xBB, 0xBF] => (Encoding::Utf8, 3),
            [0xFF, 0xFE, _] => (Encoding::Utf16Le, 2),
            [0xFE, 0xFF, _] => (Encoding::Utf16Be, 2),
            _ => (Encoding::Raw, 0),
        };
        self.undecoded.copy_within(mark..self.filled, 0);
        self.filled -= mark;
        self.encoding = encoding;
        Ok(())
    }

    /// Decode the next chunk, keeping an incomplete character for the following call.
    fn decode(&mut self) -> io::Result<()> {
        self.fetch(CHUNK_SIZE)?;
        self.decoded.clear();
        let data = &self.undecoded[..self.filled];
        let used = match self.encoding {
            Encoding::Utf16Le => decode_utf16(data, u16::from_le_bytes, &mut self.decoded),
            Encoding::Utf16Be => decode_utf16(data, u16::from_be_bytes, &mut self.decoded),
            _ => decode_utf8(data, &mut self.decoded),
        };
        // At most three bytes can remain, e.g. a high surrogate followed
        // by the first byte of a low surrogate.
        self.undecoded.copy_within(used..self.filled, 0);
        self.filled -= used;
        if self.at_end && self.filled > 0 {
            self.filled = 0;
            self.decoded.push(char::REPLACEMENT_CHARACTER);
        }
        self.position = 0;
        Ok(())
    }
}

impl Read for DecodedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.encoding == Encoding::Unknown {
            self.detect()?;
        }
        let ready = if self.encoding == Encoding::Raw {
            // Return the probe bytes before passing reads through directly.
            if self.position == self.filled {
                return Ok(read_chunk(&mut self.source, buf)?.len());
            }
            &self.undecoded[self.position..self.filled]
        } else {
            while self.position == self.decoded.len() {
                if self.at_end {
                    return Ok(0);
                }
                self.decode()?;
            }
            &self.decoded.as_bytes()[self.position..]
        };
        let count = ready.len().min(buf.len());
        buf[..count].copy_from_slice(&ready[..count]);
        self.position += count;
        Ok(count)
    }
}

/// Append the complete characters in `bytes` to `text`, using `unit` to read
/// each pair in the source byte order. Return the number of bytes consumed.
/// A trailing high surrogate stays undecoded because its pair may follow.
fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16, text: &mut String) -> usize {
    let (mut units, _) = bytes.as_chunks::<2>();
    if let [complete @ .., last] = units
        && matches!(unit(*last), 0xD800..=0xDBFF)
    {
        units = complete;
    }
    let chars = char::decode_utf16(units.iter().map(|&pair| unit(pair)));
    text.extend(chars.map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER)));
    units.len() * 2
}

/// Decode `bytes` up to an incomplete trailing sequence and return the number of bytes used.
fn decode_utf8(bytes: &[u8], text: &mut String) -> usize {
    let mut used = 0;
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        used += chunk.valid().len();
        let invalid = chunk.invalid();
        if invalid.is_empty() {
            break;
        }
        let incomplete = used + invalid.len() == bytes.len()
            && std::str::from_utf8(invalid).is_err_and(|error| error.error_len().is_none());
        if incomplete {
            break;
        }
        text.push(char::REPLACEMENT_CHARACTER);
        used += invalid.len();
    }
    used
}

#[cfg(test)]
mod tests {
    use super::{CHUNK_SIZE, DecodedReader};
    use std::io::{self, Read};

    /// Interrupts before each byte and before reporting EOF.
    struct OneByte<'a> {
        bytes: &'a [u8],
        interrupt: bool,
    }

    impl Read for OneByte<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            self.interrupt = !self.interrupt;
            if self.interrupt {
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.bytes.read(&mut buf[..1])
        }
    }

    fn check(input: &[u8], expected: &[u8]) {
        let one_byte = OneByte {
            bytes: input,
            interrupt: false,
        };
        for source in [Box::new(input) as Box<dyn Read + '_>, Box::new(one_byte)] {
            let mut output = Vec::new();
            DecodedReader::new(source).read_to_end(&mut output).unwrap();
            assert_eq!(output, expected, "{input:02x?}");
        }

        // A small destination can split the raw prefix or a UTF-8 character.
        let mut reader = DecodedReader::new(Box::new(input));
        let mut byte = [0];
        for &expected_byte in expected {
            reader.read_exact(&mut byte).unwrap();
            assert_eq!(byte[0], expected_byte);
        }
        assert_eq!(reader.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn input_without_a_byte_order_mark_is_unchanged() {
        for input in [
            &b""[..],
            b"a",
            b"a: 1\n",
            b"a\xFF\xFE",
            b"\xEF\xBB",
            b"\xFF\xFE",
            b"\xFE\xFF",
        ] {
            check(input, input);
        }
    }

    fn check_utf16(text: &str) {
        let mut little = vec![0xFF, 0xFE];
        let mut big = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            little.extend(unit.to_le_bytes());
            big.extend(unit.to_be_bytes());
        }
        check(&little, text.as_bytes());
        check(&big, text.as_bytes());
    }

    #[test]
    fn utf16_is_decoded_in_both_byte_orders() {
        check_utf16("ž: 🎵\n");
    }

    #[test]
    fn characters_can_span_the_scratch_buffer_boundary() {
        // The first chunk ends after three UTF-8 bytes or one high surrogate.
        let text = "x".repeat(CHUNK_SIZE - 3) + "🎵!";
        check(format!("\u{FEFF}{text}").as_bytes(), text.as_bytes());
        check_utf16(&("x".repeat(CHUNK_SIZE / 2 - 1) + "🎵!"));
    }

    #[test]
    fn interrupted_eof_preserves_the_incomplete_character() {
        for input in [&b"\xEF\xBB\xBF\xF0\x9F\x8E"[..], b"\xFF\xFE\x00\xD8"] {
            let eof = OneByte {
                bytes: &[],
                interrupt: false,
            };
            let mut reader = DecodedReader::new(Box::new(input.chain(eof)));
            let error = reader.read(&mut [0; 4]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
            let mut output = String::new();
            reader.read_to_string(&mut output).unwrap();
            assert_eq!(output, "\u{FFFD}");
        }
    }

    #[test]
    fn malformed_utf16_becomes_replacement_characters() {
        // A lone low surrogate, two high surrogates, then a truncated code unit.
        let input = b"\xFE\xFF\xDC\x00\xD8\x00\xD8\x00\x00a\x00";
        check(input, "\u{FFFD}\u{FFFD}\u{FFFD}a\u{FFFD}".as_bytes());
        // A high surrogate and the odd byte after it form one error at the end.
        check(b"\xFF\xFEa\x00\x00\xD8\x00", "a\u{FFFD}".as_bytes());
    }

    #[test]
    fn utf8_with_a_byte_order_mark_replaces_malformed_bytes() {
        check("\u{FEFF}ž: 🎵".as_bytes(), "ž: 🎵".as_bytes());
        check(
            b"\xEF\xBB\xBFa\xFFb\xE2\x82",
            "a\u{FFFD}b\u{FFFD}".as_bytes(),
        );
    }
}
