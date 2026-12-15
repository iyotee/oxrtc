//! FLV for oxrtc: the format that RTMP messages and HTTP-FLV bodies both
//! carry (F10). A format helper with no I/O, on the core alone, as
//! `oxrtc-mp4` and `oxrtc-mpegts` are: the RTMP crate and the API both use it,
//! so that there is one place in the tree that knows FLV.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`amf`] | AMF0 and AMF3 values: the commands and the metadata of RTMP and FLV |
//!
//! Everything is bounded and nothing panics on input.
#![forbid(unsafe_code)]

pub mod amf;

/// The harnesses of the fuzz targets (`fuzz/`) and their property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

#[cfg(test)]
mod fuzzing_tests;
