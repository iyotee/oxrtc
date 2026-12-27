//! Amazon Kinesis Video Streams' WebRTC signalling envelope as a **viewer**
//! reads and writes it (F29 WS3), from the service's developer guide and the
//! way go2rtc's `kinesisClient` speaks it.
//!
//! Every frame is a JSON text object. Written by the viewer:
//! `{"action": "SDP_OFFER", "recipientClientId": <id>, "messagePayload":
//! <base64 of {"type": "offer", "sdp": ...}>}` and, once the offer is out,
//! `{"action": "ICE_CANDIDATE", ..., "messagePayload": <base64 of the
//! candidate as a browser's `RTCIceCandidateInit`>}`.
//!
//! Read from the master: `{"messageType": "SDP_ANSWER", "messagePayload":
//! <base64 of {"type": "answer", "sdp": ...}>}` and `ICE_CANDIDATE` (the
//! payload is the candidate's JSON, an empty `candidate` ends them). A
//! `STATUS_RESPONSE` whose code is not 200 is kept as a remark ([`Incoming::Note`]):
//! go2rtc never reads it, and only the wait for an answer that never comes
//! can say what the service wrote. Every other `messageType` (`GO_AWAY`,
//! `RECONNECT_ICE_SERVER`, a new one) is ignored, and a frame the service cut
//! short, or whose payload is not what it names, is skipped as go2rtc's
//! client skips Amazon's truncated messages.

use std::sync::OnceLock;

use base64::Engine;
use base64::alphabet::STANDARD as ALPHABET;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use oxrtc_core::{IceServer, PeerError};
use serde_json::{Map, Value, json};

use super::{DecodeError, Envelope, Incoming, MAX_MESSAGE, bounded_text, candidate_line, non_empty};
use crate::source::whep_wire::first_mid_and_ufrag;

/// Standard base64, as Amazon writes it, read with or without its padding.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &ALPHABET,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// The viewer's side of the envelope, for the client id its URL signs.
pub struct Kinesis {
    client_id: String,
    /// The first media section's `mid` and ICE user fragment, found in the
    /// offer, which the candidates are named by.
    section: OnceLock<(String, String)>,
}

impl Kinesis {
    /// The envelope of the viewer `client_id`.
    pub fn new(client_id: impl Into<String>) -> Self {
        Self { client_id: client_id.into(), section: OnceLock::new() }
    }

    fn frame(&self, action: &str, payload: &Value) -> String {
        json!({
            "action": action,
            "recipientClientId": self.client_id,
            "messagePayload": BASE64.encode(payload.to_string()),
        })
        .to_string()
    }
}

impl Envelope for Kinesis {
    /// The offer; Kinesis' ICE servers come from the service, never in a message.
    fn offer(&self, sdp: &str, _servers: &[IceServer]) -> String {
        if let Some(section) = first_mid_and_ufrag(sdp) {
            let _ = self.section.set(section);
        }
        self.frame("SDP_OFFER", &json!({ "type": "offer", "sdp": sdp }))
    }

    /// The candidate as a browser's `RTCIceCandidateInit` (a master that is a
    /// browser builds an `RTCIceCandidate` from it and needs a `sdpMid` or an
    /// index), named by the offer's first section.
    fn candidate(&self, line: &str) -> String {
        let mut init = Map::new();
        init.insert("candidate".to_owned(), json!(line));
        init.insert("sdpMid".to_owned(), json!(self.section.get().map_or("0", |(mid, _)| mid.as_str())));
        init.insert("sdpMLineIndex".to_owned(), json!(0));
        if let Some((_, ufrag)) = self.section.get() {
            init.insert("usernameFragment".to_owned(), json!(ufrag));
        }
        self.frame("ICE_CANDIDATE", &Value::Object(init))
    }

    fn decode(&self, text: &str) -> Result<Incoming, DecodeError> {
        decode(text)
    }

    /// Kinesis writes no `error` message: a refusal is a status remark.
    fn error_class(&self, reason: &str) -> PeerError {
        PeerError::Declined(reason.to_owned())
    }
}

/// The JSON object a base64 `messagePayload` holds, if it holds one.
fn payload_of(object: &Map<String, Value>) -> Option<Map<String, Value>> {
    let text = object.get("messagePayload")?.as_str()?;
    let bytes = BASE64.decode(text).ok()?;
    match serde_json::from_slice::<Value>(&bytes).ok()? {
        Value::Object(payload) => Some(payload),
        _ => None,
    }
}

/// Reads one text frame.
pub fn decode(text: &str) -> Result<Incoming, DecodeError> {
    if text.len() > MAX_MESSAGE {
        return Err(DecodeError::NotMessage);
    }
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) else { return Err(DecodeError::NotMessage) };
    let Some(kind) = object.get("messageType").and_then(Value::as_str) else { return Err(DecodeError::NotMessage) };
    Ok(match kind {
        "SDP_ANSWER" => {
            let payload = payload_of(&object).ok_or(DecodeError::NotMessage)?;
            if payload.get("type").and_then(Value::as_str).is_some_and(|kind| kind != "answer") {
                return Err(DecodeError::NotMessage);
            }
            Incoming::Answer(non_empty(payload.get("sdp").and_then(Value::as_str)).ok_or(DecodeError::EmptyAnswer)?)
        }
        "ICE_CANDIDATE" => {
            let payload = payload_of(&object).ok_or(DecodeError::NotMessage)?;
            Incoming::Candidate(payload.get("candidate").and_then(Value::as_str).and_then(candidate_line))
        }
        "STATUS_RESPONSE" => status_note(object.get("statusResponse")),
        _ => Incoming::Ignored,
    })
}

/// A `STATUS_RESPONSE` that says something went wrong, in the service's words.
fn status_note(status: Option<&Value>) -> Incoming {
    let Some(Value::Object(status)) = status else { return Incoming::Ignored };
    let code = match status.get("statusCode") {
        Some(Value::String(code)) => code.trim().parse::<u32>().ok(),
        Some(Value::Number(code)) => code.as_u64().and_then(|code| u32::try_from(code).ok()),
        _ => None,
    };
    let Some(code) = code.filter(|code| *code != 200) else { return Incoming::Ignored };
    let word = |key: &str| status.get(key).and_then(Value::as_str).map(bounded_text).filter(|w| !w.is_empty());
    let mut note = format!("status {code}");
    for text in [word("errorType"), word("description")].into_iter().flatten() {
        note.push_str(": ");
        note.push_str(&text);
    }
    Incoming::Note(bounded_text(&note))
}

#[cfg(test)]
#[path = "kinesis_tests.rs"]
mod tests;
