//! go2rtc's WebSocket envelope as a **client** reads and writes it:
//! `{"type": ..., "value": ...}` text frames (go2rtc's `internal/api/ws`).
//!
//! Written by the client: `webrtc/offer` with the SDP as its value (V1, the
//! form go2rtc's own `go2rtcClient` and its player use), `webrtc` with
//! `{"type": "offer", "sdp": ..., "ice_servers": [...]}` (V2, the one Home
//! Assistant's client library uses and the only one that carries ICE servers),
//! and `webrtc/candidate` with one candidate line.
//!
//! Read from the server: `webrtc/answer` (V1) or `webrtc` with
//! `{"type": "answer", "sdp": ...}` (V2), `webrtc/candidate` (a line, or an
//! empty value that ends them), and `{"type": "error", "value": "<type>:
//! <reason>"}`, go2rtc's form of a failure. Any other type is read and ignored
//! as go2rtc's client ignores it.

use oxrtc_core::{IceServer, PeerError};
use serde_json::{Value, json};

/// The largest frame read: the WebSocket client's own cap, so no text this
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
    /// `{"type": "error"}`: the reason, which is the server's text bounded
    /// and stripped of control characters.
    Error(String),
    /// Any other type.
    Ignored,
}

/// A frame that is not a message, or whose answer is no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// Not a JSON object with a string `type`.
    #[error("not a go2rtc message")]
    NotMessage,
    /// An answer message without an SDP in it.
    #[error("the answer holds no SDP")]
    EmptyAnswer,
}

/// Reads one text frame.
pub fn decode(text: &str) -> Result<Incoming, DecodeError> {
    if text.len() > MAX_MESSAGE {
        return Err(DecodeError::NotMessage);
    }
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) else { return Err(DecodeError::NotMessage) };
    let Some(kind) = object.get("type").and_then(Value::as_str) else { return Err(DecodeError::NotMessage) };
    let value = object.get("value").unwrap_or(&Value::Null);
    Ok(match kind {
        "webrtc/answer" => Incoming::Answer(non_empty(value.as_str()).ok_or(DecodeError::EmptyAnswer)?),
        "webrtc" => {
            let sdp = value
                .as_object()
                .filter(|o| o.get("type").and_then(Value::as_str) == Some("answer"))
                .and_then(|o| non_empty(o.get("sdp").and_then(Value::as_str)));
            Incoming::Answer(sdp.ok_or(DecodeError::EmptyAnswer)?)
        }
        // go2rtc's client reads a value that is no string as an empty one.
        "webrtc/candidate" => Incoming::Candidate(value.as_str().and_then(candidate_line)),
        "error" => Incoming::Error(error_text(value)),
        _ => Incoming::Ignored,
    })
}

fn non_empty(text: Option<&str>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty()).map(str::to_owned)
}

/// A candidate value as one line `candidate:...`: an `a=` before it and the
/// line's end are taken off, nothing after its first line is read, and a line
/// that is not a candidate (or is over [`MAX_CANDIDATE_BYTES`]) is the same as
/// no candidate.
fn candidate_line(value: &str) -> Option<String> {
    let line = value.trim_start().split(['\r', '\n']).next().unwrap_or_default().trim();
    let line = line.strip_prefix("a=").unwrap_or(line).trim();
    (line.starts_with("candidate:") && line.len() <= MAX_CANDIDATE_BYTES && !line.bytes().any(|b| b < b' '))
        .then(|| line.to_owned())
}

fn error_text(value: &Value) -> String {
    let text = value.as_str().unwrap_or("an error without a reason");
    text.chars().filter(|c| !c.is_control()).take(MAX_ERROR_CHARS).collect()
}

/// V1: the offer, with the SDP as the value.
pub fn offer(sdp: &str) -> String {
    json!({ "type": "webrtc/offer", "value": sdp }).to_string()
}

/// V2: the offer as an object, with the ICE servers go2rtc's server will open
/// its own peer connection with.
pub fn offer_with_servers(sdp: &str, servers: &[IceServer]) -> String {
    let servers: Vec<Value> = servers.iter().map(server_json).collect();
    json!({ "type": "webrtc", "value": { "type": "offer", "sdp": sdp, "ice_servers": servers } }).to_string()
}

fn server_json(server: &IceServer) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("urls".to_owned(), json!(server.urls));
    if let Some(username) = &server.username {
        object.insert("username".to_owned(), json!(username));
    }
    if let Some(credential) = &server.credential {
        object.insert("credential".to_owned(), json!(credential.expose()));
    }
    Value::Object(object)
}

/// One local candidate line for the server.
pub fn candidate(line: &str) -> String {
    json!({ "type": "webrtc/candidate", "value": line }).to_string()
}

/// How a go2rtc server's `error` reads as a pulled source's failure: the
/// stream it does not have and the codecs it cannot match are refusals that
/// will not change on their own ([`PeerError::Declined`], which a viewer is not
/// kept waiting for); its limits are a server that rations; anything else (its
/// camera not up yet, a producer that failed) may be gone on the next try, so
/// it is retried like a server that cannot be reached, with its own words.
pub fn error_class(reason: &str) -> PeerError {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("stream not found") || lower.contains("codecs not matched") {
        PeerError::Declined(reason.to_owned())
    } else if lower.contains("too many") || lower.contains("limit") || lower.contains("busy") {
        PeerError::Busy(reason.to_owned())
    } else {
        PeerError::Unreachable(reason.to_owned())
    }
}

#[cfg(test)]
#[path = "go2rtc_tests.rs"]
mod tests;
