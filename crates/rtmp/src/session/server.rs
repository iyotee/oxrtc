//! The server end of an RTMP connection.

use std::collections::BTreeMap;

use crate::command::{Command, ConnectInfo, PlayStart, PublishKind, Request};
use crate::flow::Flow;
use crate::message::{
    AGGREGATE, AUDIO, COMMAND_AMF0, COMMAND_AMF3, Control, DATA_AMF0, DATA_AMF3, LimitType, Message, UserControl, VIDEO,
};
use crate::names::{self, Target};
use crate::reply::{self, Level};

use super::{Action, CloseReason, Event, MediaKind, Role, SessionConfig, SessionStats, aggregate, data};

/// What one message stream is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Idle,
    /// A `publish` the caller has not answered.
    PublishPending,
    Publishing,
    /// A `play` the caller has not answered; whether to send `Play.Reset`.
    PlayPending {
        reset: bool,
    },
    Playing,
}

/// The names of unknown commands remembered, to say each once.
const MAX_REMEMBERED: usize = 16;

/// One connection's commands, message streams and flow control.
#[derive(Debug)]
pub struct ServerSession {
    config: SessionConfig,
    flow: Flow,
    connected: Option<ConnectInfo>,
    pub(super) streams: BTreeMap<u32, State>,
    next_stream: u32,
    commands: u32,
    unknown: u32,
    started: bool,
    said: Vec<String>,
    stats: SessionStats,
}

impl ServerSession {
    /// A session for a connection whose handshake is done.
    #[must_use]
    pub fn new(config: SessionConfig) -> Self {
        Self {
            config,
            flow: Flow::default(),
            connected: None,
            streams: BTreeMap::new(),
            next_stream: 1,
            commands: 0,
            unknown: 0,
            started: false,
            said: Vec::new(),
            stats: SessionStats::default(),
        }
    }

    /// What the `connect` said, once it has.
    #[must_use]
    pub fn connection(&self) -> Option<&ConnectInfo> {
        self.connected.as_ref()
    }

    /// What was counted.
    #[must_use]
    pub fn stats(&self) -> SessionStats {
        self.stats
    }

    /// Counts `bytes` read from the peer: the acknowledgement it is owed, if
    /// one is.
    pub fn received(&mut self, bytes: usize) -> Vec<Action> {
        self.flow.received(bytes).map(|control| Action::Send(control.message())).into_iter().collect()
    }

    /// The events that end every message stream still in use: call it when the
    /// connection closes, so that a claim is released.
    pub fn finish(&mut self) -> Vec<Event> {
        let streams = std::mem::take(&mut self.streams);
        streams
            .into_iter()
            .filter_map(|(stream_id, state)| match state {
                State::Idle => None,
                State::PublishPending | State::Publishing => Some(Event::Stopped { stream_id, role: Role::Publisher }),
                State::PlayPending { .. } | State::Playing => Some(Event::Stopped { stream_id, role: Role::Reader }),
            })
            .collect()
    }

    /// Takes one message of the peer.
    pub fn on_message(&mut self, message: Message) -> Vec<Action> {
        match message.type_id {
            AUDIO | VIDEO => self.media(message),
            COMMAND_AMF0 | COMMAND_AMF3 => self.command(&message),
            DATA_AMF0 | DATA_AMF3 => self.metadata(&message),
            AGGREGATE => {
                self.stats.aggregates += 1;
                let (parts, whole) = aggregate::split(&message, self.config.max_aggregate);
                if !whole {
                    self.stats.unreadable += 1;
                }
                let mut actions = Vec::new();
                for part in parts {
                    if matches!(part.type_id, AUDIO | VIDEO | DATA_AMF0 | DATA_AMF3) {
                        actions.extend(self.on_message(part));
                    } else {
                        self.stats.media_dropped += 1;
                    }
                }
                actions
            }
            1..=6 => self.control(&message),
            _ => {
                // Shared objects, and types nobody defined.
                self.stats.ignored += 1;
                Vec::new()
            }
        }
    }

    fn control(&mut self, message: &Message) -> Vec<Action> {
        // Set Chunk Size and Abort were applied by the reader; an
        // Acknowledgement or a ping answer asks for nothing.
        let Some(control) = Control::parse(message.type_id, &message.payload) else {
            self.stats.unreadable += 1;
            return Vec::new();
        };
        self.flow.on_control(&control).map(|answer| Action::Send(answer.message())).into_iter().collect()
    }

    fn media(&mut self, message: Message) -> Vec<Action> {
        if self.streams.get(&message.stream_id) != Some(&State::Publishing) {
            self.stats.media_dropped += 1;
            return Vec::new();
        }
        let kind = if message.type_id == AUDIO { MediaKind::Audio } else { MediaKind::Video };
        vec![Action::Event(Event::Media {
            stream_id: message.stream_id,
            kind,
            timestamp: message.timestamp,
            payload: message.payload,
        })]
    }

    fn metadata(&mut self, message: &Message) -> Vec<Action> {
        if self.streams.get(&message.stream_id) != Some(&State::Publishing) {
            self.stats.media_dropped += 1;
            return Vec::new();
        }
        match data::parse(message, &self.config.amf) {
            Some((name, values)) => vec![Action::Event(Event::Metadata { stream_id: message.stream_id, name, values })],
            None => {
                self.stats.unreadable += 1;
                Vec::new()
            }
        }
    }

    fn command(&mut self, message: &Message) -> Vec<Action> {
        self.stats.commands += 1;
        if !self.started {
            self.commands += 1;
            if self.commands > self.config.max_commands {
                return vec![Action::Close(CloseReason::TooManyCommands)];
            }
        }
        let Ok(command) = Command::parse(message, &self.config.amf) else {
            self.stats.unreadable += 1;
            return Vec::new();
        };
        let transaction = command.transaction;
        let stream_id = message.stream_id;
        let request = Request::from_command(&command);
        if self.connected.is_none() && !matches!(request, Request::Connect(_) | Request::Reply) {
            return if matches!(request, Request::Publish { .. } | Request::Play { .. }) {
                vec![Action::Close(CloseReason::Protocol("publish or play before connect"))]
            } else {
                answer(transaction, reply::error(transaction, "NetConnection.Call.Failed", "Not connected."))
            };
        }
        match request {
            Request::Connect(info) => self.connect(info, transaction),
            Request::ReleaseStream(_) | Request::CheckBandwidth => answer(transaction, reply::null_result(transaction)),
            Request::FcPublish(key) => vec![Action::Send(reply::on_fc_publish(bare(&key)))],
            Request::FcUnpublish(key) => {
                let mut actions = vec![Action::Send(reply::on_fc_unpublish(bare(&key)))];
                let publishing: Vec<u32> = self
                    .streams
                    .iter()
                    .filter(|(_, state)| matches!(state, State::Publishing | State::PublishPending))
                    .map(|(id, _)| *id)
                    .collect();
                for id in publishing {
                    actions.extend(self.stop(id));
                }
                actions
            }
            Request::CreateStream => self.create_stream(transaction),
            Request::Publish { key, kind } => self.publish(stream_id, &key, kind),
            Request::Play { key, start, duration, reset } => self.play(stream_id, &key, start, duration, reset),
            Request::Play2 => vec![fail(stream_id, reply::PLAY_FAILED, "play2 is not supported.")],
            Request::Seek => vec![fail(stream_id, reply::SEEK_FAILED, "A live stream cannot be searched.")],
            Request::Pause(paused) => self.reading(stream_id, |id| {
                let code = if paused { reply::PAUSE_NOTIFY } else { reply::UNPAUSE_NOTIFY };
                vec![
                    Action::Send(reply::status(id, Level::Status, code, if paused { "Paused." } else { "Resumed." })),
                    Action::Event(Event::Pause { stream_id: id, paused }),
                ]
            }),
            Request::ReceiveAudio(on) => {
                self.reading(stream_id, |id| vec![Action::Event(Event::ReceiveAudio { stream_id: id, on })])
            }
            Request::ReceiveVideo(on) => {
                self.reading(stream_id, |id| vec![Action::Event(Event::ReceiveVideo { stream_id: id, on })])
            }
            Request::GetStreamLength => {
                answer(transaction, reply::result(transaction, oxrtc_flv::amf::AmfValue::Null, 0.0.into()))
            }
            Request::DeleteStream(id) => {
                let actions = self.stop(id);
                self.streams.remove(&id);
                actions
            }
            Request::CloseStream => self.stop(stream_id),
            Request::Reply => Vec::new(),
            Request::Other(name) => self.unknown(name, transaction),
        }
    }

    fn connect(&mut self, info: ConnectInfo, transaction: f64) -> Vec<Action> {
        if self.connected.is_some() {
            return answer(
                transaction,
                reply::error(transaction, "NetConnection.Connect.Failed", "Already connected."),
            );
        }
        // What both ends take, in the client's order; nothing to say when
        // nothing is in common.
        let four_cc: Option<Vec<String>> = info
            .four_cc_list
            .as_ref()
            .map(|list| list.iter().filter(|code| self.config.four_cc.contains(code)).cloned().collect())
            .filter(|common: &Vec<String>| !common.is_empty());
        let window = self.config.window;
        let actions = vec![
            Action::Send(self.flow.announce(window).message()),
            Action::Send(Control::SetPeerBandwidth { size: window, limit: LimitType::Dynamic }.message()),
            Action::Send(Control::UserControl(UserControl::StreamBegin(0)).message()),
            Action::SetChunkSize(self.config.chunk_size),
            Action::Send(reply::connect_result(transaction, info.object_encoding, four_cc.as_deref())),
            Action::Event(Event::Connected(info.clone())),
        ];
        self.connected = Some(info);
        actions
    }

    fn create_stream(&mut self, transaction: f64) -> Vec<Action> {
        if self.streams.len() >= self.config.max_streams {
            return answer(transaction, reply::error(transaction, "NetConnection.Call.Failed", "Too many streams."));
        }
        let id = self.next_stream;
        self.next_stream = self.next_stream.saturating_add(1);
        self.streams.insert(id, State::Idle);
        answer(transaction, reply::stream_created(transaction, id))
    }

    fn target(&self, key: &str) -> Result<Target, names::NameError> {
        names::resolve(&self.connected.as_ref().map(names::application).unwrap_or_default(), key)
    }

    fn publish(&mut self, stream_id: u32, key: &str, kind: PublishKind) -> Vec<Action> {
        self.started = true;
        if let Some(refusal) = self.claim(stream_id, true) {
            return refusal;
        }
        match self.target(key) {
            Ok(target) => {
                self.streams.insert(stream_id, State::PublishPending);
                vec![Action::Event(Event::Publish { stream_id, target, kind })]
            }
            Err(_) => vec![
                Action::Send(reply::status(stream_id, Level::Error, reply::PUBLISH_BAD_NAME, "Invalid stream name.")),
                Action::Close(CloseReason::Refused),
            ],
        }
    }

    fn play(&mut self, stream_id: u32, key: &str, start: PlayStart, duration: f64, reset: bool) -> Vec<Action> {
        self.started = true;
        if let Some(refusal) = self.claim(stream_id, false) {
            return refusal;
        }
        match self.target(key) {
            Ok(target) => {
                self.streams.insert(stream_id, State::PlayPending { reset });
                vec![Action::Event(Event::Play { stream_id, target, start, duration, reset })]
            }
            Err(_) => vec![
                Action::Send(reply::status(stream_id, Level::Error, reply::PLAY_NOT_FOUND, "Stream not found.")),
                Action::Close(CloseReason::Refused),
            ],
        }
    }

    /// The refusal of a `publish` or `play` that has no free message stream to
    /// go on, if it has none.
    fn claim(&self, stream_id: u32, publishing: bool) -> Option<Vec<Action>> {
        let code = if publishing { reply::PUBLISH_FAILED } else { reply::PLAY_FAILED };
        match self.streams.get(&stream_id) {
            None => Some(vec![fail(stream_id, code, "No such message stream."), Action::Close(CloseReason::Refused)]),
            Some(State::Idle) => None,
            Some(_) => Some(vec![fail(stream_id, code, "The message stream is in use.")]),
        }
    }

    /// `then` on a stream that is playing; nothing for any other.
    fn reading(&self, stream_id: u32, then: impl FnOnce(u32) -> Vec<Action>) -> Vec<Action> {
        if self.streams.get(&stream_id) == Some(&State::Playing) { then(stream_id) } else { Vec::new() }
    }

    fn stop(&mut self, stream_id: u32) -> Vec<Action> {
        let Some(state) = self.streams.get_mut(&stream_id) else {
            return Vec::new();
        };
        let before = std::mem::replace(state, State::Idle);
        match before {
            State::Idle => Vec::new(),
            State::PublishPending => vec![Action::Event(Event::Stopped { stream_id, role: Role::Publisher })],
            State::Publishing => vec![
                Action::Send(reply::status(stream_id, Level::Status, reply::UNPUBLISH_SUCCESS, "Stopped publishing.")),
                Action::Event(Event::Stopped { stream_id, role: Role::Publisher }),
            ],
            State::PlayPending { .. } | State::Playing => {
                vec![Action::Event(Event::Stopped { stream_id, role: Role::Reader })]
            }
        }
    }

    fn unknown(&mut self, name: String, transaction: f64) -> Vec<Action> {
        self.stats.unknown_commands += 1;
        self.unknown += 1;
        if self.unknown > self.config.max_unknown {
            return vec![Action::Close(CloseReason::TooManyCommands)];
        }
        let mut actions =
            answer(transaction, reply::error(transaction, "NetConnection.Call.Failed", "Method not found."));
        if !self.said.contains(&name) && self.said.len() < MAX_REMEMBERED {
            self.said.push(name.clone());
            actions.push(Action::Event(Event::UnknownCommand { name }));
        }
        actions
    }
}

/// The name of a key, without its query.
fn bare(key: &str) -> &str {
    key.split_once('?').map_or(key, |(name, _)| name)
}

fn fail(stream_id: u32, code: &str, description: &str) -> Action {
    Action::Send(reply::status(stream_id, Level::Error, code, description))
}

/// `message` as the answer to a command, unless the command expects none.
fn answer(transaction: f64, message: Message) -> Vec<Action> {
    if transaction == 0.0 { Vec::new() } else { vec![Action::Send(message)] }
}
