//! What Home Assistant 2026.11.3 says in the WebRTC exchange of a camera
//! (`components/camera/webrtc.py`), read defensively: the client configuration
//! `camera/webrtc/get_client_config` answers, and the events a
//! `camera/webrtc/offer` subscription delivers (`session`, `answer`,
//! `candidate`, `error`). Pure functions over `serde_json` values, no I/O: the
//! fuzz target `hass_ws_message` runs them over any frame.
//!
//! Every string kept is bounded and free of control characters: what Home
//! Assistant says is shown to an operator and handed to the SDP parser, and is
//! never trusted. A shape this module does not know is dropped, not an error:
//! Home Assistant adds fields between releases.

use oxrtc_core::{IceServer, MAX_SDP_BYTES, Secret};
use serde_json::{Value, json};

use crate::error::{HassError, tidy};

/// ICE servers kept from one client configuration.
pub const MAX_ICE_SERVERS: usize = 8;
/// URLs kept for one ICE server.
pub const MAX_ICE_URLS: usize = 8;
/// The longest URL, user name, credential or data channel label kept.
pub const MAX_FIELD_BYTES: usize = 512;
/// The longest candidate line kept.
pub const MAX_CANDIDATE_BYTES: usize = 512;
/// The longest session id kept.
pub const MAX_SESSION_ID_BYTES: usize = 128;

/// What `camera/webrtc/get_client_config` answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientConfig {
    /// The ICE servers Home Assistant hands its browsers (STUN, and a TURN
    /// server when the operator configured one).
    pub ice_servers: Vec<IceServer>,
    /// The label of the data channel the camera needs opened (Nest, Ring).
    pub data_channel: Option<String>,
}

/// One event of a `camera/webrtc/offer` subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The session's id, which the candidates sent to Home Assistant name.
    Session(String),
    /// The camera's SDP answer.
    Answer(String),
    /// One candidate line of the camera's side (no leading `a=`).
    Candidate(String),
    /// The camera has no more candidates (an empty one).
    EndOfCandidates,
    /// Home Assistant's own error for the session.
    Error {
        /// Its code (`webrtc_offer_failed`).
        code: String,
        /// Its message, tidied.
        message: String,
    },
    /// An event type this client does not use.
    Ignored,
}

fn text(value: Option<&Value>, max: usize) -> Option<String> {
    let s = value?.as_str()?;
    (s.len() <= max && !s.chars().any(char::is_control)).then(|| s.to_owned())
}

fn ice_url(url: &str) -> bool {
    ["stun:", "stuns:", "turn:", "turns:"].iter().any(|scheme| {
        url.get(..scheme.len()).is_some_and(|head| head.eq_ignore_ascii_case(scheme)) && url.len() > scheme.len()
    })
}

/// Reads the `result` of `camera/webrtc/get_client_config`:
/// `{configuration: {iceServers: [{urls, username?, credential?}]}, dataChannel?}`.
/// A server whose URLs are not `stun:`, `stuns:`, `turn:` or `turns:` is
/// dropped, so a hostile answer cannot make this server dial anything else.
pub fn parse_client_config(result: &Value) -> ClientConfig {
    let servers = result.pointer("/configuration/iceServers").and_then(Value::as_array);
    let ice_servers = servers
        .into_iter()
        .flatten()
        .filter_map(|server| {
            let urls: Vec<String> = match server.get("urls") {
                Some(Value::String(one)) => vec![one.clone()],
                Some(Value::Array(many)) => many.iter().filter_map(|u| text(Some(u), MAX_FIELD_BYTES)).collect(),
                _ => return None,
            };
            let urls: Vec<String> = urls.into_iter().filter(|u| ice_url(u)).take(MAX_ICE_URLS).collect();
            if urls.is_empty() {
                return None;
            }
            let mut kept = IceServer::new(urls);
            if let (Some(user), Some(credential)) =
                (text(server.get("username"), MAX_FIELD_BYTES), text(server.get("credential"), MAX_FIELD_BYTES))
            {
                kept = kept.with_credential(user, Secret::new(credential));
            }
            Some(kept)
        })
        .take(MAX_ICE_SERVERS)
        .collect();
    let data_channel = text(result.get("dataChannel"), MAX_FIELD_BYTES).filter(|label| !label.is_empty());
    ClientConfig { ice_servers, data_channel }
}

/// Reads one event of the offer's subscription. An answer larger than
/// [`MAX_SDP_BYTES`] is a protocol error; a candidate larger than
/// [`MAX_CANDIDATE_BYTES`] or with a control character is dropped.
pub fn parse_event(event: &Value) -> Result<Event, HassError> {
    let kind = event.get("type").and_then(Value::as_str).unwrap_or_default();
    Ok(match kind {
        "session" => text(event.get("session_id"), MAX_SESSION_ID_BYTES)
            .filter(|id| !id.is_empty())
            .map_or(Event::Ignored, Event::Session),
        "answer" => {
            let sdp = event.get("answer").and_then(Value::as_str).unwrap_or_default();
            if sdp.len() > MAX_SDP_BYTES {
                return Err(HassError::Protocol(format!("the answer is larger than {MAX_SDP_BYTES} bytes")));
            }
            if sdp.is_empty() { Event::Ignored } else { Event::Answer(sdp.to_owned()) }
        }
        "candidate" => {
            // Home Assistant sends the browser's `RTCIceCandidateInit` object; a bare string is read too.
            let field = event.get("candidate");
            let line = match field {
                Some(Value::Object(init)) => init.get("candidate"),
                other => other,
            };
            match line.and_then(Value::as_str) {
                Some("") => Event::EndOfCandidates,
                Some(line) if line.len() <= MAX_CANDIDATE_BYTES && !line.chars().any(char::is_control) => {
                    Event::Candidate(line.strip_prefix("a=").unwrap_or(line).to_owned())
                }
                _ => Event::Ignored,
            }
        }
        "error" => Event::Error {
            code: tidy(event.get("code").and_then(Value::as_str).unwrap_or("error")),
            message: tidy(event.get("message").and_then(Value::as_str).unwrap_or_default()),
        },
        _ => Event::Ignored,
    })
}

/// The mid of the offer's first media line, which the bundle's candidates
/// belong to; `"0"` (the browser's own first mid) when the offer names none.
pub fn bundle_mid(offer: &str) -> &str {
    offer
        .lines()
        .find_map(|line| line.trim_end().strip_prefix("a=mid:"))
        .filter(|mid| !mid.is_empty() && mid.len() <= MAX_SESSION_ID_BYTES)
        .unwrap_or("0")
}

/// The fields of `camera/webrtc/candidate`: `line` is a candidate of this side
/// (`candidate:...`), or `None` for the end of them (an empty candidate).
/// Every candidate is sent for the first media line of the bundle, named by
/// `mid` ([`bundle_mid`] of the offer): a peer that checks `sdpMid` refuses a
/// mid its offer does not have.
pub fn candidate_fields(entity_id: &str, session_id: &str, mid: &str, line: Option<&str>) -> Value {
    json!({
        "entity_id": entity_id,
        "session_id": session_id,
        "candidate": { "candidate": line.unwrap_or_default(), "sdpMid": mid, "sdpMLineIndex": 0 },
    })
}

#[cfg(test)]
#[path = "webrtc_wire_tests.rs"]
mod tests;
