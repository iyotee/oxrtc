//! Raw byte streams as sources: a TCP socket, an HTTP body, a pipe, a file.
//!
//! A [`sniff`]er says which [`Format`] a stream is from its first bytes (and
//! confirms before it decides), a [`RawReader`] per format turns the bytes into
//! [`Unit`]s, a [`Registry`] holds the readers, and the [`Pump`] reads any
//! `AsyncRead` through them into the core's `ProducerSink`, bounded and paced.
//! No sockets here: whoever has a byte stream hands it in.
//!
//! This is the helper crate that the protocol crates (`http-client` for
//! `http(s)://`, the `tcp://` and UDP sources, the FFmpeg and exec pipes, SRT,
//! RTMP, the HTTP ingest) depend on, as they do on `oxrtc-mpegts` and
//! `oxrtc-audio`.
#![forbid(unsafe_code)]

mod access_unit;
mod adts;
mod annexb;
mod bitstream;
mod counters;
mod dater;
mod format;
mod identify;
mod mjpeg;
pub mod multipart;
mod pace;
mod pcm;
mod pump;
mod reader;
mod registry;
#[cfg(test)]
mod samples;
mod sniff;
mod sniff_adts;
mod sniff_multipart;
mod sniff_video;
mod sps_timing;
mod wav_source;

pub use adts::MAX_HELD as MAX_ADTS_HELD;
pub use bitstream::{MAX_ACCESS_UNIT, MAX_LEAD};
pub use counters::{PumpCounters, PumpStats};
pub use format::{DEFAULT_PCM_RATE, Format, HintError, PcmKind};
pub use identify::{Known, identify};
pub use pump::{DEFAULT_LEAD, Pump, PumpSpec, READ_BYTES};
pub use reader::{Dating, Note, RawError, RawReader, ReaderOptions, Unit};
pub use registry::{Factory, Registry, unsupported_text};
pub use sniff::{MAX_SNIFF, Sniff, sniff, sniff_at_end};

/// The harness of the fuzz target (`fuzz/`) and its property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_adts;
#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_annexb;
#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_mjpeg;
#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_pcm;

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod fuzzing_tests;

#[cfg(test)]
#[path = "fuzzing_adts_tests.rs"]
mod fuzzing_adts_tests;

#[cfg(test)]
#[path = "fuzzing_annexb_tests.rs"]
mod fuzzing_annexb_tests;

#[cfg(test)]
#[path = "fuzzing_mjpeg_tests.rs"]
mod fuzzing_mjpeg_tests;

#[cfg(test)]
#[path = "fuzzing_pcm_tests.rs"]
mod fuzzing_pcm_tests;
