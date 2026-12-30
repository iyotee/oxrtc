//! What a whole scan of a file says: how long it lasts, where its complete
//! parts end, why the scan stopped.

use super::{Init, ReadAt, ReadError, ScanEnd, Scanner};

/// One track's stretch of time in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// The track's ID.
    pub track: u32,
    /// Its timescale.
    pub timescale: u32,
    /// Decode time of its first sample, in its timescale.
    pub first_dts: u64,
    /// Decode time of its last sample plus that sample's duration.
    pub end_dts: u64,
}

impl Span {
    /// How long the track lasts, in nanoseconds (0 for a timescale of 0).
    pub fn duration_ns(&self) -> u64 {
        self.nanos(self.end_dts.saturating_sub(self.first_dts))
    }

    fn nanos(&self, ticks: u64) -> u64 {
        let ns = u128::from(ticks).saturating_mul(1_000_000_000).checked_div(u128::from(self.timescale)).unwrap_or(0);
        u64::try_from(ns).unwrap_or(u64::MAX)
    }
}

/// The result of reading every part of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// Where the last complete part ends.
    pub valid_len: u64,
    /// Why the scan stopped.
    pub end: ScanEnd,
    /// Complete parts.
    pub parts: u64,
    /// Samples.
    pub samples: u64,
    /// Each track's stretch of time.
    pub spans: Vec<Span>,
    /// The file's duration from its parts, in nanoseconds: from the first
    /// decode time of any track to the last end of any, as MediaMTX 1.21.3
    /// says it (measured on a file whose sound starts after its picture).
    pub duration_ns: u64,
}

impl Summary {
    /// The duration the file has: `mvhd`'s when it says one, else the parts'.
    pub fn duration_ns_with(&self, init: &Init) -> u64 {
        match (init.duration, init.timescale) {
            (0, _) | (_, 0) => self.duration_ns,
            (ticks, scale) => {
                let ns = u128::from(ticks).saturating_mul(1_000_000_000) / u128::from(scale);
                u64::try_from(ns).unwrap_or(u64::MAX)
            }
        }
    }
}

/// Scans every part of `src` and says what it found; the samples are not kept.
pub fn summarize<R: ReadAt + ?Sized>(src: &R, init: &Init) -> Result<Summary, ReadError> {
    let mut scanner = Scanner::new(src, init)?;
    for sample in scanner.by_ref() {
        sample?;
    }
    Ok(Summary {
        valid_len: scanner.valid_len(),
        end: scanner.end().unwrap_or(ScanEnd::Clean),
        parts: scanner.parts(),
        samples: scanner.samples(),
        spans: scanner.spans().to_vec(),
        duration_ns: from_first_to_last(scanner.spans()),
    })
}

fn from_first_to_last(spans: &[Span]) -> u64 {
    let first = spans.iter().map(|span| span.nanos(span.first_dts)).min().unwrap_or(0);
    let end = spans.iter().map(|span| span.nanos(span.end_dts)).max().unwrap_or(0);
    end.saturating_sub(first)
}
