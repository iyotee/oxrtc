//! AV1 (AV1 Bitstream and Decoding Process Specification 1.0.0 with errata 1):
//! the OBU layer, the sequence header, the start of a frame header, and what a
//! gateway builds from them (`av1C`, the codec string, the core's parameters).
//!
//! - [`obu`]: OBU headers, `leb128`, the cutting of a stream into OBUs and
//!   temporal units (at most 256 OBUs per unit);
//! - [`sequence`]: the sequence header, through the colour configuration;
//! - [`frame`]: `show_existing_frame`, `frame_type`, `show_frame` of each frame
//!   header, and [`analyze`], which tells what a temporal unit holds;
//! - [`config`]: `av1C`, `av01.P.LLT.DD` and the core's `CodecParams`.
//!
//! The OBU extension (temporal and spatial ids) is kept on every [`obu::Obu`] and
//! summarized per unit: a scalable stream is carried whole, never filtered here.

pub mod config;
pub mod frame;
pub mod obu;
pub mod sequence;

pub use config::{Av1c, params};
pub use frame::{FrameStart, FrameType, UnitInfo, analyze, parse_frame_start};
pub use obu::{MAX_OBUS, Obu, parse_obus, read_leb128, split_temporal_units, write_leb128};
pub use sequence::{ColorConfig, SequenceHeader, parse_sequence_header};

#[cfg(test)]
mod tests;
