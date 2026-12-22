#![cfg_attr(not(test), no_main)]
#![allow(
    dead_code,
    reason = "the target types are deserialization shapes; their values are discarded"
)]

//! Errors must be safe to show and must point into the input.
//!
//! The document is read into a type picked to provoke as many kinds of error
//! as possible. Every error is rendered in one of the supported ways, which
//! must not panic or emit terminal control characters, and each location it
//! reports is compared with the input text.

use std::collections::BTreeMap;
use std::fmt::Debug;

use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_saphyr::{Commented, Error, Options, Spanned, Tagged};
use serde_saphyr_fuzz::diagnostics::{self, Text};
use serde_saphyr_fuzz::options::{
    CONTROL_BYTES, control, deserializer_options, without_reader_cap,
};
use serde_saphyr_fuzz::readers::Chunked;
use serde_saphyr_fuzz::value::Value;

/// Control bytes: deserializer options, then the target type, the rendering
/// variant and the reader chunk size. The document follows.
const HEADER: usize = CONTROL_BYTES + 3;
const MAX_DOCUMENT_BYTES: usize = 16 * 1024;
const MAX_STREAM_DOCUMENTS: usize = 8;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Strict {
    name: String,
    count: u8,
    #[serde(default)]
    ratio: Option<f32>,
    #[serde(default)]
    letters: Vec<char>,
    #[serde(default)]
    nested: Option<Box<Strict>>,
}

#[derive(Debug, Deserialize)]
enum Shape {
    Unit,
    Newtype(i16),
    Tuple(bool, String),
    Struct { width: u32, label: Option<String> },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind")]
enum Internal {
    Circle { radius: f64 },
    Square { side: u16 },
    Empty,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "t", content = "c")]
enum Adjacent {
    Number(i8),
    Words(Vec<String>),
    Nothing,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Untagged {
    Number(i64),
    Text(String),
    List(Vec<Untagged>),
    Map(BTreeMap<String, Untagged>),
}

#[derive(Debug, Deserialize)]
struct Flattened {
    id: u32,
    #[serde(flatten)]
    rest: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct Marker;

#[derive(Debug, Deserialize)]
struct Meters(f64);

#[derive(Debug, Deserialize)]
struct Pair(i32, u64);

#[derive(Debug, Deserialize)]
struct Annotated {
    value: Tagged<Commented<String>>,
    #[serde(default)]
    items: Vec<Spanned<Commented<i32>>>,
}

/// Requests a byte buffer, the shape used for `!!binary` scalars.
#[derive(Debug)]
struct Bytes(Vec<u8>);

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BytesVisitor;

        impl<'de> serde::de::Visitor<'de> for BytesVisitor {
            type Value = Bytes;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("bytes")
            }

            fn visit_bytes<E>(self, bytes: &[u8]) -> Result<Bytes, E> {
                Ok(Bytes(bytes.to_vec()))
            }

            fn visit_byte_buf<E>(self, bytes: Vec<u8>) -> Result<Bytes, E> {
                Ok(Bytes(bytes))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut access: A,
            ) -> Result<Bytes, A::Error> {
                let mut bytes = Vec::new();
                while let Some(byte) = access.next_element()? {
                    bytes.push(byte);
                }
                Ok(Bytes(bytes))
            }
        }

        deserializer.deserialize_byte_buf(BytesVisitor)
    }
}

struct Case<'a> {
    /// The document, or `None` when it is not UTF-8.
    text: Option<&'a str>,
    bytes: &'a [u8],
    options: Options,
    render: u8,
    chunk_size: usize,
}

impl Case<'_> {
    /// Check one error. `positions` is the text its locations refer to.
    fn check(&self, error: &Error, positions: Option<&Text<'_>>) {
        diagnostics::check_error(error);
        if let Some(positions) = positions {
            positions.check_error_locations(error);
        }
        diagnostics::render(error, self.text, self.render);
        // A second, unrelated variant per error keeps short runs productive.
        diagnostics::render(error, self.text, self.render.rotate_left(3) ^ 0x5a);
    }

    fn run<T: DeserializeOwned + Debug>(&self) {
        // Readers decode a leading byte order mark away; string input keeps it
        // as a character, so the two see different character offsets.
        let decoded = self
            .text
            .map(|text| text.strip_prefix('\u{feff}').unwrap_or(text));
        let reader_positions = decoded.map(Text::new);
        let reader_positions = reader_positions.as_ref();

        if let Some(text) = self.text {
            let positions = Text::new(text);
            if let Err(error) = serde_saphyr::from_str_with_options::<T>(text, self.options.clone())
            {
                self.check(&error, Some(&positions));
            }
            if let Err(error) = serde_saphyr::from_str_multiple_with_options::<T, Vec<T>>(
                text,
                self.options.clone(),
            ) {
                self.check(&error, Some(&positions));
            }
        } else if let Err(error) =
            serde_saphyr::from_slice_with_options::<T>(self.bytes, self.options.clone())
        {
            self.check(&error, None);
        }

        let reader = Chunked::new(self.bytes, self.chunk_size);
        if let Err(error) =
            serde_saphyr::from_reader_with_options::<_, T>(reader, self.options.clone())
        {
            self.check(&error, reader_positions);
        }

        // The iterator keeps going after an error, so one input can report
        // several errors from different documents.
        let mut reader = Chunked::new(self.bytes, self.chunk_size);
        let documents = serde_saphyr::read_with_options::<_, T>(&mut reader, self.options.clone());
        for document in documents.take(MAX_STREAM_DOCUMENTS) {
            if let Err(error) = document {
                self.check(&error, reader_positions);
            }
        }
    }
}

fn check_input(data: &[u8]) {
    let bytes = data.get(HEADER..).unwrap_or_default();
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return;
    }
    let case = Case {
        text: std::str::from_utf8(bytes).ok(),
        bytes,
        // The reader cap is a property of the fuzz budgets, not of the input.
        options: without_reader_cap(deserializer_options(data)),
        render: control(data, CONTROL_BYTES + 1),
        chunk_size: usize::from(control(data, CONTROL_BYTES + 2)) + 1,
    };

    match control(data, CONTROL_BYTES) % 24 {
        0 => case.run::<Value>(),
        1 => case.run::<serde_json::Value>(),
        2 => case.run::<IgnoredAny>(),
        3 => case.run::<Strict>(),
        4 => case.run::<Vec<Shape>>(),
        5 => case.run::<BTreeMap<String, Internal>>(),
        6 => case.run::<Vec<Adjacent>>(),
        7 => case.run::<Untagged>(),
        8 => case.run::<Flattened>(),
        9 => case.run::<(u8, i64, f32)>(),
        10 => case.run::<BTreeMap<i32, bool>>(),
        11 => case.run::<String>(),
        12 => case.run::<Bytes>(),
        13 => case.run::<char>(),
        14 => case.run::<Option<()>>(),
        15 => case.run::<BTreeMap<Vec<Option<String>>, IgnoredAny>>(),
        16 => case.run::<[u16; 3]>(),
        17 => case.run::<Marker>(),
        18 => case.run::<Vec<Meters>>(),
        19 => case.run::<BTreeMap<String, Pair>>(),
        20 => case.run::<Annotated>(),
        21 => case.run::<Spanned<Vec<Spanned<Option<bool>>>>>(),
        22 => case.run::<(i128, u128, f64)>(),
        _ => case.run::<Shape>(),
    }
}

serde_saphyr_fuzz::fuzz_entry!(check_input);
