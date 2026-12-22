//! Building blocks for targets that generate YAML with a known meaning.

use std::fmt::Write;

/// Render `text` as one double-quoted YAML scalar.
///
/// Everything outside printable ASCII is escaped, which keeps control
/// characters, YAML-specific line breaks and non-BMP characters inside the
/// scalar. Rust's `Debug` escaping is not valid YAML.
pub fn quoted(text: &str) -> String {
    let mut result = String::with_capacity(text.len() + 2);
    result.push('"');
    for ch in text.chars() {
        match ch {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            ' '..='~' => result.push(ch),
            _ => write!(result, "\\U{:08X}", u32::from(ch)).unwrap(),
        }
    }
    result.push('"');
    result
}

/// Read the byte at `index`, treating missing bytes as zero so that short
/// inputs still select a complete scenario.
pub fn byte(data: &[u8], index: usize) -> u8 {
    data.get(index).copied().unwrap_or(0)
}
