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
//! - [`flow`]: the acknowledgements the two ends owe each other;
//! - [`url`]: the client's address book - `rtmp(s|x)://` parsed into what a
//!   `connect`/`play`/`publish` needs (CLI2, D92);
//! - [`client_tls`]: the client's TLS policy - what `rtmps`/`rtmpx` verify,
//!   from the URL alone (CLI2, D92).
#![forbid(unsafe_code)]

pub mod chunk;
pub mod client_tls;
pub mod flow;
pub mod handshake;
pub mod message;
pub mod url;

pub use chunk::{ChunkError, ChunkLimits, ChunkReader, ChunkWriter, ReaderStats};
pub use client_tls::TlsPolicy;
pub use flow::Flow;
pub use handshake::{ClientHandshake, Form, HandshakeError, Scheme, ServerHandshake};
pub use message::{Control, LimitType, Message, UserControl};
pub use url::{DEFAULT_FLASH_VER, RtmpScheme, RtmpUrl};

/// The harness of the fuzz targets (`fuzz/`) and their property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod fuzzing_tests;
