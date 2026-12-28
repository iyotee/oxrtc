//! A scripted WebSocket signalling server on a real socket for the tests of the dialects
//! (go2rtc's envelope, and Kinesis' by its `SDP_OFFER` action): it
//! records what the client sent (the upgrade's headers, every frame) and answers as its
//! [`Script`] says.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

/// What a scripted server does with the one socket it is given.
#[derive(Clone)]
pub struct Script {
    /// Refuses the upgrade with this status.
    pub refuse: Option<u16>,
    /// Answers the offer with this frame, if any.
    pub answer: Option<String>,
    /// Frames written right after the offer, before the answer.
    pub before: Vec<String>,
    /// Frames written right after the answer.
    pub then: Vec<String>,
    /// How long it waits before writing the answer.
    pub delay: Duration,
    /// Closes the socket as soon as it has the offer.
    pub hang_up: bool,
    /// Writes one frame this long.
    pub huge: Option<usize>,
}

impl Script {
    pub fn answers() -> Self {
        Self {
            refuse: None,
            answer: Some(json!({"type": "webrtc/answer", "value": "v=0\r\ns=answer\r\n"}).to_string()),
            before: Vec::new(),
            then: Vec::new(),
            delay: Duration::ZERO,
            hang_up: false,
            huge: None,
        }
    }

    pub fn says(frame: Value) -> Self {
        Self { answer: Some(frame.to_string()), ..Self::answers() }
    }
}

/// What the server saw.
#[derive(Default)]
pub struct Seen {
    pub authorization: Mutex<Option<String>>,
    pub origin: Mutex<Option<String>>,
    pub target: Mutex<String>,
    pub frames: Mutex<Vec<Value>>,
    pub closed: tokio::sync::Notify,
    pub done: std::sync::atomic::AtomicBool,
}

pub struct Server {
    pub port: u16,
    pub seen: Arc<Seen>,
}

#[allow(clippy::result_large_err)]
pub async fn serve(script: Script) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Seen::default());
    let server_seen = seen.clone();
    tokio::spawn(async move {
        let Ok((tcp, _)) = listener.accept().await else { return };
        let on_request = server_seen.clone();
        let refuse = script.refuse;
        let callback = move |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
            let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
            *on_request.authorization.lock().unwrap_or_else(PoisonError::into_inner) = header("authorization");
            *on_request.origin.lock().unwrap_or_else(PoisonError::into_inner) = header("origin");
            *on_request.target.lock().unwrap_or_else(PoisonError::into_inner) = request.uri().to_string();
            match refuse {
                Some(status) => {
                    let mut refused = ErrorResponse::new(None);
                    *refused.status_mut() = StatusCode::from_u16(status).unwrap();
                    Err(refused)
                }
                None => Ok(response),
            }
        };
        let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await else { return };
        let mut answered = false;
        while let Some(Ok(message)) = ws.next().await {
            let Message::Text(text) = message else { continue };
            let frame: Value = serde_json::from_str(text.as_str()).unwrap();
            let is_offer = matches!(frame["type"].as_str(), Some("webrtc/offer" | "webrtc"))
                || frame["action"].as_str() == Some("SDP_OFFER");
            server_seen.frames.lock().unwrap_or_else(PoisonError::into_inner).push(frame);
            if is_offer && !answered {
                answered = true;
                if script.hang_up {
                    break;
                }
                for frame in &script.before {
                    let _ = ws.send(Message::text(frame.clone())).await;
                }
                tokio::time::sleep(script.delay).await;
                if let Some(answer) = &script.answer {
                    let _ = ws.send(Message::text(answer.clone())).await;
                }
                for frame in &script.then {
                    let _ = ws.send(Message::text(frame.clone())).await;
                }
                if let Some(size) = script.huge {
                    let _ = ws.send(Message::text("x".repeat(size))).await;
                }
            }
        }
        server_seen.done.store(true, std::sync::atomic::Ordering::SeqCst);
        server_seen.closed.notify_waiters();
    });
    Server { port, seen }
}

impl Server {
    pub fn frames(&self) -> Vec<Value> {
        self.seen.frames.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn sent_candidates(&self) -> Vec<String> {
        self.frames()
            .iter()
            .filter(|f| f["type"] == "webrtc/candidate")
            .map(|f| f["value"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Resolves once the client has closed its end.
    pub async fn closed(&self) {
        for _ in 0..100 {
            if self.seen.done.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the client never closed the socket");
    }
}
