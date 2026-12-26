//! The harness of the fuzz target `rtmp_commands`: any messages, in any order,
//! into a server session.
//!
//! The bytes are a script: each record is a kind, a message stream, a length and
//! that many bytes. A record is a command built from AMF values the bytes pick
//! (so that most reach a handler), the raw bytes as a command, a control, audio,
//! video, data or aggregate message, or a message of a type nobody defined. The
//! caller's part is played by the bytes too: a `Publish` or a `Play` is answered
//! as started, refused or not at all, as a byte says.

use std::collections::BTreeSet;

use bytes::Bytes;
use oxrtc_flv::amf::{AmfValue, write_items};

use crate::message::{COMMAND_AMF0, Message};
use crate::session::{Action, Event, MediaKind, Refusal, Role, ServerSession, SessionConfig};

/// Most messages of a script.
const MAX_RECORDS: usize = 600;
/// The most one input message may make the session send, aggregates apart.
const MAX_SENDS: usize = 8;
/// The most bytes of one message the session sends: statuses carry a
/// description of 200 characters at most, and a connect answer 32 codes.
const MAX_SENT_BYTES: usize = 4096;

fn check(holds: bool, what: &str) -> Result<(), String> {
    if holds { Ok(()) } else { Err(what.to_owned()) }
}

const NAMES: [&str; 20] = [
    "connect",
    "releaseStream",
    "FCPublish",
    "FCUnpublish",
    "createStream",
    "publish",
    "play",
    "deleteStream",
    "closeStream",
    "pause",
    "receiveAudio",
    "receiveVideo",
    "getStreamLength",
    "play2",
    "seek",
    "_checkbandwidth",
    "onStatus",
    "unknown",
    "@setDataFrame",
    "onMetaData",
];

const KEYS: [&str; 10] =
    ["cam", "live/cam", "cam?user=a&pass=b%40", "?video=h264", "", "..", "_publish/x", "a b", "x\u{0}y", "//cam//"];

fn key(byte: u8) -> &'static str {
    KEYS.get(usize::from(byte) % KEYS.len()).copied().unwrap_or("cam")
}

fn argument(kind: u8, byte: u8) -> AmfValue {
    match kind % 8 {
        0 => AmfValue::Null,
        1 => AmfValue::Number(f64::from(i8::from_le_bytes([byte])) * 100.0),
        2 => AmfValue::Boolean(byte.is_multiple_of(2)),
        3 => AmfValue::String(key(byte).to_owned()),
        4 => AmfValue::String(
            ["live", "record", "append", "x"].get(usize::from(byte) % 4).copied().unwrap_or("x").to_owned(),
        ),
        5 => AmfValue::object([
            ("app", key(byte).into()),
            ("tcUrl", "rtmp://h/live".into()),
            ("flashVer", "FMLE/3.0".into()),
            ("objectEncoding", f64::from(byte % 4).into()),
            ("fourCcList", AmfValue::StrictArray(vec!["hvc1".into(), "av01".into(), "vp09".into()])),
        ]),
        6 => AmfValue::EcmaArray(vec![("width".into(), f64::from(byte).into())]),
        _ => AmfValue::Undefined,
    }
}

/// A command message from five bytes.
fn command(stream_id: u32, bytes: &[u8]) -> Message {
    let at = |n: usize| bytes.get(n).copied().unwrap_or(0);
    let name = NAMES.get(usize::from(at(0)) % NAMES.len()).copied().unwrap_or("x");
    let mut values = vec![AmfValue::String(name.to_owned())];
    if at(1) % 5 != 0 {
        values.push(AmfValue::Number(f64::from(at(1))));
    }
    values.extend((2..bytes.len().min(8)).map(|n| argument(at(n), at(n + 1))));
    let payload = write_items(&values).unwrap_or_default();
    Message { chunk_stream_id: 3, timestamp: 0, type_id: COMMAND_AMF0, stream_id, payload: Bytes::from(payload) }
}

/// What the harness knows of the session's state, to hold it to its word.
#[derive(Default)]
struct Model {
    connected: bool,
    publishing: BTreeSet<u32>,
    known: BTreeSet<u32>,
    closed: bool,
}

impl Model {
    fn event(&mut self, session: &mut ServerSession, event: &Event, choice: u8) -> Result<Vec<Action>, String> {
        match event {
            Event::Connected(_) => {
                check(!self.connected, "connected twice")?;
                self.connected = true;
            }
            Event::Publish { stream_id, target, .. } => {
                check(self.connected, "a publish before the connect")?;
                check(!target.candidates.is_empty(), "a publish with no name")?;
                check(
                    !target.query.contains("pass=") && !target.query.contains("user="),
                    "credentials left in the query",
                )?;
                self.known.insert(*stream_id);
                return Ok(match choice % 3 {
                    0 => {
                        self.publishing.insert(*stream_id);
                        session.publish_started(*stream_id)
                    }
                    1 => session.publish_refused(*stream_id, &Refusal::Busy),
                    _ => Vec::new(),
                });
            }
            Event::Play { stream_id, target, .. } => {
                check(self.connected, "a play before the connect")?;
                check(!target.candidates.is_empty(), "a play with no name")?;
                return Ok(match choice % 3 {
                    0 => session.play_started(*stream_id),
                    1 => session.play_refused(*stream_id, &Refusal::NotFound),
                    _ => Vec::new(),
                });
            }
            Event::Media { stream_id, kind, .. } => {
                check(self.publishing.contains(stream_id), "media from a stream that is not publishing")?;
                check(matches!(kind, MediaKind::Audio | MediaKind::Video), "media of no kind")?;
            }
            Event::Metadata { stream_id, .. } => {
                check(self.publishing.contains(stream_id), "metadata from a stream that is not publishing")?;
            }
            Event::Stopped { stream_id, role } => {
                if *role == Role::Publisher {
                    self.publishing.remove(stream_id);
                }
            }
            Event::UnknownCommand { name } => check(name.chars().count() <= 64, "an unknown command name over 64")?,
            Event::ReceiveAudio { .. } | Event::ReceiveVideo { .. } | Event::Pause { .. } => {}
        }
        Ok(Vec::new())
    }

    fn apply(&mut self, session: &mut ServerSession, actions: Vec<Action>, choice: u8) -> Result<usize, String> {
        let mut queue = std::collections::VecDeque::from(actions);
        let mut sends = 0;
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Send(message) => {
                    sends += 1;
                    check(message.payload.len() <= MAX_SENT_BYTES, "a reply over the size bound")?;
                }
                Action::SetChunkSize(size) => check(size > 0, "a chunk size of 0")?,
                Action::Event(event) => queue.extend(self.event(session, &event, choice)?),
                Action::Close(_) => self.closed = true,
            }
            check(queue.len() < 1000, "the answers to events never end")?;
        }
        Ok(sends)
    }
}

/// `data` as a script of messages into a session.
///
/// # Errors
///
/// The invariant that broke.
pub fn commands_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&first, script)) = data.split_first() else { return Ok(()) };
    let config = SessionConfig {
        four_cc: vec!["hvc1".into(), "av01".into()],
        max_commands: u32::from(first % 16) + 2,
        ..SessionConfig::default()
    };
    let mut session = ServerSession::new(config);
    let mut model = Model::default();
    let mut cursor = script;
    let mut records = 0;
    let mut last = session.stats();
    while let Some((&[kind, stream, length, choice], rest)) = cursor.split_first_chunk::<4>() {
        records += 1;
        if records > MAX_RECORDS || model.closed {
            break;
        }
        let body = rest.get(..usize::from(length).min(rest.len())).unwrap_or_default();
        cursor = rest.get(body.len()..).unwrap_or_default();
        let stream_id = u32::from(stream % 6);
        let message = match kind % 9 {
            0..=3 => command(stream_id, body),
            4 => Message {
                chunk_stream_id: 3,
                timestamp: 0,
                type_id: COMMAND_AMF0,
                stream_id,
                payload: Bytes::copy_from_slice(body),
            },
            5 => Message {
                chunk_stream_id: 4,
                timestamp: u32::from(choice) << 20,
                type_id: [8, 9, 18, 15, 22].get(usize::from(choice) % 5).copied().unwrap_or(8),
                stream_id,
                payload: Bytes::copy_from_slice(body),
            },
            6 => Message {
                chunk_stream_id: 2,
                timestamp: 0,
                type_id: 1 + choice % 6,
                stream_id: 0,
                payload: Bytes::copy_from_slice(body),
            },
            7 => Message {
                chunk_stream_id: 3,
                timestamp: 0,
                type_id: 17,
                stream_id,
                payload: Bytes::copy_from_slice(body),
            },
            _ => Message {
                chunk_stream_id: 3,
                timestamp: 0,
                type_id: [16, 19, 99, 0].get(usize::from(choice) % 4).copied().unwrap_or(99),
                stream_id,
                payload: Bytes::copy_from_slice(body),
            },
        };
        let aggregate = message.type_id == 22;
        let actions = session.on_message(message);
        let sends = model.apply(&mut session, actions, choice)?;
        check(aggregate || sends <= MAX_SENDS, "one message made the session send more than eight")?;
        let now = session.stats();
        check(
            now.commands >= last.commands
                && now.media_dropped >= last.media_dropped
                && now.unknown_commands >= last.unknown_commands,
            "a counter went back",
        )?;
        last = now;
    }
    for event in session.finish() {
        check(matches!(event, Event::Stopped { .. }), "finish made an event that is not a stop")?;
    }
    check(session.finish().is_empty(), "finish found streams twice")
}
