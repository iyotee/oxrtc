//! The multipart body a Tapo or Vigi camera's `/stream` connection carries,
//! once authenticated: a run of parts, each `--device-stream-boundary--`,
//! a bounded header block (`Content-Type`, `Content-Length`), and exactly
//! `Content-Length` bytes of body. Unlike [`crate::head`] this never ends
//! on its own: a camera holds the connection open and sends a part every
//! time it has one, so this reader is fed incrementally
//! ([`PartsReader::feed`]) and polled for whatever is already complete
//! ([`PartsReader::next_part`]), never blocking on a read itself.
//!
//! Three bounds, independent of how many bytes arrive in one read: a
//! part's body at [`MAX_PART_BODY`], its header block at
//! [`MAX_HEADERS_BYTES`] with at most [`MAX_HEADERS`] lines, and at most
//! [`MAX_BUFFERED_PARTS`] parsed parts waiting for [`PartsReader::next_part`]
//! before `feed` refuses more (a consumer that stopped reading must not let
//! a camera grow this reader's memory without bound).

use std::collections::VecDeque;

use thiserror::Error;

use crate::headers::{self, HeaderError, find_subslice};

/// Longest one part's body may be.
pub(crate) const MAX_PART_BODY: usize = 256 * 1024;
/// Longest one part's header block may be.
pub(crate) const MAX_HEADERS_BYTES: usize = 8 * 1024;
/// At most this many header lines in one part.
pub(crate) const MAX_HEADERS: usize = 16;
/// At most this many complete parts held unread.
pub(crate) const MAX_BUFFERED_PARTS: usize = 4;

/// One part: its headers and body, both already bound-checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Part {
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Part {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        headers::get(&self.headers, name)
    }
}

/// Why the stream of parts could not be read on.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum PartsError {
    /// A part's header block is longer than [`MAX_HEADERS_BYTES`], or its
    /// `Content-Length` claims more than [`MAX_PART_BODY`].
    #[error("a part over its bound")]
    TooLarge,
    /// A header block [`crate::headers::parse`] itself refused.
    #[error("{0}")]
    Headers(#[from] HeaderError),
    /// A part's headers have no `Content-Length`, or one that does not parse.
    #[error("a part with no usable Content-Length")]
    NoLength,
    /// [`MAX_BUFFERED_PARTS`] are already waiting for [`PartsReader::next_part`].
    #[error("more than {0} parts buffered unread")]
    ConsumerTooSlow(usize),
}

/// Parses `--device-stream-boundary--`-delimited parts out of bytes fed to
/// it as they arrive on the connection.
pub(crate) struct PartsReader {
    delimiter: Vec<u8>,
    buf: Vec<u8>,
    queue: VecDeque<Part>,
}

impl PartsReader {
    /// `boundary` without its own leading dashes (e.g. `device-stream-boundary--`);
    /// the delimiter searched for is `--` followed by it. A camera's boundary
    /// parameter is `--device-stream-boundary--` and its delimiter lines are
    /// `--` before that (four dashes), a CRLF after each body: the two-dash
    /// search finds the delimiter inside the four-dash line, and the dashes and
    /// CRLF before it go with the other bytes that are not a part.
    pub(crate) fn new(boundary: &str) -> Self {
        let mut delimiter = Vec::with_capacity(boundary.len() + 2);
        delimiter.extend_from_slice(b"--");
        delimiter.extend_from_slice(boundary.as_bytes());
        Self { delimiter, buf: Vec::new(), queue: VecDeque::new() }
    }

    /// Buffers `chunk` and parses as many whole parts out of it as it can.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Result<(), PartsError> {
        self.buf.extend_from_slice(chunk);
        while self.try_parse_one()? {}
        Ok(())
    }

    /// The next part already fully buffered, if any.
    pub(crate) fn next_part(&mut self) -> Option<Part> {
        self.queue.pop_front()
    }

    /// Parses one more part out of `self.buf` if a whole one is there;
    /// `Ok(true)` when it did (so the caller tries again), `Ok(false)` when
    /// it needs more bytes first.
    fn try_parse_one(&mut self) -> Result<bool, PartsError> {
        let Some(delimiter_at) = find_subslice(&self.buf, &self.delimiter) else {
            self.drop_junk_before_delimiter();
            return Ok(false);
        };
        let after_delimiter = delimiter_at + self.delimiter.len();
        let Some(line_end) = find_subslice(self.buf.get(after_delimiter..).unwrap_or(&[]), b"\r\n") else {
            if self.buf.len() - after_delimiter > MAX_HEADERS_BYTES {
                return Err(PartsError::TooLarge);
            }
            return Ok(false);
        };
        let headers_start = after_delimiter + line_end + 2;
        let Some(headers_end_rel) = find_subslice(self.buf.get(headers_start..).unwrap_or(&[]), b"\r\n\r\n") else {
            if self.buf.len() - headers_start > MAX_HEADERS_BYTES {
                return Err(PartsError::TooLarge);
            }
            return Ok(false);
        };
        if headers_end_rel > MAX_HEADERS_BYTES {
            return Err(PartsError::TooLarge);
        }
        let header_block = self.buf.get(headers_start..headers_start + headers_end_rel).unwrap_or(&[]);
        let headers = headers::parse(header_block, MAX_HEADERS)?;
        let length: usize =
            headers::get(&headers, "content-length").and_then(|v| v.parse().ok()).ok_or(PartsError::NoLength)?;
        if length > MAX_PART_BODY {
            return Err(PartsError::TooLarge);
        }
        let body_start = headers_start + headers_end_rel + 4;
        if self.buf.len() < body_start + length {
            return Ok(false);
        }
        if self.queue.len() >= MAX_BUFFERED_PARTS {
            return Err(PartsError::ConsumerTooSlow(MAX_BUFFERED_PARTS));
        }
        let body = self.buf.get(body_start..body_start + length).unwrap_or(&[]).to_vec();
        let consumed = body_start + length;
        self.buf = self.buf.get(consumed..).unwrap_or(&[]).to_vec();
        self.queue.push_back(Part { headers, body });
        Ok(true)
    }

    /// Drops bytes before the delimiter search could find none: a stray
    /// preamble, never allowed to grow past the header-block bound either.
    fn drop_junk_before_delimiter(&mut self) {
        let keep_tail = self.delimiter.len().saturating_sub(1);
        if self.buf.len() > MAX_HEADERS_BYTES + keep_tail {
            let drop_to = self.buf.len() - keep_tail;
            self.buf = self.buf.get(drop_to..).unwrap_or(&[]).to_vec();
        }
    }
}

#[cfg(test)]
#[path = "multipart_tests.rs"]
mod tests;
