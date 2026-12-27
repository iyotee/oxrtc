//! The messages every WebSocket signalling dialect of a pulled source speaks,
//! written once and read without I/O (F29 WS1): each has a bounded decoder
//! that never panics and an encoder.
//!
//! What the dialects share is here: what a frame says to the exchange
//! ([`Incoming`]), the bounds on what is read, the one reader of a candidate
//! line, and the [`Envelope`] the exchange (`source::ws_exchange`) is written
//! against. go2rtc's own envelope is [`go2rtc`], Amazon Kinesis' is
//! [`kinesis`]; OpenIPC's and SwitchBot's join them with their steps.

pub mod go2rtc;
pub mod kinesis;

use oxrtc_core::{IceServer, PeerError};

/// The largest frame read: the WebSocket client's own cap, so no text a
/// decoder sees is longer.
pub const MAX_MESSAGE: usize = 256 * 1024;
/// The longest candidate line taken.
pub const MAX_CANDIDATE_BYTES: usize = 1024;
/// The most characters of a server's error kept.
pub const MAX_ERROR_CHARS: usize = 200;

/// What a frame from the server says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    /// The SDP answer.
    Answer(String),
    /// A remote candidate line (`candidate:...`, without `a=`); `None` is an
    /// empty value: the server has no more.
    Candidate(Option<String>),
    /// An error the server wrote (go2rtc's `{"type": "error"}`): the reason,
    /// which is the server's text bounded and stripped of control
    /// characters. It ends the exchange.
    Error(String),
    /// A remark of the server that does not end anything (Kinesis' failed
    /// `STATUS_RESPONSE`): kept to say why an answer never came.
    Note(String),
    /// Any other type.
    Ignored,
}

/// A frame that is not a message, or whose answer is no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// Not a message of this envelope (not JSON, no type, a payload cut short).
    #[error("not a signalling message")]
    NotMessage,
    /// An answer message without an SDP in it.
    #[error("the answer holds no SDP")]
    EmptyAnswer,
}

/// How one dialect's messages are written and read: what the exchange needs
/// to speak go2rtc's WebSocket or Amazon Kinesis' with the same code.
pub trait Envelope: Send + Sync {
    /// The frame that carries the offer. `servers` are the ICE servers the
    /// source brings, for an envelope that can pass them on.
    fn offer(&self, sdp: &str, servers: &[IceServer]) -> String;

    /// The frame that carries one local candidate (the line has no `a=`).
    fn candidate(&self, line: &str) -> String;

    /// Reads one text frame.
    fn decode(&self, text: &str) -> Result<Incoming, DecodeError>;

    /// How the server's own `error` reads as a pulled source's failure.
    fn error_class(&self, reason: &str) -> PeerError;
}

/// A candidate value as one line `candidate:...`: an `a=` before it and the
/// line's end are taken off, nothing after its first line is read, and a line
/// that is not a candidate (or is over [`MAX_CANDIDATE_BYTES`]) is the same as
/// no candidate.
pub fn candidate_line(value: &str) -> Option<String> {
    let line = value.trim_start().split(['\r', '\n']).next().unwrap_or_default().trim();
    let line = line.strip_prefix("a=").unwrap_or(line).trim();
    (line.starts_with("candidate:") && line.len() <= MAX_CANDIDATE_BYTES && !line.bytes().any(|b| b < b' '))
        .then(|| line.to_owned())
}

/// A server's words, bounded and with no control character.
pub fn bounded_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_ERROR_CHARS).collect()
}

/// `Some` of the text unless it is empty or blank.
pub fn non_empty(text: Option<&str>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty()).map(str::to_owned)
}
