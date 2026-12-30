//! The media layer of an HLS source: what a playlist engine does with the bytes
//! of a segment. It does no I/O; the engine hands it bytes and takes tracks and
//! frames of the core out.
//!
//! This first step reads a **CMAF / fragmented MP4 init segment**
//! ([`Init::parse`]): the tracks of `moov` with their handler, timescale,
//! language, edit list and sample entry, the defaults of `mvex`, the protection
//! an encrypted entry declares and the `pssh` systems; and gives each track
//! oxrtc carries as the core's [`TrackInfo`](oxrtc_core::TrackInfo)
//! ([`InitTrack::track_info`]). A codec oxrtc does not carry (AV1, VP9, AC-3,
//! E-AC-3, MPEG-4 Part 2, MP3...) is an [`Entry::Unsupported`] beside the tracks
//! that are, with its sample entry type and the reason, never an error that
//! hides them.
//!
//! | Entry | Carried as | Notes |
//! |---|---|---|
//! | `avc1`, `avc3` | H.264 with SPS and PPS of `avcC` | NAL length size 1 to 4 kept; `avc3` and an empty `avcC` are in band |
//! | `hvc1`, `hev1` | H.265 with VPS, SPS and PPS of `hvcC` | the same |
//! | `mp4a` (object type 0x40) | AAC with the `AudioSpecificConfig` of `esds` | HE-AAC and PS read by the core's parser |
//! | `Opus` | Opus at 48 kHz | mono and stereo, mapping family 0 |
//! | `fLaC` | FLAC with STREAMINFO of `dfLa` | |
//! | `encv`, `enca` | the original format of `frma` | [`Protection`] says the scheme and the `tenc` defaults |
//!
//! The **media fragments** that follow it are read by [`FragmentReader`]: `moof` and `mdat`
//! pairs (a segment, an LL-HLS part, or parts concatenated) into the core's frames, the NAL
//! length prefix rewritten to four bytes, times exact on the core's clock, a segment cut by a
//! stall read up to the cut ([`FragmentEvent::Truncated`]). Bounded by [`MAX_SEGMENT_BYTES`],
//! [`MAX_SAMPLE_BYTES`], [`MAX_FRAGMENT_SAMPLES`] and [`MAX_FRAGMENTS`].
//!
//! An engine uses neither directly: [`SegmentReader`] takes every segment or part with what
//! the playlist says of it, tells the container from the bytes, applies the `EXT-X-MAP` init,
//! and gives the frames on one media clock that only goes forward across discontinuities and
//! restarted origins.
//!
//! Everything is bounded and nothing panics on input: [`MAX_INIT_BYTES`],
//! [`MAX_TRACKS`], [`MAX_DEPTH`].
#![forbid(unsafe_code)]

mod atoms;
mod audio_config;
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod build;
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod build_frag;
mod clock;
mod entry;
mod error;
mod fragment;
mod fragment_state;
mod init;
mod moof;
mod nal_config;
mod protection;
mod reader;
mod rescale;
mod sample;
mod segment;
mod sniff;
mod track_info;
mod unsupported;

pub use audio_config::{Esds, FlacConfig, OpusConfig, parse_dfla, parse_dops, parse_esds};
pub use clock::MAX_SKEW;
pub use entry::Entry;
pub use error::InitError;
pub use fragment::{
    EncryptedRun, EncryptedSample, FragmentEvent, FragmentReader, MAX_FRAGMENT_SAMPLES, MAX_FRAGMENTS,
    MAX_SAMPLE_BYTES, MAX_SEGMENT_BYTES, ReadFrame, ReadStats, SegmentError, SegmentRead, SkipReason,
};
pub use init::{Edit, Init, InitTrack, Trex};
pub use moof::{Aux, Known, Sample, Traf, TrafError, parse_moof};
pub use nal_config::{AvcConfig, HevcConfig, MAX_PARAM_SET, parse_avcc, parse_hvcc};
pub use protection::{Protection, Tenc, parse_sinf};
pub use reader::{Event, MediaFrame, ReadError, ResolvedKey, SegmentCtx, SegmentReader, Skip};
pub use sniff::{Format, sniff};
pub use unsupported::{Unsupported, Why, recognised};

/// Largest init segment read: real ones are 600 bytes to 5 KiB.
pub const MAX_INIT_BYTES: usize = 4 * 1024 * 1024;

/// Most tracks an init segment may declare.
pub const MAX_TRACKS: usize = 8;

/// Deepest box nesting followed inside a sample entry (the QuickTime `wave`
/// boxes an `esds` may hide in).
pub const MAX_DEPTH: usize = 16;

/// The harnesses of the fuzz targets (`fuzz/`) and their property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing_reader;

#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing_segment;

#[cfg(test)]
mod fragment_limits_tests;
#[cfg(test)]
mod fragment_tests;
#[cfg(test)]
mod fuzzing_reader_tests;
#[cfg(test)]
mod fuzzing_segment_tests;
#[cfg(test)]
mod fuzzing_tests;
#[cfg(test)]
mod tests;
