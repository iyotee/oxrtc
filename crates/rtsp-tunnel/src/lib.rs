//! RTSP inside another protocol, for the two tunnels cameras and clients use:
//!
//! * **WebSocket** (RFC 6455): the RTSP byte stream, interleaved RTP included,
//!   carried by data frames. The ONVIF streaming specification names the
//!   subprotocol `rtsp.onvif.org` (what MediaMTX 1.21.3 speaks); go2rtc 1.9.15
//!   and the Axis cameras it was written for use `binary`.
//! * **HTTP**, Apple's QuickTime tunnel (FFmpeg `-rtsp_transport http`,
//!   gortsplib's `TunnelHTTP`): a `GET` carries the server's bytes as they are,
//!   a `POST` with the same `x-sessioncookie` carries the client's bytes in
//!   base64, one never-ending body.
//!
//! Everything here is a state machine on bytes: no socket, no clock of its own,
//! no random source (the caller gives nonces and masking keys), so each half of
//! both sides is tested and fuzzed as it is. Every buffer and table is bounded
//! and nothing panics on input.
//!
//! | Module | What it does |
//! |---|---|
//! | [`head`] | the HTTP/1 head that starts a tunnel, request or response |
//! | [`websocket`] | the upgrade of both sides (`Sec-WebSocket-Accept`, subprotocols) |
//! | [`frame`] | WebSocket frames written |
//! | [`decoder`] | WebSocket frames read, from reads cut anywhere |
//! | [`quicktime`] | the `GET` and `POST` of the HTTP tunnel, both sides |
//! | [`base64_stream`] | the tunnel's never-ending base64 body |
//! | [`table`] | the half-open `GET`/`POST` pairs a server holds |
#![forbid(unsafe_code)]

pub mod base64_stream;
pub mod decoder;
pub mod frame;
pub mod head;
pub mod quicktime;
pub mod table;
pub mod websocket;

#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
#[cfg(test)]
mod fuzzing_tests;

pub use base64_stream::{Base64Error, Base64Stream};
pub use decoder::{Control, Decoder, Side, WsError};
pub use head::{Head, HeadError, MAX_HEAD_BYTES, MAX_HEAD_LINES, parse_head};
pub use table::{Offer, TableError, TableLimits, TunnelTable};
