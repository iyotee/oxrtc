//! The bitstream parsers of the codecs oxrtc carries, as pure functions over
//! bytes (F30 CDC1, D114): a VP9 frame header, an AV1 sequence header, an MPEG
//! sequence header, an MPEG audio frame header, an AC-3 syncframe, a LATM
//! stream mux config, a KLV triplet, a FLAC STREAMINFO.
//!
//! The crate depends on `oxrtc-core` (the vocabulary: [`oxrtc_core::Codec`],
//! [`oxrtc_core::CodecParams`]) and `bytes` alone, does no I/O, and holds one
//! module per codec so that the three codec streams of F30 (web video, MPEG,
//! audio) add files and never lines to a shared one. Each module is empty until
//! the step that owns it (WEB2, MPG2, AUD5) fills it.
//!
//! The rules of every parser here are the workspace's, written once:
//!
//! - **total**: no input makes it panic, whatever the bytes and wherever they
//!   are cut;
//! - **bounded**: every loop and every allocation has a bound that does not
//!   depend on a length the input declares;
//! - **honest**: what the parser does not understand is `None` or an error,
//!   never a guess; a [`oxrtc_core::CodecParams`] it returns passed its
//!   constructor's checks.
#![forbid(unsafe_code)]

pub mod ac3;
pub mod av1;
pub mod flac;
pub mod klv;
pub mod latm;
pub mod mpa;
pub mod mpeg12v;
pub mod mpeg4v;
pub mod picture;
pub(crate) mod startcode;
pub mod vp8;
pub mod vp9;
pub mod vpcc;
pub mod webvideo;

/// The harness of the fuzz target (`fuzz/`) and its stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
/// The harness of the `codec_mpeg_headers` fuzz target and its property twin.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing_mpeg;
/// The harness of the `codec_web_video` fuzz target and its property twin.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing_web;
