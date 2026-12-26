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
//! - [`command`], [`reply`], [`names`] and [`session`]: what a server does with
//!   the commands of a client, and how its address reaches a stream (SRV2).
#![forbid(unsafe_code)]

pub mod chunk;
pub mod command;
pub mod flow;
pub mod handshake;
pub mod message;
pub mod names;
pub mod reply;
pub mod session;

pub use chunk::{ChunkError, ChunkLimits, ChunkReader, ChunkWriter, ReaderStats};
pub use command::{Command, ConnectInfo, PlayStart, PublishKind, Request};
pub use flow::Flow;
pub use handshake::{ClientHandshake, Form, HandshakeError, Scheme, ServerHandshake};
pub use message::{Control, LimitType, Message, UserControl};
pub use names::Target;
pub use session::{Action, CloseReason, Event, Refusal, ServerSession, SessionConfig};

/// The harness of the fuzz targets (`fuzz/`) and their property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_commands;

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod fuzzing_tests;
