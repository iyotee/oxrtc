//! Home Assistant's WebSocket framing, as `components/websocket_api` of
//! 2026.11.3 speaks it (read in its source, never copied from go2rtc):
//!
//! ```text
//! server -> {"type":"auth_required","ha_version":"2026.11.3"}
//! client -> {"type":"auth","access_token":"..."}
//! server -> {"type":"auth_ok","ha_version":"..."}  |  {"type":"auth_invalid","message":"..."}
//! client -> {"id":N,"type":"camera/capabilities","entity_id":"camera.x"}      ids rise from 1
//! server -> {"id":N,"type":"result","success":true,"result":{...}}
//!           {"id":N,"type":"result","success":false,"error":{"code":"not_found","message":"..."}}
//!           {"id":N,"type":"event","event":{...}}                   (a subscription's events)
//! either -> {"id":N,"type":"ping"}  answered  {"id":N,"type":"pong"}
//! ```
//!
//! A server that was told `supported_features: coalesce_messages` sends a JSON
//! array of such messages; this client never asks for it and still reads one
//! (at most [`MAX_BATCH`] objects).

use oxrtc_core::Secret;
use serde_json::{Map, Value};

use crate::error::{HassError, tidy};

/// Most messages read out of one JSON array.
pub const MAX_BATCH: usize = 4096;

/// One message of Home Assistant's.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// `auth_required`: the server wants the token.
    AuthRequired,
    /// `auth_ok`, with the server's version.
    AuthOk {
        /// `ha_version`, when it says.
        version: Option<String>,
    },
    /// `auth_invalid`, with its reason (cut and stripped).
    AuthInvalid {
        /// The server's words.
        message: String,
    },
    /// An answer to command `id`.
    Result {
        /// The command's id.
        id: u64,
        /// What it came to.
        outcome: Result<Value, CommandError>,
    },
    /// An event of subscription `id`.
    Event {
        /// The subscription's id.
        id: u64,
        /// The event.
        event: Value,
    },
    /// The answer to our ping.
    Pong {
        /// The ping's id.
        id: u64,
    },
    /// The server's own ping: answered with a pong of the same id.
    Ping {
        /// Its id.
        id: u64,
    },
}

/// A failed command, as Home Assistant reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError {
    /// `not_found`, `unknown_command`, `home_assistant_error`...
    pub code: String,
    /// Its message, tidied.
    pub message: String,
}

impl From<CommandError> for HassError {
    fn from(e: CommandError) -> Self {
        match e.code.as_str() {
            "not_found" => Self::NotFound(e.message),
            code => Self::Command { code: tidy(code), message: e.message },
        }
    }
}

fn proto(why: &str) -> HassError {
    HassError::Protocol(why.to_owned())
}

/// Reads one WebSocket text message into its frames (one, or a batch). Any
/// text is parsed or refused; nothing here panics, and `serde_json`'s
/// recursion limit (128) bounds the depth.
pub fn parse_frames(text: &str) -> Result<Vec<Frame>, HassError> {
    let value: Value = serde_json::from_str(text).map_err(|_| proto("a message is not valid JSON"))?;
    match value {
        Value::Array(items) => {
            if items.len() > MAX_BATCH {
                return Err(proto("a batch holds too many messages"));
            }
            items.into_iter().map(frame).collect()
        }
        other => Ok(vec![frame(other)?]),
    }
}

fn id_of(object: &Map<String, Value>) -> Result<u64, HassError> {
    object.get("id").and_then(Value::as_u64).ok_or_else(|| proto("a message has no numeric id"))
}

fn frame(value: Value) -> Result<Frame, HassError> {
    let Value::Object(mut object) = value else { return Err(proto("a message is not an object")) };
    let kind = object.get("type").and_then(Value::as_str).ok_or_else(|| proto("a message has no type"))?.to_owned();
    match kind.as_str() {
        "auth_required" => Ok(Frame::AuthRequired),
        "auth_ok" => Ok(Frame::AuthOk { version: object.get("ha_version").and_then(Value::as_str).map(tidy) }),
        "auth_invalid" => {
            Ok(Frame::AuthInvalid { message: tidy(object.get("message").and_then(Value::as_str).unwrap_or_default()) })
        }
        "pong" => Ok(Frame::Pong { id: id_of(&object)? }),
        "ping" => Ok(Frame::Ping { id: id_of(&object)? }),
        "event" => {
            let id = id_of(&object)?;
            Ok(Frame::Event { id, event: object.remove("event").unwrap_or(Value::Null) })
        }
        "result" => {
            let id = id_of(&object)?;
            let success =
                object.get("success").and_then(Value::as_bool).ok_or_else(|| proto("a result has no success"))?;
            let outcome = if success {
                Ok(object.remove("result").unwrap_or(Value::Null))
            } else {
                let error = object.get("error");
                let text =
                    |key: &str| error.and_then(|e| e.get(key)).and_then(Value::as_str).map(tidy).unwrap_or_default();
                Err(CommandError { code: text("code"), message: text("message") })
            };
            Ok(Frame::Result { id, outcome })
        }
        other => Err(HassError::Protocol(format!("an unknown message type ({})", tidy(other)))),
    }
}

/// `{"type":"auth","access_token":"..."}`.
pub fn auth_message(token: &Secret) -> String {
    let mut object = Map::new();
    object.insert("type".to_owned(), Value::from("auth"));
    object.insert("access_token".to_owned(), Value::from(token.expose()));
    Value::Object(object).to_string()
}

/// A command: `{"id":N,"type":kind, ...fields}`. `fields` must be an object (or null).
pub fn command(id: u64, kind: &str, fields: Value) -> String {
    let mut object = match fields {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    object.insert("id".to_owned(), Value::from(id));
    object.insert("type".to_owned(), Value::from(kind));
    Value::Object(object).to_string()
}

/// `{"id":N,"type":"pong"}`.
pub fn pong(id: u64) -> String {
    command(id, "pong", Value::Null)
}

#[cfg(test)]
#[path = "conn_tests.rs"]
mod tests;
