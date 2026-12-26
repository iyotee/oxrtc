//! What the caller answers to a `publish` and a `play`, and what it tells a
//! message stream when its stream ends.

use crate::message::{Control, UserControl};
use crate::reply::{self, Level};

use super::server::{ServerSession, State};
use super::{Action, CloseReason, Refusal};

impl ServerSession {
    /// The caller claimed the stream: tell the publisher it may send.
    pub fn publish_started(&mut self, stream_id: u32) -> Vec<Action> {
        if self.streams.get(&stream_id) != Some(&State::PublishPending) {
            return Vec::new();
        }
        self.streams.insert(stream_id, State::Publishing);
        vec![Action::Send(reply::status(stream_id, Level::Status, reply::PUBLISH_START, "Started publishing."))]
    }

    /// The caller could not claim the stream: the publisher is told why by
    /// name, and the connection ends.
    pub fn publish_refused(&mut self, stream_id: u32, why: &Refusal) -> Vec<Action> {
        if self.streams.get(&stream_id) != Some(&State::PublishPending) {
            return Vec::new();
        }
        self.streams.insert(stream_id, State::Idle);
        let (code, text) = match why {
            Refusal::BadName | Refusal::NotFound => (reply::PUBLISH_BAD_NAME, "Invalid stream name.".to_owned()),
            Refusal::Busy => (reply::PUBLISH_BAD_NAME, "The stream is already being published.".to_owned()),
            Refusal::Unauthorized => (reply::PUBLISH_REJECTED, "Authentication failed.".to_owned()),
            Refusal::Limit => (reply::PUBLISH_FAILED, "The server is at its limit.".to_owned()),
            Refusal::Failed(text) => (reply::PUBLISH_FAILED, clean(text)),
        };
        vec![Action::Send(reply::status(stream_id, Level::Error, code, &text)), Action::Close(CloseReason::Refused)]
    }

    /// The caller found the stream: the reader is told it starts.
    pub fn play_started(&mut self, stream_id: u32) -> Vec<Action> {
        let Some(State::PlayPending { reset }) = self.streams.get(&stream_id).copied() else {
            return Vec::new();
        };
        self.streams.insert(stream_id, State::Playing);
        let mut actions = vec![Action::Send(Control::UserControl(UserControl::StreamBegin(stream_id)).message())];
        if reset {
            actions.push(Action::Send(reply::status(
                stream_id,
                Level::Status,
                reply::PLAY_RESET,
                "Playing and resetting stream.",
            )));
        }
        actions.push(Action::Send(reply::status(stream_id, Level::Status, reply::PLAY_START, "Started playing.")));
        actions.push(Action::Send(reply::sample_access(stream_id)));
        // What FMS and MediaMTX 1.21.3 add after the start; players of the
        // Flash era wait for them.
        for code in [reply::DATA_START, reply::PLAY_PUBLISH_NOTIFY] {
            actions.push(Action::Send(reply::status(stream_id, Level::Status, code, "Live.")));
        }
        actions
    }

    /// The caller found no stream to play, or may not serve it.
    pub fn play_refused(&mut self, stream_id: u32, why: &Refusal) -> Vec<Action> {
        if !matches!(self.streams.get(&stream_id), Some(State::PlayPending { .. })) {
            return Vec::new();
        }
        self.streams.insert(stream_id, State::Idle);
        let (code, text) = match why {
            Refusal::BadName | Refusal::NotFound => (reply::PLAY_NOT_FOUND, "Stream not found.".to_owned()),
            Refusal::Busy | Refusal::Limit => (reply::PLAY_FAILED, "The server is at its limit.".to_owned()),
            Refusal::Unauthorized => (reply::PLAY_FAILED, "Authentication failed.".to_owned()),
            Refusal::Failed(text) => (reply::PLAY_FAILED, clean(text)),
        };
        vec![Action::Send(reply::status(stream_id, Level::Error, code, &text)), Action::Close(CloseReason::Refused)]
    }

    /// The stream of a message stream ended on the server's side: a reader is
    /// told its stream was unpublished, a publisher that it was replaced.
    pub fn stream_ended(&mut self, stream_id: u32) -> Vec<Action> {
        match self.streams.get(&stream_id).copied() {
            Some(State::Playing) => {
                self.streams.insert(stream_id, State::Idle);
                vec![
                    Action::Send(reply::status(
                        stream_id,
                        Level::Status,
                        reply::PLAY_UNPUBLISH_NOTIFY,
                        "The stream ended.",
                    )),
                    Action::Send(Control::UserControl(UserControl::StreamEof(stream_id)).message()),
                ]
            }
            Some(State::Publishing) => {
                self.streams.insert(stream_id, State::Idle);
                vec![Action::Send(reply::status(
                    stream_id,
                    Level::Error,
                    reply::PUBLISH_REJECTED,
                    "The stream was taken over.",
                ))]
            }
            _ => Vec::new(),
        }
    }
}

/// Removes control characters and bounds the length of a description.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}
