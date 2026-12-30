//! The session of one RTMP connection, as a state machine on messages (SRV2,
//! D204).
//!
//! No socket and no clock: the caller reads bytes into a
//! [`crate::ChunkReader`], feeds each [`Message`] to
//! [`ServerSession::on_message`] and carries out the [`Action`]s that come
//! back, in order: a message to write, a chunk size to switch the writer to, an
//! [`Event`] to decide on, or the end of the connection. Two things only the
//! caller can know are answered later, by name: whether a `publish` could claim
//! its stream ([`ServerSession::publish_started`],
//! [`ServerSession::publish_refused`]) and whether a `play` found one
//! ([`ServerSession::play_started`], [`ServerSession::play_refused`]).
//!
//! Everything a peer can make the session hold or answer is bounded:
//! [`SessionConfig`].

mod aggregate;
mod answers;
mod client;
mod data;
mod server;

pub use aggregate::split as split_aggregate;
pub use client::{ClientAction, ClientConfig, ClientEvent, ClientSession};
pub use server::ServerSession;

use bytes::Bytes;
use oxrtc_flv::amf::{AmfValue, Limits};

use crate::chunk::OUR_CHUNK_SIZE;
use crate::command::{ConnectInfo, PlayStart, PublishKind};
use crate::message::Message;
use crate::names::Target;

/// What the session asks the caller to do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Write this message.
    Send(Message),
    /// Write with this chunk size from now on
    /// ([`crate::ChunkWriter::set_chunk_size`] writes the announcement).
    SetChunkSize(u32),
    /// Something to decide on.
    Event(Event),
    /// Write what came before, then close the connection.
    Close(CloseReason),
}

/// Why the session ends the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CloseReason {
    /// The peer broke the protocol (the text names the rule, not the bytes).
    #[error("protocol violation: {0}")]
    Protocol(&'static str),
    /// More commands than anything legitimate sends before it starts
    /// publishing or playing, or more unknown ones than a client has reason
    /// to.
    #[error("too many commands")]
    TooManyCommands,
    /// A `publish` or `play` was refused: the answer is on its way, close
    /// once it is written.
    #[error("refused")]
    Refused,
}

/// Which way a message stream carries media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The client sends media.
    Publisher,
    /// The client receives media.
    Reader,
}

/// Audio or video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    /// Message type 8.
    Audio,
    /// Message type 9.
    Video,
}

/// What the caller learns.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The `connect` was answered.
    Connected(ConnectInfo),
    /// A `publish`: claim the stream, then say so with
    /// [`ServerSession::publish_started`] or
    /// [`ServerSession::publish_refused`].
    Publish {
        /// The message stream.
        stream_id: u32,
        /// The names the address may mean, and its credentials.
        target: Target,
        /// How the client announced it.
        kind: PublishKind,
    },
    /// A `play`: find the stream, then say so with
    /// [`ServerSession::play_started`] or [`ServerSession::play_refused`].
    Play {
        /// The message stream.
        stream_id: u32,
        /// The names the address may mean, and its credentials.
        target: Target,

        /// Where to start.
        start: PlayStart,
        /// -1 to the end.
        duration: f64,
        /// Whether to drop what plays now.
        reset: bool,
    },
    /// `receiveAudio`: whether the reader takes audio.
    ReceiveAudio {
        /// The message stream.
        stream_id: u32,
        /// On or off.
        on: bool,
    },
    /// `receiveVideo`.
    ReceiveVideo {
        /// The message stream.
        stream_id: u32,
        /// On or off.
        on: bool,
    },
    /// `pause`: the reader holds or resumes.
    Pause {
        /// The message stream.
        stream_id: u32,
        /// Paused or not.
        paused: bool,
    },
    /// A publisher's audio or video message.
    Media {
        /// The message stream.
        stream_id: u32,
        /// Audio or video.
        kind: MediaKind,
        /// Milliseconds, 32 bits.
        timestamp: u32,
        /// The FLV tag body.
        payload: Bytes,
    },
    /// A publisher's data message: `onMetaData` (`@setDataFrame` is taken
    /// off), `onTextData`, `onCuePoint`.
    Metadata {
        /// The message stream.
        stream_id: u32,
        /// The handler: `onMetaData`...
        name: String,
        /// What it carries.
        values: Vec<AmfValue>,
    },
    /// A message stream stops publishing or playing (`deleteStream`,
    /// `closeStream`, `FCUnpublish`).
    Stopped {
        /// The message stream.
        stream_id: u32,
        /// Which way it went.
        role: Role,
    },
    /// A command nobody knows, the first time that name is seen on this
    /// connection (answered `_error`; a log line may name it, never its
    /// arguments).
    UnknownCommand {
        /// Its name, cut to a short length.
        name: String,
    },
}

/// Why the caller turns a `publish` or a `play` down. The wording the client
/// reads is the session's: the caller cannot put a stream key in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No such stream and none may be made, or a name that is not one.
    BadName,
    /// The stream already has a publisher and the policy keeps it.
    Busy,
    /// The credentials are missing or wrong, or the client may not.
    Unauthorized,
    /// A reader asked for a stream that is not there.
    NotFound,
    /// A limit of the server (streams, publishers, readers).
    Limit,
    /// Anything else, with a short description for the client (control
    /// characters are removed and the length is bounded; it must not quote
    /// the key).
    Failed(String),
}

/// What a session holds and sends, at most.
#[derive(Clone, Debug)]
pub struct SessionConfig {
    /// The Window Acknowledgement Size announced (2,500,000, as FMS and
    /// MediaMTX).
    pub window: u32,
    /// The chunk size the server writes with.
    pub chunk_size: u32,
    /// Message streams a connection may have.
    pub max_streams: usize,
    /// Commands accepted before the first `publish` or `play`.
    pub max_commands: u32,
    /// Unknown commands answered before the connection is closed.
    pub max_unknown: u32,
    /// Messages in one aggregate.
    pub max_aggregate: usize,
    /// What a command or data message may hold.
    pub amf: Limits,
    /// The Enhanced RTMP codecs this server takes, offered back in the
    /// `connect` answer to a client that sent a `fourCcList` (the codes that
    /// are in both lists, in the client's order).
    pub four_cc: Vec<String>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            window: 2_500_000,
            chunk_size: OUR_CHUNK_SIZE,
            max_streams: 4,
            max_commands: 64,
            max_unknown: 64,
            max_aggregate: 256,
            amf: Limits::default(),
            four_cc: Vec::new(),
        }
    }
}

/// What the session counted, for the registry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    /// Command messages read.
    pub commands: u64,
    /// Commands no variant names.
    pub unknown_commands: u64,
    /// Audio, video and data messages dropped: on a stream that is not
    /// publishing, or aggregates' sub-messages that were not media.
    pub media_dropped: u64,
    /// Messages that were not AMF this crate reads.
    pub unreadable: u64,
    /// Shared objects and other messages read past.
    pub ignored: u64,
    /// Aggregate messages split.
    pub aggregates: u64,
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
