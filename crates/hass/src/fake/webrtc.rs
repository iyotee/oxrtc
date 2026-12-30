//! The WebRTC half of the stand-in: `camera/webrtc/get_client_config`,
//! `camera/webrtc/offer` (a subscription: a null result, then the session, the
//! answer and the camera's candidates as events), `camera/webrtc/candidate`
//! and the end of the subscription, as `components/camera/webrtc.py` of Home
//! Assistant 2026.11.3 has them.
//!
//! The answer is a script ([`FakeAnswer`]): a canned SDP (for a test peer that
//! needs no network), the answer of a provider's WHEP address (what Home
//! Assistant's go2rtc integration does, so a real peer can be proven against
//! this stand-in), an error, or silence.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::session::{Socket, error, ok, send};
use super::{FakeCamera, State};

/// What the stand-in answers an offer with.
#[derive(Debug, Clone)]
pub enum FakeAnswer {
    /// This SDP, whatever the offer was.
    Sdp(String),
    /// The answer of `POST <url>/api/webrtc?src=<stream>` with the offer as `application/sdp`.
    Provider {
        /// `http://127.0.0.1:port`: the provider's own address.
        url: String,
        /// The stream of the provider the camera stands for.
        stream: String,
        /// The `Authorization` header value the provider asks for, if any.
        authorization: Option<String>,
    },
    /// An `error` event with this code and message.
    Error {
        /// `webrtc_offer_failed`.
        code: String,
        /// What Home Assistant says.
        message: String,
    },
    /// The session id and nothing else: an answer that never comes.
    Silent,
}

/// The WebRTC side of a stand-in.
#[derive(Debug, Clone)]
pub struct FakeWebrtc {
    /// `iceServers` of `get_client_config`.
    pub ice_servers: Vec<Value>,
    /// The `dataChannel` of `get_client_config`: the camera needs one (Nest, Ring).
    pub data_channel: Option<String>,
    /// The answer to an offer.
    pub answer: FakeAnswer,
    /// Candidate lines (no leading `a=`) of the camera, sent after the answer; an empty one ends them.
    pub candidates: Vec<String>,
}

impl Default for FakeWebrtc {
    fn default() -> Self {
        Self {
            ice_servers: vec![json!({"urls": ["stun:stun.example.net:3478"]})],
            data_channel: None,
            answer: FakeAnswer::Sdp("v=0\r\ns=fake answer\r\n".to_owned()),
            candidates: Vec::new(),
        }
    }
}

/// What the stand-in saw of the WebRTC exchange.
#[derive(Default)]
pub(crate) struct Seen {
    /// The SDP of each offer, in order.
    pub offers: std::sync::Mutex<Vec<String>>,
    /// `(session_id, candidate line)` of each `camera/webrtc/candidate`; an empty line ends them.
    pub candidates: std::sync::Mutex<Vec<(String, String)>>,
    /// The `sdpMid` of each of them.
    pub candidate_mids: std::sync::Mutex<Vec<String>>,
    /// Offer subscriptions open now.
    pub sessions: std::sync::atomic::AtomicUsize,
    /// Offer subscriptions ever opened.
    pub opened: std::sync::atomic::AtomicUsize,
}

fn camera<'a>(state: &'a State, command: &Value) -> Option<&'a FakeCamera> {
    let entity = command["entity_id"].as_str().unwrap_or_default();
    state.config.cameras.iter().find(|c| c.entity_id == entity)
}

/// POSTs `offer` to a provider and returns its answer: a tiny HTTP/1.1 client
/// for the proofs (`Connection: close`, the body read to the end).
async fn forward(url: &str, stream: &str, authorization: Option<&str>, offer: &str) -> Result<String, String> {
    let host = url.strip_prefix("http://").ok_or("a provider is reached over plain http")?.trim_end_matches('/');
    let auth = authorization.map_or_else(String::new, |value| format!("Authorization: {value}\r\n"));
    let request = format!(
        "POST /api/webrtc?src={stream} HTTP/1.1\r\nHost: {host}\r\n{auth}Content-Type: application/sdp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{offer}",
        offer.len()
    );
    let work = async {
        let mut tcp = TcpStream::connect(host).await.map_err(|e| e.to_string())?;
        tcp.write_all(request.as_bytes()).await.map_err(|e| e.to_string())?;
        let mut answer = Vec::new();
        tcp.take(1 << 20).read_to_end(&mut answer).await.map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&answer).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").ok_or("no HTTP answer")?;
        let status = head.split_whitespace().nth(1).unwrap_or_default();
        if status.starts_with('2') { Ok(body.to_owned()) } else { Err(format!("the provider answered {status}")) }
    };
    tokio::time::timeout(Duration::from_secs(10), work).await.map_err(|_| "the provider did not answer".to_owned())?
}

fn event(id: u64, body: &Value) -> Value {
    json!({"id": id, "type": "event", "event": body})
}

/// Answers a command of the WebRTC family. `None`: not one of them.
/// `open` holds this connection's offer subscriptions.
pub(super) async fn handle(socket: &mut Socket, state: &State, open: &mut Vec<u64>, command: &Value) -> Option<bool> {
    let id = command["id"].as_u64().unwrap_or(0);
    let config = &state.config.webrtc;
    let seen = &state.seen;
    Some(match command["type"].as_str().unwrap_or_default() {
        "camera/webrtc/get_client_config" => {
            if camera(state, command).is_none() {
                return Some(send(socket, &error(id, "home_assistant_error", "Camera not found")).await);
            }
            let mut result = json!({"configuration": {"iceServers": config.ice_servers}});
            if let Some(label) = &config.data_channel {
                result["dataChannel"] = Value::from(label.as_str());
            }
            send(socket, &ok(id, result)).await
        }
        "camera/webrtc/offer" => {
            let Some(cam) = camera(state, command) else {
                return Some(send(socket, &error(id, "home_assistant_error", "Camera not found")).await);
            };
            if !cam.stream_types.iter().any(|t| t == "web_rtc") {
                let message = "Camera does not support WebRTC";
                return Some(send(socket, &error(id, "home_assistant_error", message)).await);
            }
            let offer = command["offer"].as_str().unwrap_or_default().to_owned();
            if let Ok(mut offers) = seen.offers.lock() {
                offers.push(offer.clone());
            }
            let n = seen.opened.fetch_add(1, Ordering::SeqCst) + 1;
            seen.sessions.fetch_add(1, Ordering::SeqCst);
            open.push(id);
            let session = format!("fake-session-{n}");
            if !(send(socket, &ok(id, Value::Null)).await
                && send(socket, &event(id, &json!({"type": "session", "session_id": session}))).await)
            {
                return Some(false);
            }
            let answer = match &config.answer {
                FakeAnswer::Sdp(sdp) => Ok(sdp.clone()),
                FakeAnswer::Provider { url, stream, authorization } => {
                    forward(url, stream, authorization.as_deref(), &offer).await
                }
                FakeAnswer::Error { code, message } => {
                    return Some(
                        send(socket, &event(id, &json!({"type": "error", "code": code, "message": message}))).await,
                    );
                }
                FakeAnswer::Silent => return Some(true),
            };
            let body = match answer {
                Ok(sdp) => json!({"type": "answer", "answer": sdp}),
                Err(why) => json!({"type": "error", "code": "webrtc_offer_failed", "message": why}),
            };
            if !send(socket, &event(id, &body)).await {
                return Some(false);
            }
            for line in config.candidates.iter().chain(std::iter::once(&String::new())) {
                let candidate = json!({"candidate": line, "sdpMid": "0", "sdpMLineIndex": 0});
                if !send(socket, &event(id, &json!({"type": "candidate", "candidate": candidate}))).await {
                    return Some(false);
                }
            }
            true
        }
        "camera/webrtc/candidate" => {
            let session = command["session_id"].as_str().unwrap_or_default();
            let line = command["candidate"]["candidate"].as_str().unwrap_or_default();
            if let Ok(mut seen) = seen.candidates.lock() {
                seen.push((session.to_owned(), line.to_owned()));
            }
            if let Ok(mut mids) = seen.candidate_mids.lock() {
                mids.push(command["candidate"]["sdpMid"].as_str().unwrap_or_default().to_owned());
            }
            send(socket, &ok(id, Value::Null)).await
        }
        "unsubscribe_events" => {
            let which = command["subscription"].as_u64().unwrap_or(0);
            if let Some(at) = open.iter().position(|o| *o == which) {
                open.remove(at);
                seen.sessions.fetch_sub(1, Ordering::SeqCst);
            }
            send(socket, &ok(id, Value::Null)).await
        }
        _ => return None,
    })
}
