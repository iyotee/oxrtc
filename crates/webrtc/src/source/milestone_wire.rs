//! What Milestone XProtect's WebRTC REST API says, read and written without I/O
//! (F29 WH3). Sources: go2rtc 1.9.15's `internal/webrtc/milestone.go` and
//! Milestone's own sample, `mipsdk-samples-protocol/WebRTC_JavaScript`
//! (`rest.js`, `tokenCommunication.js`): the API Gateway is `<base>/IDP/
//! connect/token` for a bearer and `<base>/REST/v1/WebRTC/...` for the session.
//!
//! - `POST /IDP/connect/token` (form: `grant_type=password`, `client_id=
//!   GrantValidatorClient`, the user and the password) answers
//!   `{"access_token", "expires_in", ...}`;
//! - `POST /REST/v1/WebRTC/Session` (JSON: the camera, the stream, the
//!   `playbackTimeNode`, the ICE servers) answers `{"sessionId", "offerSDP"}`
//!   where `offerSDP` is itself the JSON of an offer: **the server offers**;
//! - `PATCH /REST/v1/WebRTC/Session/<id>` with `{"answerSDP": <JSON of the
//!   answer>}` gives it the answer, and with `{"token": ...}` a fresh token
//!   (a session ends with its token);
//! - `GET` and `POST /REST/v1/WebRTC/IceCandidates/<id>` trickle candidates
//!   both ways, each a JSON string of an `RTCIceCandidateInit`.
//!
//! No message here repeats a body, a token or an SDP: they carry credentials.

use std::time::Duration;

use oxrtc_core::{IceServer, MAX_CANDIDATES_PER_MESSAGE, MAX_SDP_BYTES, PeerError, Secret};
use serde_json::{Map, Value, json};

/// The longest token reply read, in bytes.
pub const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// The longest session reply read, in bytes (an offer in JSON in JSON).
pub const MAX_SESSION_BYTES: usize = 128 * 1024;
/// The longest access token taken, in bytes.
pub const MAX_ACCESS_TOKEN_BYTES: usize = 8 * 1024;
/// The longest session id taken, in bytes.
pub const MAX_SESSION_ID_BYTES: usize = 128;
/// The longest candidate line taken, in bytes.
pub const MAX_CANDIDATE_BYTES: usize = 1024;
/// A token's life when its reply says none (XProtect's default is an hour).
pub const DEFAULT_TOKEN_LIFE: Duration = Duration::from_secs(3600);
/// The shortest and longest life of a token that is believed.
pub const TOKEN_LIFE: (Duration, Duration) = (Duration::from_secs(10), Duration::from_secs(24 * 3600));

/// The `client_id` of the password grant, as go2rtc writes it.
pub const CLIENT_ID: &str = "GrantValidatorClient";
/// The login.
pub const TOKEN_PATH: &str = "/IDP/connect/token";
/// The session collection; a session is `<this>/<id>`.
pub const SESSION_PATH: &str = "/REST/v1/WebRTC/Session";
/// The candidate exchange of a session: `<this>/<id>`.
pub const CANDIDATES_PATH: &str = "/REST/v1/WebRTC/IceCandidates";

fn protocol(what: &str) -> PeerError {
    PeerError::Protocol(format!("XProtect's {what}"))
}

/// A bearer token and how long it is good for.
#[derive(Clone)]
pub struct Token {
    /// The bearer.
    pub access: Secret,
    /// What the reply said it lives for, bounded by [`TOKEN_LIFE`].
    pub life: Duration,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token").field("life", &self.life).finish_non_exhaustive()
    }
}

/// The form of the password grant.
pub fn token_form<'a>(username: &'a str, password: &'a str) -> [(&'a str, &'a str); 4] {
    [("client_id", CLIENT_ID), ("grant_type", "password"), ("username", username), ("password", password)]
}

/// The token of the identity provider's reply.
pub fn parse_token(body: &[u8]) -> Result<Token, PeerError> {
    if body.len() > MAX_TOKEN_BYTES {
        return Err(protocol("token reply is larger than the bound"));
    }
    let value: Value = serde_json::from_slice(body).map_err(|_| protocol("token reply is not JSON"))?;
    let access = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty() && t.len() <= MAX_ACCESS_TOKEN_BYTES && t.bytes().all(|b| matches!(b, 0x21..=0x7E)))
        .ok_or_else(|| protocol("token reply holds no usable access_token"))?;
    let life = value
        .get("expires_in")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite())
        .map_or(DEFAULT_TOKEN_LIFE, |s| Duration::from_secs_f64(s.max(0.0).min(TOKEN_LIFE.1.as_secs_f64())))
        .clamp(TOKEN_LIFE.0, TOKEN_LIFE.1);
    Ok(Token { access: Secret::new(access), life })
}

/// A recorded time to play from, instead of the live picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Playback {
    /// ISO 8601, as written by the operator.
    pub time: String,
    /// Skip the gaps between recorded sequences.
    pub skip_gaps: bool,
    /// The speed, `0 < speed <= 32`; XProtect's default is 1.
    pub speed: Option<f64>,
}

/// What the session is asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRequest {
    /// The camera.
    pub camera_id: String,
    /// The stream of the camera, when it has several.
    pub stream_id: Option<String>,
    /// Playback; `None` is live.
    pub playback: Option<Playback>,
    /// Whether the audio comes too (XProtect's default is yes).
    pub include_audio: bool,
}

impl SessionRequest {
    /// The JSON body of `POST /Session`: go2rtc's field names (`cameraId`,
    /// `streamId`, `playbackTimeNode`, an empty one for live) and the ones of
    /// Milestone's current sample (`deviceId`, `includeAudio`, `iceServers`,
    /// `resolution`), which the gateway ignores when it does not know them.
    pub fn body(&self, ice_servers: &[IceServer]) -> Value {
        let mut body = Map::new();
        body.insert("cameraId".into(), json!(self.camera_id));
        body.insert("deviceId".into(), json!(self.camera_id));
        body.insert("resolution".into(), json!("notInUse"));
        if let Some(stream) = &self.stream_id {
            body.insert("streamId".into(), json!(stream));
        }
        body.insert("includeAudio".into(), json!(self.include_audio));
        let mut node = Map::new();
        if let Some(play) = &self.playback {
            node.insert("playbackTime".into(), json!(play.time));
            node.insert("skipGaps".into(), json!(play.skip_gaps));
            if let Some(speed) = play.speed {
                node.insert("speed".into(), json!(speed));
            }
        }
        body.insert("playbackTimeNode".into(), Value::Object(node));
        let servers: Vec<Value> = ice_servers
            .iter()
            .flat_map(|s| {
                s.urls.iter().map(|url| {
                    let mut entry = Map::new();
                    entry.insert("url".into(), json!(url));
                    if let Some(user) = &s.username {
                        entry.insert("username".into(), json!(user));
                    }
                    if let Some(secret) = &s.credential {
                        entry.insert("credential".into(), json!(secret.expose()));
                    }
                    Value::Object(entry)
                })
            })
            .collect();
        body.insert("iceServers".into(), Value::Array(servers));
        Value::Object(body)
    }
}

/// The session the gateway opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// Its id, safe to put in a path.
    pub id: String,
    /// The server's offer.
    pub offer: String,
}

fn sdp_of(value: &Value, kind: &str) -> Result<String, PeerError> {
    let object = match value {
        Value::String(text) if text.starts_with("v=0") => return bounded(text.clone()),
        Value::String(text) => serde_json::from_str::<Value>(text).map_err(|_| protocol("offer is not JSON"))?,
        other => other.clone(),
    };
    if object.get("type").and_then(Value::as_str).is_some_and(|t| !t.eq_ignore_ascii_case(kind)) {
        return Err(protocol("offer is not an offer"));
    }
    bounded(object.get("sdp").and_then(Value::as_str).ok_or_else(|| protocol("offer holds no sdp"))?.to_owned())
}

fn bounded(sdp: String) -> Result<String, PeerError> {
    if sdp.len() > MAX_SDP_BYTES || !sdp.starts_with("v=0") {
        return Err(protocol("offer is not an SDP the engine takes"));
    }
    Ok(sdp)
}

/// The id and the offer of the reply to `POST /Session`.
pub fn parse_session(body: &[u8]) -> Result<Opened, PeerError> {
    if body.len() > MAX_SESSION_BYTES {
        return Err(protocol("session reply is larger than the bound"));
    }
    let value: Value = serde_json::from_slice(body).map_err(|_| protocol("session reply is not JSON"))?;
    let id = value
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| {
            !id.is_empty()
                && id.len() <= MAX_SESSION_ID_BYTES
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'{' | b'}'))
        })
        .ok_or_else(|| protocol("session reply holds no usable sessionId"))?;
    let offer = sdp_of(value.get("offerSDP").ok_or_else(|| protocol("session reply holds no offerSDP"))?, "offer")?;
    Ok(Opened { id: id.to_owned(), offer })
}

/// The body of the `PATCH` that gives the session its answer.
pub fn answer_patch(sdp: &str) -> Value {
    json!({ "answerSDP": json!({ "type": "answer", "sdp": sdp }).to_string() })
}

/// The body of the `PATCH` that gives the session a fresh token.
pub fn token_patch(token: &Secret) -> Value {
    json!({ "token": token.expose() })
}

/// The body of the `POST` of one local candidate: a JSON string of the
/// candidate, as a browser's `RTCIceCandidate` serializes.
pub fn candidate_post(line: &str, mid: &str) -> Value {
    json!({ "candidates": [json!({ "candidate": line, "sdpMid": mid, "sdpMLineIndex": 0 }).to_string()] })
}

/// The candidate lines of the reply to `GET /IceCandidates/<id>`: at most
/// [`MAX_CANDIDATES_PER_MESSAGE`], each within [`MAX_CANDIDATE_BYTES`], none
/// with a line break, `a=` and the empty end-of-candidates marker dropped.
pub fn parse_candidates(body: &[u8]) -> Vec<String> {
    let Ok(value) = serde_json::from_slice::<Value>(body) else { return Vec::new() };
    let Some(list) = value.get("candidates").and_then(Value::as_array) else { return Vec::new() };
    list.iter()
        .filter_map(|item| {
            let object = match item {
                Value::String(text) => serde_json::from_str::<Value>(text).ok()?,
                other => other.clone(),
            };
            let line = object.get("candidate").and_then(Value::as_str)?;
            let line = line.strip_prefix("a=").unwrap_or(line).trim();
            (line.starts_with("candidate:") && line.len() <= MAX_CANDIDATE_BYTES && !line.contains(['\r', '\n']))
                .then(|| line.to_owned())
        })
        .take(MAX_CANDIDATES_PER_MESSAGE)
        .collect()
}

/// The `a=mid:` of the first media section of an SDP, `0` when it has none.
pub fn first_mid(sdp: &str) -> &str {
    let mut in_first = false;
    for line in sdp.lines() {
        if line.starts_with("m=") {
            if in_first {
                break;
            }
            in_first = true;
        } else if in_first && let Some(mid) = line.strip_prefix("a=mid:") {
            return mid.trim();
        }
    }
    "0"
}

/// Whether `text` is an ISO 8601 date and time with a zone: `2020-07-10T15:00:
/// 00Z`, with optional fractional seconds, or `+02:00` for the zone.
pub fn is_iso_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |from: usize, n: usize| bytes.get(from..from + n).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    let at = |i: usize, c: u8| bytes.get(i) == Some(&c);
    if !(digits(0, 4)
        && at(4, b'-')
        && digits(5, 2)
        && at(7, b'-')
        && digits(8, 2)
        && matches!(bytes.get(10), Some(b'T' | b't')))
    {
        return false;
    }
    if !(digits(11, 2) && at(13, b':') && digits(14, 2) && at(16, b':') && digits(17, 2)) {
        return false;
    }
    let mut i = 19;
    if at(i, b'.') {
        let frac = bytes.get(i + 1..).unwrap_or_default().iter().take_while(|b| b.is_ascii_digit()).count();
        if !(1..=9).contains(&frac) {
            return false;
        }
        i += 1 + frac;
    }
    match bytes.get(i) {
        Some(b'Z' | b'z') => i + 1 == bytes.len(),
        Some(b'+' | b'-') => digits(i + 1, 2) && at(i + 3, b':') && digits(i + 4, 2) && i + 6 == bytes.len(),
        _ => false,
    }
}

#[cfg(test)]
#[path = "milestone_wire_tests.rs"]
mod tests;
