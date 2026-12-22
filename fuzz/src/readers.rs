//! `std::io::Read` implementations that exercise the streaming input paths.

use std::io::{self, Read};

/// Returns at most `chunk_size` bytes per call, so that tokens, UTF-8
/// sequences and line breaks are split across reads.
pub struct Chunked<'a> {
    remaining: &'a [u8],
    chunk_size: usize,
}

impl<'a> Chunked<'a> {
    /// A `chunk_size` of zero is treated as one, since a reader returning no
    /// bytes signals the end of the input.
    pub fn new(input: &'a [u8], chunk_size: usize) -> Self {
        Self {
            remaining: input,
            chunk_size: chunk_size.max(1),
        }
    }
}

impl Read for Chunked<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = output.len().min(self.chunk_size).min(self.remaining.len());
        output[..count].copy_from_slice(&self.remaining[..count]);
        self.remaining = &self.remaining[count..];
        Ok(count)
    }
}

/// Reports one I/O error once `fail_at` bytes have been returned, then
/// continues with the remaining input.
pub struct Faulting<'a> {
    remaining: &'a [u8],
    before_failure: usize,
    failed: bool,
}

impl<'a> Faulting<'a> {
    pub fn new(input: &'a [u8], fail_at: usize) -> Self {
        Self {
            remaining: input,
            before_failure: fail_at,
            failed: false,
        }
    }
}

impl Read for Faulting<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        if !self.failed && self.before_failure == 0 {
            self.failed = true;
            return Err(io::Error::other("fuzz-injected reader failure"));
        }
        let mut count = output.len().min(self.remaining.len());
        if !self.failed {
            count = count.min(self.before_failure);
            self.before_failure -= count;
        }
        output[..count].copy_from_slice(&self.remaining[..count]);
        self.remaining = &self.remaining[count..];
        Ok(count)
    }
}
