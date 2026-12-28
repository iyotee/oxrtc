//! A stand-in for an Amazon Kinesis Video Streams signalling channel with a
//! master behind it (F29 WS3), written from the service's developer guide and
//! from what go2rtc's own client sends and reads: a WebSocket server that, on
//! an `SDP_OFFER`, hands the offer to a real WHEP endpoint (MediaMTX with an
//! FFmpeg camera behind it) and answers with the endpoint's answer as an
//! `SDP_ANSWER`. The media is real; no AWS account is touched.
//!
//! It records every frame a viewer sends and the target of the upgrade, can
//! refuse the upgrade as an expired signed URL is refused, and can break the
//! exchange the way the service does (a frame cut short, candidates before
//! the answer, a message nobody knows).
#![allow(dead_code, missing_docs, clippy::result_large_err)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

/// What the stand-in saw of the viewers.
#[derive(Default)]
pub struct Seen {
    /// Every frame, in order of arrival.
    pub frames: Mutex<Vec<Value>>,
    /// The target (path and query) of each upgrade.
    pub targets: Mutex<Vec<String>>,
}

pub struct Master {
    pub port: u16,
    pub seen: Arc<Seen>,
    /// A status to refuse the next upgrades with, 0 for none.
    pub refuse: Arc<AtomicU16>,
}

impl Master {
    pub fn frames(&self) -> Vec<Value> {
        self.seen.frames.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn targets(&self) -> Vec<String> {
        self.seen.targets.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The decoded payload of a frame.
    pub fn payload(frame: &Value) -> Value {
        let bytes =
            base64::engine::general_purpose::STANDARD.decode(frame["messagePayload"].as_str().unwrap()).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// The viewer's frames of one action.
    pub fn of(&self, action: &str) -> Vec<Value> {
        self.frames().into_iter().filter(|f| f["action"] == action).collect()
    }
}

fn b64(value: &Value) -> String {
    base64::engine::general_purpose::STANDARD.encode(value.to_string())
}

/// `POST`s an SDP offer to a WHEP endpoint and returns its answer.
pub async fn whep_answer(port: u16, path: &str, offer: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/sdp\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{offer}",
        offer.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response)).await.unwrap().ok();
    let text = String::from_utf8_lossy(&response).into_owned();
    assert!(text.starts_with("HTTP/1.1 201"), "the WHEP endpoint refused the offer: {}", &text[..text.len().min(200)]);
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") { dechunked(body) } else { body.to_owned() }
}

/// The body of a `Transfer-Encoding: chunked` message (chunk sizes in hexadecimal, a zero chunk ends it).
fn dechunked(mut rest: &str) -> String {
    let mut out = String::new();
    while let Some((size, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size.split(';').next().unwrap().trim(), 16).unwrap();
        if size == 0 {
            break;
        }
        out.push_str(&after[..size]);
        rest = after[size..].strip_prefix("\r\n").unwrap_or_default();
    }
    out
}

/// The stand-in, answering through the WHEP endpoint at `whep_port` + `whep_path`.
pub async fn master(whep_port: u16, whep_path: &'static str) -> Master {
    master_with(whep_port, whep_path, Vec::new()).await
}

/// As [`master`], writing `before` (raw frames) between the offer and the answer.
pub async fn master_with(whep_port: u16, whep_path: &'static str, before: Vec<String>) -> Master {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Seen::default());
    let refuse = Arc::new(AtomicU16::new(0));
    let (task_seen, task_refuse) = (seen.clone(), refuse.clone());
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let (seen, refuse, before) = (task_seen.clone(), task_refuse.clone(), before.clone());
            tokio::spawn(async move {
                let on_request = seen.clone();
                let callback = move |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
                    on_request.targets.lock().unwrap_or_else(PoisonError::into_inner).push(request.uri().to_string());
                    match refuse.load(Ordering::SeqCst) {
                        0 => Ok(response),
                        status => {
                            let mut refused = ErrorResponse::new(None);
                            *refused.status_mut() = StatusCode::from_u16(status).unwrap();
                            Err(refused)
                        }
                    }
                };
                let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await else { return };
                while let Some(Ok(message)) = ws.next().await {
                    let Message::Text(text) = message else { continue };
                    let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                    seen.frames.lock().unwrap_or_else(PoisonError::into_inner).push(frame.clone());
                    if frame["action"] != "SDP_OFFER" {
                        continue;
                    }
                    let offer = Master::payload(&frame)["sdp"].as_str().unwrap().to_owned();
                    let answer = whep_answer(whep_port, whep_path, &offer).await;
                    for raw in &before {
                        let _ = ws.send(Message::text(raw.clone())).await;
                    }
                    let reply = json!({
                        "messageType": "SDP_ANSWER",
                        "messagePayload": b64(&json!({"type": "answer", "sdp": answer})),
                        "senderClientId": "master",
                    });
                    let _ = ws.send(Message::text(reply.to_string())).await;
                }
            });
        }
    });
    Master { port, seen, refuse }
}
