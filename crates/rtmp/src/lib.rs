//! RTMP: the wire, as state machines on bytes.
//!
//! No socket and no clock here: a caller feeds the bytes it read and writes the
//! bytes it is handed, and puts its own deadlines around both. This crate holds
//! what an RTMP server and an RTMP client share (D86):
//!
//! - [`handshake`]: the three-packet handshake of both ends, the plain form and
//!   the one Flash Player 9 introduced, signed with HMAC-SHA256;
//! - [`chunk`]: the chunk stream - messages cut into chunks and put together
//!   again, within bounds the caller sets;
//! - [`message`]: the message types and the protocol control messages;
//! - [`flow`]: the acknowledgements the two ends owe each other.
#![forbid(unsafe_code)]

pub mod chunk;
pub mod flow;
pub mod handshake;
pub mod message;

pub use chunk::{ChunkError, ChunkLimits, ChunkReader, ChunkWriter, ReaderStats};
pub use flow::Flow;
pub use handshake::{ClientHandshake, Form, HandshakeError, Scheme, ServerHandshake};
pub use message::{Control, LimitType, Message, UserControl};

/// The harness of the fuzz targets (`fuzz/`) and their property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod fuzzing_tests;
