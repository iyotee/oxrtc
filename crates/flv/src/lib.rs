//! FLV for oxrtc: the format that RTMP messages and HTTP-FLV bodies both
//! carry (F10). A format helper with no I/O, on the core alone, as
//! `oxrtc-mp4` and `oxrtc-mpegts` are: the RTMP crate and the API both use it,
//! so that there is one place in the tree that knows FLV.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`amf`] | AMF0 and AMF3 values: the commands and the metadata of RTMP and FLV |
//! | [`Demuxer`] | an FLV byte stream, read in pieces of any size, into tracks and frames |
//! | [`TagDemuxer`] | one tag at a time (an RTMP audio, video or data message is one) |
//! | [`header`], [`config_record`] | the file and tag headers, `avcC` and `hvcC` |
//!
//! Everything is bounded and nothing panics on input.
#![forbid(unsafe_code)]

pub mod amf;
pub mod config_record;
mod demux;
mod enhanced;
mod error;
mod events;
pub mod header;
mod legacy;
mod metadata;
mod nal;
mod reader;
mod tag_media;
mod timeline;

pub mod publish;

pub use demux::Demuxer;
pub use error::{FlvError, Refusal};
pub use events::{Counters, Event, Limits, Metadata};
pub use reader::TagDemuxer;

/// The harnesses of the fuzz targets (`fuzz/`) and their property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

#[cfg(test)]
mod fuzzing_flv_tests;
#[cfg(test)]
mod fuzzing_tests;
