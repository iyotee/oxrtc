//! The production reader of fragmented MP4 (F19S2): what recording and
//! playback read a segment file with. Written from ISO/IEC 14496-12 and what
//! MediaMTX 1.21.3 and oxrtc's writer put in a file, apart from the writer and
//! from the test reader (`crate::reader`), which stays independent so that it
//! can check this one.
//!
//! - [`Init::parse`] reads `ftyp` and `moov` (at most [`MAX_INIT_BYTES`], at
//!   most [`crate::MAX_TRACKS`] tracks): per track its id, handler, timescale,
//!   sample entry, codec configuration, picture size or channels and rate, the
//!   core's [`oxrtc_core::TrackInfo`] when the entry is one the writer writes,
//!   the `mvhd` duration and `moov/udta/mtxi`. An entry the reader does not
//!   convert (`mp4v`, `ipcm`...) is reported as such with its four letters
//!   ([`ReadError::UnsupportedEntry`]) by [`InitTrack::track_info`] and hides
//!   nothing else of the file.
//! - [`Scanner`] walks the `moof`/`mdat` pairs through a [`ReadAt`] and yields
//!   each sample's place ([`SampleRef`]) without reading its payload. The last
//!   part of a recording that was cut short is dropped, and
//!   [`Scanner::valid_len`] says where the complete ones end; [`summarize`]
//!   gives the duration from the parts when `mvhd` says 0, as a file does
//!   whose recorder died before it patched it.
//! - [`patch_mvhd_duration`] writes the duration of a finished segment into
//!   its `mvhd`, in place.
//! - [`Mp4Probe`] is what `oxrtc-recstore`'s store reads of a segment.
//!
//! Everything is bounded (a `moof` of 16 MiB, 4096 samples a `trun`, 1 << 20
//! parts a file, 4096 boxes a level) and nothing indexes a slice or panics on
//! input.

mod cursor;
mod entry;
mod init;
mod input;
mod mvhd;
mod probe;
mod scan;
mod scan_part;
mod summary;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_scan;

pub use entry::SampleEntry;
pub use init::{Init, InitTrack, Trex};
pub use input::ReadAt;
pub use mvhd::patch_mvhd_duration;
pub use probe::Mp4Probe;
pub use scan::{SampleRef, ScanEnd, Scanner};
pub use summary::{Span, Summary, summarize};

/// Most bytes of `ftyp` and `moov` together: a header is a few kilobytes.
pub const MAX_INIT_BYTES: usize = 4 * 1024 * 1024;

/// Largest `moof` read.
pub const MAX_MOOF_BYTES: u64 = 16 * 1024 * 1024;

/// Most samples one `trun` may declare.
pub const MAX_RUN_SAMPLES: u32 = 4096;

/// Most samples one `moof` holds, all its runs together.
pub const MAX_PART_SAMPLES: usize = 16 * 1024;

/// Most `moof`/`mdat` pairs one file is scanned for.
pub const MAX_PARTS: u64 = 1 << 20;

/// Why a file was not read, or one of its tracks was not converted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// The source failed to read.
    #[error("read failed: {0}")]
    Io(std::io::ErrorKind),
    /// A header that is not an MP4 init segment: no `ftyp`, no `moov`, a part
    /// before the `moov`.
    #[error("not an MP4 init segment: {0}")]
    NotInit(&'static str),
    /// More than the reader's bound of something.
    #[error("{what} is over the limit of {limit}")]
    TooLarge {
        /// What was too large.
        what: &'static str,
        /// The limit.
        limit: u64,
    },
    /// A sample entry the reader does not convert to a track: the four
    /// letters tell which (`mp4v`, `ipcm`...).
    #[error("sample entry {} is not converted", fourcc(.0))]
    UnsupportedEntry([u8; 4]),
    /// Bytes that do not add up.
    #[error("invalid {what}: {why}")]
    Invalid {
        /// What was being read.
        what: &'static str,
        /// What was wrong with it.
        why: &'static str,
    },
}

impl ReadError {
    pub(crate) const fn invalid(what: &'static str, why: &'static str) -> Self {
        Self::Invalid { what, why }
    }

    pub(crate) const fn short() -> Self {
        Self::Invalid { what: "box", why: "ends early" }
    }
}

impl From<std::io::Error> for ReadError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// Four letters as text, a byte that is not printable as `?`.
pub fn fourcc(code: &[u8; 4]) -> String {
    code.iter().map(|b| if b.is_ascii_graphic() { char::from(*b) } else { '?' }).collect()
}
