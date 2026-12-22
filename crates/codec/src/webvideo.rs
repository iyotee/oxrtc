//! What the three web video parsers ([`crate::vp8`], [`crate::vp9`],
//! [`crate::av1`]) share: one error type and the chroma subsampling every
//! sample entry spells.
//!
//! The rules are the crate's: a parser here is total (no input panics it),
//! bounded (a count the input declares never sizes a loop or an allocation) and
//! honest (a shape it does not understand is [`VideoError::Unsupported`], a
//! value the standard forbids is [`VideoError::Invalid`], and neither is ever
//! guessed into a number).

use oxrtc_core::Subsampling;
use oxrtc_core::bits::Exhausted;

/// Why a header was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VideoError {
    /// The data ends before the header does.
    #[error("the data ends early")]
    Truncated,
    /// A value the standard forbids.
    #[error("invalid: {0}")]
    Invalid(&'static str),
    /// A valid shape this reader does not carry.
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
}

impl From<Exhausted> for VideoError {
    fn from(_: Exhausted) -> Self {
        Self::Truncated
    }
}

/// The subsampling flags of a colour configuration (`subsampling_x`,
/// `subsampling_y`) as the core names it. VP9 and AV1 both say 4:2:0 for (1, 1),
/// 4:2:2 for (1, 0), 4:4:0 for (0, 1) and 4:4:4 for (0, 0).
pub fn subsampling(x: bool, y: bool) -> Subsampling {
    match (x, y) {
        (true, true) => Subsampling::Yuv420,
        (true, false) => Subsampling::Yuv422,
        (false, true) => Subsampling::Yuv440,
        (false, false) => Subsampling::Yuv444,
    }
}

/// The two flags of a [`Subsampling`]: the inverse of [`subsampling`].
pub fn subsampling_flags(s: Subsampling) -> (bool, bool) {
    match s {
        Subsampling::Yuv420 => (true, true),
        Subsampling::Yuv422 => (true, false),
        Subsampling::Yuv440 => (false, true),
        Subsampling::Yuv444 => (false, false),
    }
}

/// A bit writer for the tests: headers built field by field from the
/// specifications' syntax tables, so that a test reads like the table.
#[cfg(test)]
pub(crate) mod testbits {
    /// Bits written most significant first.
    #[derive(Default)]
    pub struct Bits {
        bytes: Vec<u8>,
        used: usize,
    }

    impl Bits {
        /// Appends the low `n` bits of `value`.
        pub fn put(mut self, value: u64, n: u32) -> Self {
            for i in (0..n).rev() {
                if self.used.is_multiple_of(8) {
                    self.bytes.push(0);
                }
                if (value >> i) & 1 == 1
                    && let Some(last) = self.bytes.last_mut()
                {
                    *last |= 0x80 >> (self.used % 8);
                }
                self.used += 1;
            }
            self
        }

        /// The bytes, the last one padded with zeros.
        pub fn done(self) -> Vec<u8> {
            self.bytes
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flags_and_the_names_agree() {
        for x in [false, true] {
            for y in [false, true] {
                assert_eq!(subsampling_flags(subsampling(x, y)), (x, y));
            }
        }
    }

    #[test]
    fn an_exhausted_reader_is_a_truncation() {
        assert_eq!(VideoError::from(Exhausted), VideoError::Truncated);
    }
}
