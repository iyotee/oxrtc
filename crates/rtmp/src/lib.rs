//! RTMP: the wire, as state machines on bytes.
//!
//! The protocol modules hold no socket and no clock: a caller feeds the bytes it
//! read and writes the bytes it is handed, and puts its own deadlines around
//! both. [`server`] is that caller for the listener and [`source`] for the pull
//! source. This crate holds
//! what an RTMP server and an RTMP client share (D86):
//!
//! - [`handshake`]: the three-packet handshake of both ends, the plain form and
//!   the one Flash Player 9 introduced, signed with HMAC-SHA256;
//! - [`chunk`]: the chunk stream - messages cut into chunks and put together
//!   again, within bounds the caller sets;
//! - [`message`]: the message types and the protocol control messages;
//! - [`flow`]: the acknowledgements the two ends owe each other;
//! - [`command`], [`reply`], [`names`] and [`session`]: what a server does with
//!   the commands of a client, and how its address reaches a stream (SRV2);
//! - [`challenge`]: the client's answer to an Adobe or Limelight
//!   authentication challenge (CLI2, D92);
//! - [`server`]: the listener, its limits and the connections it holds (SRV3,
//!   D243);
//! - [`url`]: the client's address book - `rtmp(s|x)://` parsed into what a
//!   `connect`/`play`/`publish` needs (CLI2, D92);
//! - [`client_tls`]: the client's TLS policy - what `rtmps`/`rtmpx` verify,
//!   from the URL alone (CLI2, D92);
//! - [`source`]: the pull source, an RTMP stream as a source of the hub (CLI3).
#![forbid(unsafe_code)]

pub mod challenge;
pub mod chunk;
pub mod client_tls;
pub mod command;
pub mod flow;
pub mod handshake;
pub mod message;
pub mod names;
pub mod reply;
pub mod server;
pub mod session;
pub mod source;
pub mod url;

pub use chunk::{ChunkError, ChunkLimits, ChunkReader, ChunkWriter, ReaderStats};
pub use client_tls::TlsPolicy;
pub use command::{Command, ConnectInfo, PlayStart, PublishKind, Request};
pub use flow::Flow;
pub use handshake::{ClientHandshake, Form, HandshakeError, Scheme, ServerHandshake};
pub use message::{Control, LimitType, Message, UserControl};
pub use names::Target;
pub use server::{ConnInfo, ConnRegistry, ConnState, Counter, RtmpServer, RtmpServerConfig, RtmpStats};
pub use session::{
    Action, ClientAction, ClientConfig, ClientEvent, ClientSession, CloseReason, Event, Refusal, ServerSession,
    SessionConfig,
};
pub use source::RtmpFactory;
pub use url::{DEFAULT_FLASH_VER, RtmpScheme, RtmpUrl};

/// The harness of the fuzz targets (`fuzz/`) and their property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_client;

#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_commands;

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod fuzzing_tests;
