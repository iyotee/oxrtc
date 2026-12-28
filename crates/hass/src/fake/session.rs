//! One connection of the stand-in: the upgrade (with the ban and the
//! starting-up answers), the login and the commands.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_util::sync::CancellationToken;

use super::State;

/// What a connection is read and written through: the TCP stream, or TLS over it.
pub(super) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub(super) type Socket = tokio_tungstenite::WebSocketStream<Box<dyn Io>>;

async fn refuse(mut tcp: TcpStream, status: &str) {
    let answer = format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    let _ = tcp.write_all(answer.as_bytes()).await;
    let _ = tcp.shutdown().await;
}

fn banned(state: &State, ip: IpAddr) -> bool {
    let Some(limit) = state.config.ban_after else { return false };
    state.wrong.lock().is_ok_and(|w| w.get(&ip).copied().unwrap_or(0) >= limit)
}

#[allow(clippy::result_large_err)]
pub(super) async fn serve(tcp: TcpStream, ip: IpAddr, state: Arc<State>, cancel: CancellationToken) {
    state.counters.connections.fetch_add(1, Ordering::SeqCst);
    if banned(&state, ip) {
        state.counters.refused_banned.fetch_add(1, Ordering::SeqCst);
        return refuse(tcp, "403 Forbidden").await;
    }
    if state.controls.starting.load(Ordering::SeqCst) {
        return refuse(tcp, "503 Service Unavailable").await;
    }
    let stream: Box<dyn Io> = match &state.config.tls {
        Some(tls) => match tls.acceptor().accept(tcp).await {
            Ok(secured) => Box::new(secured),
            Err(_) => return,
        },
        None => Box::new(tcp),
    };
    let path = state.config.ws_path.clone();
    let check = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        if request.uri().path() == path {
            Ok(response)
        } else {
            let mut refusal = ErrorResponse::new(Some("not found".to_owned()));
            *refusal.status_mut() = StatusCode::NOT_FOUND;
            Err(refusal)
        }
    };
    let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, check).await else { return };
    state.counters.open.fetch_add(1, Ordering::SeqCst);
    let mut cut = state.cut.subscribe();
    tokio::select! {
        () = cancel.cancelled() => {}
        _ = cut.changed() => {}
        () = session(&mut socket, ip, &state) => {}
    }
    state.counters.open.fetch_sub(1, Ordering::SeqCst);
}

pub(super) async fn send(socket: &mut Socket, value: &Value) -> bool {
    socket.send(Message::text(value.to_string())).await.is_ok()
}

async fn session(socket: &mut Socket, ip: IpAddr, state: &State) {
    if !send(socket, &json!({"type":"auth_required","ha_version":state.config.version})).await {
        return;
    }
    let Some(Ok(Message::Text(first))) = socket.next().await else { return };
    let given: Value = serde_json::from_str(first.as_str()).unwrap_or(Value::Null);
    let right = given["type"] == "auth" && given["access_token"].as_str() == Some(state.config.token.as_str());
    if !right {
        state.counters.logins_bad.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut wrong) = state.wrong.lock() {
            *wrong.entry(ip).or_insert(0) += 1;
        }
        let _ = send(socket, &json!({"type":"auth_invalid","message":"Invalid access token or password"})).await;
        return;
    }
    state.counters.logins_ok.fetch_add(1, Ordering::SeqCst);
    if !send(socket, &json!({"type":"auth_ok","ha_version":state.config.version})).await {
        return;
    }
    if state.controls.going_away.load(Ordering::SeqCst) {
        // Home Assistant stopping: a close frame with code 1001 (going away).
        let frame = CloseFrame { code: CloseCode::Away, reason: "Home Assistant is stopping".into() };
        let _ = socket.close(Some(frame)).await;
        return;
    }
    let mut offers = OpenOffers { ids: Vec::new(), state };
    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else { continue };
        let Ok(command) = serde_json::from_str::<Value>(text.as_str()) else { return };
        if !answer(socket, state, &mut offers.ids, &command).await {
            return;
        }
    }
}

pub(super) fn error(id: u64, code: &str, message: &str) -> Value {
    json!({"id":id,"type":"result","success":false,"error":{"code":code,"message":message}})
}

pub(super) fn ok(id: u64, result: Value) -> Value {
    json!({"id":id,"type":"result","success":true,"result":result})
}

/// The compressed state Home Assistant sends in `subscribe_entities`' first event.
fn entities(state: &State, include: &Value) -> Value {
    let domains: Vec<&str> =
        include["domains"].as_array().map_or(Vec::new(), |d| d.iter().filter_map(Value::as_str).collect());
    let mut added = serde_json::Map::new();
    let all = state
        .config
        .cameras
        .iter()
        .map(|c| (c.entity_id.as_str(), c.name.as_str()))
        .chain(state.config.others.iter().map(|(e, n)| (e.as_str(), n.as_str())));
    for (entity, name) in all {
        let domain = entity.split('.').next().unwrap_or_default();
        if domains.is_empty() || domains.contains(&domain) {
            added.insert(entity.to_owned(), json!({"s":"idle","a":{"friendly_name":name},"c":"01FAKE","lc":0.0}));
        }
    }
    json!({ "a": added })
}

/// The offer subscriptions of one connection: the ones still open when it
/// ends (a cut, a close) are given back, as Home Assistant ends a session
/// whose connection is gone.
struct OpenOffers<'a> {
    ids: Vec<u64>,
    state: &'a State,
}

impl Drop for OpenOffers<'_> {
    fn drop(&mut self) {
        self.state.seen.sessions.fetch_sub(self.ids.len(), Ordering::SeqCst);
    }
}

async fn answer(socket: &mut Socket, state: &State, offers: &mut Vec<u64>, command: &Value) -> bool {
    let id = command["id"].as_u64().unwrap_or(0);
    let kind = command["type"].as_str().unwrap_or_default().to_owned();
    if let Ok(mut seen) = state.counters.commands.lock() {
        *seen.entry(kind.clone()).or_insert(0) += 1;
    }
    let controls = &state.controls;
    if kind == "ping" {
        return controls.mute_pong.load(Ordering::SeqCst) || send(socket, &json!({"id":id,"type":"pong"})).await;
    }
    if controls.hold_answers.load(Ordering::SeqCst) {
        return true;
    }
    let delay = controls.delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    if let Some(done) = super::webrtc::handle(socket, state, offers, command).await {
        return done;
    }
    match kind.as_str() {
        "camera/capabilities" => {
            let entity = command["entity_id"].as_str().unwrap_or_default();
            let Some(camera) = state.config.cameras.iter().find(|c| c.entity_id == entity) else {
                // What the real one says for an unknown camera (read in components/camera/helper.py).
                return send(socket, &error(id, "home_assistant_error", "Camera not found")).await;
            };
            let pad = controls.oversize_bytes.swap(0, Ordering::SeqCst);
            let mut result = json!({"frontend_stream_types": camera.stream_types});
            if pad > 0 {
                result["pad"] = Value::from("x".repeat(pad));
            }
            send(socket, &ok(id, result)).await
        }
        "subscribe_entities" => {
            let result = ok(id, Value::Null);
            let event = json!({"id":id,"type":"event","event":entities(state, &command["include"])});
            if controls.batch.load(Ordering::SeqCst) {
                send(socket, &json!([result, event])).await
            } else {
                send(socket, &result).await && send(socket, &event).await
            }
        }
        "get_states" => {
            let all = state
                .config
                .cameras
                .iter()
                .map(|c| (&c.entity_id, &c.name))
                .chain(state.config.others.iter().map(|(e, n)| (e, n)));
            let states: Vec<Value> =
                all.map(|(e, n)| json!({"entity_id":e,"state":"idle","attributes":{"friendly_name":n}})).collect();
            send(socket, &ok(id, Value::from(states))).await
        }
        _ => send(socket, &error(id, "unknown_command", "Unknown command.")).await,
    }
}
