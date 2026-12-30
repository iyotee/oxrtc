//! The session of a client that plays a stream, as a state machine on messages
//! (CLI3): `connect`, `createStream`, `play`, then the media.
//!
//! No socket and no clock, as [`super::ServerSession`]: the caller reads bytes
//! into a [`crate::ChunkReader`], feeds each [`Message`] to
//! [`ClientSession::on_message`] and carries out the [`ClientAction`]s that
//! come back, in order.
//!
//! `play` is sent once, after the answer to `createStream`; an answer that
//! comes again changes nothing. After an end or a refusal the session says
//! nothing more.

use bytes::Bytes;
use oxrtc_flv::amf::{AmfValue, Limits, write_items};

use crate::command::Command;
use crate::flow::Flow;
use crate::message::{
    AGGREGATE, AUDIO, COMMAND_AMF0, COMMAND_AMF3, Control, DATA_AMF0, DATA_AMF3, Message, SET_CHUNK_SIZE, UserControl,
    VIDEO,
};

/// The chunk stream of the commands of the connection.
const COMMAND_CSID: u32 = 3;
/// The chunk stream of the commands of a message stream (FFmpeg's).
const PLAY_CSID: u32 = 8;
/// The transaction of `connect` (fixed by the specification).
const CONNECT_TRANSACTION: f64 = 1.0;
/// The transaction of `createStream`.
const CREATE_TRANSACTION: f64 = 2.0;
/// What an AMF0 `@setDataFrame` string is on the wire: marker, length, text.
const SET_DATA_FRAME: &[u8] = b"\x02\x00\x0d@setDataFrame";
/// The longest text of a server kept for an error.
const MAX_TEXT: usize = 512;
/// The most parts taken out of one aggregate message.
const MAX_AGGREGATE: usize = 4096;

/// What the `connect` and the `play` say.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientConfig {
    /// The application (with the query of an authentication answer).
    pub app: String,
    /// `tcUrl`.
    pub tc_url: String,
    /// `flashVer`.
    pub flash_ver: String,
    /// `swfUrl`, when the URL asks for one.
    pub swf_url: Option<String>,
    /// `pageUrl`, when the URL asks for one.
    pub page_url: Option<String>,
    /// The argument of `play`: the stream key. A credential.
    pub stream: String,
    /// The Enhanced RTMP codecs this client reads (`fourCcList`).
    pub four_cc: Vec<String>,
    /// How much the server may buffer for this player, in milliseconds.
    pub buffer_ms: u32,
}

impl std::fmt::Debug for ClientConfig {
    // The stream key and an authentication answer never reach a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConfig").field("four_cc", &self.four_cc).finish_non_exhaustive()
    }
}

/// What the caller learns.
#[derive(Clone, Debug, PartialEq)]
pub enum ClientEvent {
    /// The `connect` was accepted.
    Connected,
    /// The server says the playback starts.
    Playing,
    /// One FLV tag: its type (8, 9 or 18), its time and its body.
    Media {
        /// The FLV tag type.
        tag: u8,
        /// Milliseconds.
        timestamp: u32,
        /// The tag's body.
        payload: Bytes,
    },
    /// The `connect` was refused: the server's description, where an
    /// authentication challenge is written.
    Rejected(String),
    /// The server has no such stream, or will not play it to us.
    Refused(String),
    /// The server answered an error to anything else.
    Failed(String),
    /// The stream ended.
    Ended,
}

/// What the session asks the caller to do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum ClientAction {
    /// Write this message.
    Send(Message),
    /// Something to act on.
    Event(ClientEvent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Connecting,
    Creating,
    /// `play` is sent, on this message stream.
    Playing {
        stream_id: u32,
        told: bool,
    },
    Closed,
}

/// The client side of one connection.
#[derive(Debug)]
pub struct ClientSession {
    config: ClientConfig,
    limits: Limits,
    flow: Flow,
    state: State,
    /// What the server said first, while the `connect` is unanswered.
    heard: Heard,
}

/// What has come from the server so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heard {
    Nothing,
    /// One Set Chunk Size and nothing else.
    ChunkSizeAlone,
    More,
}

/// A text of the server, cut to what an error may carry.
fn cut(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

fn command(chunk_stream_id: u32, stream_id: u32, values: &[AmfValue]) -> Message {
    Message {
        chunk_stream_id,
        timestamp: 0,
        type_id: COMMAND_AMF0,
        stream_id,
        payload: Bytes::from(write_items(values).unwrap_or_default()),
    }
}

/// The body of an FLV script tag from a data message: the AMF3 form's format
/// byte and the writing verb `@setDataFrame` are taken off.
fn script_body(type_id: u8, payload: &Bytes) -> Bytes {
    let mut body = payload.clone();
    if type_id == DATA_AMF3 && body.first() == Some(&0) {
        body = body.slice(1..);
    }
    if body.starts_with(SET_DATA_FRAME) {
        body = body.slice(SET_DATA_FRAME.len()..);
    }
    body
}

impl ClientSession {
    /// A session that has said nothing yet.
    #[must_use]
    pub fn new(config: ClientConfig) -> Self {
        Self {
            config,
            limits: Limits::default(),
            flow: Flow::default(),
            state: State::Connecting,
            heard: Heard::Nothing,
        }
    }

    /// Whether `play` has been sent.
    #[must_use]
    pub fn asked_to_play(&self) -> bool {
        matches!(self.state, State::Playing { .. })
    }

    /// The `connect` command: the first message after the handshake.
    #[must_use]
    pub fn connect(&self) -> Message {
        let config = &self.config;
        let mut object: Vec<(String, AmfValue)> = vec![
            ("app".into(), config.app.as_str().into()),
            ("flashVer".into(), config.flash_ver.as_str().into()),
            ("tcUrl".into(), config.tc_url.as_str().into()),
            ("fpad".into(), false.into()),
            ("capabilities".into(), 15.0.into()),
            ("audioCodecs".into(), 4071.0.into()),
            ("videoCodecs".into(), 252.0.into()),
            ("videoFunction".into(), 1.0.into()),
            ("objectEncoding".into(), 0.0.into()),
        ];
        if let Some(url) = &config.swf_url {
            object.push(("swfUrl".into(), url.as_str().into()));
        }
        if let Some(url) = &config.page_url {
            object.push(("pageUrl".into(), url.as_str().into()));
        }
        if !config.four_cc.is_empty() {
            let list = config.four_cc.iter().map(|c| c.as_str().into()).collect();
            object.push(("fourCcList".into(), AmfValue::StrictArray(list)));
        }
        let values = ["connect".into(), CONNECT_TRANSACTION.into(), AmfValue::Object(object)];
        command(COMMAND_CSID, 0, &values)
    }

    /// Whether the server looks as if it could not read the `connect`: go2rtc
    /// 1.9.15's AMF reader has no strict array, so a `connect` carrying a
    /// `fourCcList` is dropped without a word, and all it ever says is the Set
    /// Chunk Size it sends to everyone. The caller gives the answer a moment,
    /// then calls [`Self::connect_without_codecs`].
    #[must_use]
    pub fn connect_unread(&self) -> bool {
        self.state == State::Connecting && self.heard == Heard::ChunkSizeAlone && !self.config.four_cc.is_empty()
    }

    /// The `connect` again, without the `fourCcList`.
    pub fn connect_without_codecs(&mut self) -> Message {
        self.config.four_cc.clear();
        self.connect()
    }

    /// Counts `bytes` read from the server, and says the acknowledgement they
    /// call for.
    pub fn received(&mut self, bytes: usize) -> Option<Message> {
        self.flow.received(bytes).map(|control| control.message())
    }

    /// What one message of the server calls for, appended to `out`.
    pub fn on_message(&mut self, message: &Message, out: &mut Vec<ClientAction>) {
        if self.state == State::Closed {
            return;
        }
        self.heard = match (self.heard, message.type_id) {
            (Heard::Nothing, SET_CHUNK_SIZE) => Heard::ChunkSizeAlone,
            _ => Heard::More,
        };
        if message.type_id == AGGREGATE {
            let (parts, _) = super::aggregate::split(message, MAX_AGGREGATE);
            for part in parts.iter().filter(|p| p.type_id != AGGREGATE) {
                self.one(part, out);
            }
        } else {
            self.one(message, out);
        }
    }

    fn one(&mut self, message: &Message, out: &mut Vec<ClientAction>) {
        if self.state == State::Closed {
            return;
        }
        match message.type_id {
            AUDIO | VIDEO => Self::media(message.type_id, message.timestamp, message.payload.clone(), out),
            DATA_AMF0 | DATA_AMF3 => {
                Self::media(DATA_AMF0, message.timestamp, script_body(message.type_id, &message.payload), out);
            }
            COMMAND_AMF0 | COMMAND_AMF3 => {
                // A command this crate cannot read says nothing to a player.
                if let Ok(command) = Command::parse(message, &self.limits) {
                    self.command(&command, out);
                }
            }
            type_id => {
                if let Some(control) = Control::parse(type_id, &message.payload) {
                    self.control(&control, out);
                }
            }
        }
    }

    fn media(tag: u8, timestamp: u32, payload: Bytes, out: &mut Vec<ClientAction>) {
        out.push(ClientAction::Event(ClientEvent::Media { tag, timestamp, payload }));
    }

    fn control(&mut self, control: &Control, out: &mut Vec<ClientAction>) {
        if let Some(answer) = self.flow.on_control(control) {
            out.push(ClientAction::Send(answer.message()));
        }
        let ours = matches!(
            (control, self.state),
            (Control::UserControl(UserControl::StreamEof(id)), State::Playing { stream_id, .. }) if *id == stream_id
        );
        if ours {
            self.close(ClientEvent::Ended, out);
        }
    }

    fn close(&mut self, event: ClientEvent, out: &mut Vec<ClientAction>) {
        self.state = State::Closed;
        out.push(ClientAction::Event(event));
    }

    fn command(&mut self, command: &Command, out: &mut Vec<ClientAction>) {
        let info = command.args.get(1);
        let text = |name: &str| info.and_then(|i| i.get(name)).and_then(AmfValue::as_str).unwrap_or_default();
        match command.name.as_str() {
            "_result" if command.transaction == CONNECT_TRANSACTION && self.state == State::Connecting => {
                self.state = State::Creating;
                out.push(ClientAction::Event(ClientEvent::Connected));
                let values = ["createStream".into(), CREATE_TRANSACTION.into(), AmfValue::Null];
                out.push(ClientAction::Send(self::command(COMMAND_CSID, 0, &values)));
            }
            "_result" if command.transaction == CREATE_TRANSACTION && self.state == State::Creating => {
                self.play(info, out);
            }
            "_error" if command.transaction == CONNECT_TRANSACTION && self.state == State::Connecting => {
                let why = if text("description").is_empty() { text("code") } else { text("description") };
                self.close(ClientEvent::Rejected(cut(why)), out);
            }
            "_error" if command.transaction == CREATE_TRANSACTION && self.state == State::Creating => {
                self.close(ClientEvent::Failed(cut(text("code"))), out);
            }
            "onStatus" => self.status(text("level"), text("code"), text("description"), out),
            "close" => self.close(ClientEvent::Ended, out),
            // `onBWDone`, `_checkbw`, the answers of `releaseStream` and kin.
            _ => {}
        }
    }

    fn play(&mut self, id: Option<&AmfValue>, out: &mut Vec<ClientAction>) {
        let stream_id = id.and_then(AmfValue::as_f64).filter(|n| (1.0..=f64::from(u32::MAX)).contains(n));
        let Some(stream_id) = stream_id else {
            self.close(ClientEvent::Failed("createStream gave no stream id".to_owned()), out);
            return;
        };
        // In range and checked just above.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let stream_id = stream_id as u32;
        self.state = State::Playing { stream_id, told: false };
        let values = ["play".into(), 0.0.into(), AmfValue::Null, self.config.stream.as_str().into()];
        out.push(ClientAction::Send(command(PLAY_CSID, stream_id, &values)));
        let buffer = UserControl::SetBufferLength { stream_id, millis: self.config.buffer_ms };
        out.push(ClientAction::Send(Control::UserControl(buffer).message()));
    }

    fn status(&mut self, level: &str, code: &str, description: &str, out: &mut Vec<ClientAction>) {
        let full = || cut(&if description.is_empty() { code.to_owned() } else { format!("{code}: {description}") });
        match code {
            "NetStream.Play.Start" => {
                if let State::Playing { stream_id, told: false } = self.state {
                    self.state = State::Playing { stream_id, told: true };
                    out.push(ClientAction::Event(ClientEvent::Playing));
                }
            }
            "NetStream.Play.StreamNotFound" | "NetStream.Play.Failed" => {
                self.close(ClientEvent::Refused(full()), out);
            }
            "NetConnection.Connect.Rejected" => self.close(ClientEvent::Rejected(cut(description)), out),
            "NetStream.Play.UnpublishNotify" | "NetStream.Play.Stop" | "NetStream.Play.Complete" => {
                self.close(ClientEvent::Ended, out);
            }
            _ if level == "error" => self.close(ClientEvent::Failed(full()), out),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
