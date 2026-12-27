//! Byte ranges: the `Range` a request asks for, the `Content-Range` an answer
//! carries, and the slice taken out of a body whose server ignored the
//! request (it answered `200` with the whole resource).

use bytes::{Buf, Bytes};

/// A part of a resource: `len` bytes from `start` (to the end when `None`),
/// what an `EXT-X-BYTERANGE` or an `EXT-X-MAP` byte range names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// Offset of the first byte.
    pub start: u64,
    /// Number of bytes, or `None` for everything from `start` on.
    pub len: Option<u64>,
}

impl ByteRange {
    /// The `Range` request header: `bytes=start-last`, or `bytes=start-`.
    pub fn header(&self) -> String {
        match self.len {
            Some(len) if len > 0 => format!("bytes={}-{}", self.start, self.start.saturating_add(len - 1)),
            Some(_) => format!("bytes={}-{}", self.start, self.start),
            None => format!("bytes={}-", self.start),
        }
    }
}

/// What a `Content-Range` response header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentRange {
    /// `bytes first-last/total` (`total` is `None` for `*`): the body holds
    /// the bytes `first` to `last` included.
    Part {
        /// First byte of the body.
        first: u64,
        /// Last byte of the body, included.
        last: u64,
        /// Size of the whole resource, when the server knows it.
        total: Option<u64>,
    },
    /// `bytes */total`, the answer to a range past the end (`416`).
    Unsatisfied {
        /// Size of the resource.
        total: u64,
    },
}

fn number(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 19 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Reads a `Content-Range` value. Anything that is not the `bytes` unit with
/// digits only, a first byte not after the last one, and a last byte inside
/// the total, is `None`: a hostile value is never a range.
pub fn parse_content_range(value: &str) -> Option<ContentRange> {
    let rest = value.trim().strip_prefix("bytes")?.strip_prefix(' ')?.trim_start();
    let (span, total) = rest.split_once('/')?;
    let total = total.trim();
    let total = if total == "*" { None } else { Some(number(total)?) };
    let span = span.trim();
    if span == "*" {
        return total.map(|total| ContentRange::Unsatisfied { total });
    }
    let (first, last) = span.split_once('-')?;
    let (first, last) = (number(first.trim())?, number(last.trim())?);
    if first > last || total.is_some_and(|total| last >= total) {
        return None;
    }
    Some(ContentRange::Part { first, last, total })
}

/// Cuts the part a request asked for out of a body that may hold more: skips
/// `skip` bytes, then keeps `take` (all, when `None`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Slicer {
    skip: u64,
    take: Option<u64>,
}

impl Slicer {
    pub(crate) fn new(skip: u64, take: Option<u64>) -> Self {
        Self { skip, take }
    }

    /// The part of `chunk` that belongs to the slice.
    pub(crate) fn feed(&mut self, mut chunk: Bytes) -> Bytes {
        let skipped = self.skip.min(chunk.len() as u64);
        self.skip -= skipped;
        chunk.advance(usize::try_from(skipped).unwrap_or(usize::MAX));
        if let Some(left) = self.take.as_mut() {
            let kept = (*left).min(chunk.len() as u64);
            *left -= kept;
            chunk.truncate(usize::try_from(kept).unwrap_or(usize::MAX));
        }
        chunk
    }

    /// Everything the slice holds has been given.
    pub(crate) fn done(&self) -> bool {
        self.take == Some(0)
    }

    /// The bytes still wanted when the body ends: a short body is an error.
    pub(crate) fn missing(&self) -> u64 {
        self.take.unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_headers() {
        assert_eq!(ByteRange { start: 0, len: Some(10) }.header(), "bytes=0-9");
        assert_eq!(ByteRange { start: 100, len: None }.header(), "bytes=100-");
        assert_eq!(ByteRange { start: 5, len: Some(1) }.header(), "bytes=5-5");
        assert_eq!(
            ByteRange { start: u64::MAX - 1, len: Some(u64::MAX) }.header(),
            "bytes=18446744073709551614-18446744073709551615"
        );
    }

    #[test]
    fn content_range_values() {
        assert_eq!(
            parse_content_range("bytes 0-9/100"),
            Some(ContentRange::Part { first: 0, last: 9, total: Some(100) })
        );
        assert_eq!(parse_content_range("bytes 5-5/*"), Some(ContentRange::Part { first: 5, last: 5, total: None }));
        assert_eq!(parse_content_range("bytes */100"), Some(ContentRange::Unsatisfied { total: 100 }));
        for bad in [
            "",
            "bytes",
            "bytes 9-0/100",
            "bytes 0-100/100",
            "bytes -5/100",
            "bytes 0-9",
            "items 0-9/100",
            "bytes 0-9/-1",
            "bytes +0-9/100",
            "bytes 0-99999999999999999999/*",
            "bytes */*",
            "bytes 0x1-5/9",
        ] {
            assert_eq!(parse_content_range(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_slice_is_the_same_whatever_the_chunks() {
        let body: Vec<u8> = (0..=99).collect();
        for step in [1usize, 3, 7, 100] {
            let mut slicer = Slicer::new(10, Some(20));
            let mut got = Vec::new();
            for piece in body.chunks(step) {
                got.extend_from_slice(&slicer.feed(Bytes::copy_from_slice(piece)));
            }
            assert_eq!(got, body[10..30], "chunks of {step}");
            assert!(slicer.done());
        }
        let mut open = Slicer::new(95, None);
        assert_eq!(open.feed(Bytes::from(body)).len(), 5);
        assert!(!open.done());
        let mut short = Slicer::new(0, Some(8));
        short.feed(Bytes::from_static(b"abc"));
        assert_eq!(short.missing(), 5);
    }
}
