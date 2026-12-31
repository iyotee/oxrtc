//! What a principal's permissions say about go2rtc's `GetOrPatch` and about
//! the messages of the socket (F20H3 review): a `src` that is a source makes
//! the server open it, which needs `streams` on the name it is set under; a
//! `src` that links to this server's own RTSP reads that stream; and a
//! permission limited to some protocols holds for each message of `/api/ws`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::ws::{Handshake, open, serve};
use common::*;
use oxrtc_api::{ApiState, Auth, ServeLimits};
use oxrtc_auth::engine::Engine;
use oxrtc_core::{Codec, CodecParams, Hub, TrackInfo};
use oxrtc_mp4::fuzzing::{H264_PPS, H264_SPS, hex};
use serde_json::json;

/// A picture track with its parameter sets, which HLS needs.
fn camera() -> Script {
    let h264 = TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) });
    Script::tracks(vec![h264], 10_000)
}

const FILE: &str = "
auth:
  users:
    - {user: root, pass: rootpw, permissions: [{action: api}]}
    - {user: watcher, pass: watcherpw, permissions: [{action: read}]}
    - {user: maker, pass: makerpw, permissions: [{action: read}, {action: streams}]}
    - {user: barred, pass: barredpw, permissions: [{action: read, except: [cam2]}, {action: streams, path: 'x*'}]}
    - {user: talker, pass: talkpw, permissions: [{action: read}, {action: talk, path: cam1}]}
    - {user: hlsonly, pass: hlspw, permissions: [{action: read, path: cam1, protocols: [hls]}]}
";

fn state(answerer: &Arc<FakeAnswerer>) -> (ApiState, Arc<Hub>) {
    let built = oxrtc_auth::assemble::from_text(FILE, None).expect("the users");
    let engine = Engine::new(built.users, oxrtc_auth::Verifier::standard(), oxrtc_auth::Options::default());
    let factory = Arc::new(FakeFactory::default());
    for name in ["cam1", "cam2", "cam3"] {
        factory.add(name, camera());
    }
    let hub = hub(factory);
    for name in ["cam1", "cam2"] {
        hub.upsert(name, &[format!("fake:{name}").as_str()]).unwrap();
    }
    let state = ApiState::new(hub.clone(), "1.9.15", Auth::users(Arc::new(engine)))
        .with_rtsp_listen("127.0.0.1:8554")
        .with_snapshots(FakeSnapshotter::new(Ok(bytes::Bytes::from_static(b"\xff\xd8"))))
        .with_webrtc(answerer.clone());
    (state, hub)
}

fn streams(hub: &Hub) -> usize {
    hub.streams().len()
}

fn answerer() -> Arc<FakeAnswerer> {
    FakeAnswerer::new(Ok("v=0\r\n".into()))
}

async fn status(addr: std::net::SocketAddr, user: &str, pass: &str, uri: &str) -> StatusCode {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{} {uri} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        Method::GET,
        basic(user, pass)
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = [0u8; 12];
    stream.read_exact(&mut head).await.unwrap();
    StatusCode::from_bytes(&head[9..]).unwrap()
}

async fn body(addr: std::net::SocketAddr, user: &str, pass: &str, uri: &str) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "GET {uri} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        basic(user, pass)
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

#[tokio::test]
async fn a_read_only_principal_does_not_make_the_server_open_a_source() {
    let (state, hub) = state(&answerer());
    let server = serve(state, ServeLimits::default()).await;
    for uri in ["/api/frame.jpeg?src=fake:cam3", "/api/stream.mp4?src=fake:cam3"] {
        assert_eq!(status(server.addr, "watcher", "watcherpw", uri).await, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(streams(&hub), 2, "{uri} set a stream");
    }
    let auth = basic("watcher", "watcherpw");
    let handshake = Handshake { authorization: Some(&auth), ..Handshake::default() };
    assert_eq!(open(server.addr, "?src=fake:cam3", handshake).await.err(), Some(401));
    assert_eq!(streams(&hub), 2);
    // The same request from a principal that may set streams does set one.
    let made = status(server.addr, "maker", "makerpw", "/api/frame.jpeg?src=fake:cam3").await;
    assert_eq!((made, streams(&hub)), (StatusCode::OK, 3));
}

#[tokio::test]
async fn a_link_to_this_servers_rtsp_reads_that_stream_and_no_other() {
    let (state, hub) = state(&answerer());
    let server = serve(state, ServeLimits::default()).await;
    // `except: [cam2]`: neither by the link alone nor under a name of its own.
    for uri in
        ["/api/frame.jpeg?src=rtsp://127.0.0.1:8554/cam2", "/api/frame.jpeg?src=rtsp://127.0.0.1:8554/cam2&name=x1"]
    {
        assert_eq!(status(server.addr, "barred", "barredpw", uri).await, StatusCode::UNAUTHORIZED, "{uri}");
    }
    assert_eq!(streams(&hub), 2);
    // Nor by a listing that does not leave the excepted stream out: `""`,
    // which stands for no stream there, is not in the `except` list.
    for uri in ["/api/preload", "/api/publish"] {
        assert_eq!(status(server.addr, "barred", "barredpw", uri).await, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(status(server.addr, "maker", "makerpw", uri).await, StatusCode::OK, "{uri}");
    }
    let linked = "/api/frame.jpeg?src=rtsp://127.0.0.1:8554/cam1";
    assert_eq!(status(server.addr, "barred", "barredpw", linked).await, StatusCode::OK);
}

#[tokio::test]
async fn a_permission_limited_to_a_protocol_holds_for_each_message_of_the_socket() {
    let answerer = answerer();
    let (state, _hub) = state(&answerer);
    let server = serve(state, ServeLimits::default()).await;
    let auth = basic("hlsonly", "hlspw");
    let handshake = Handshake { authorization: Some(&auth), ..Handshake::default() };
    let mut client = open(server.addr, "?src=cam1", handshake).await.unwrap();
    for (message, about) in [
        (json!({"type": "webrtc/offer", "value": "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\n"}), "webrtc/offer"),
        (json!({"type": "mse", "value": "avc1.640029"}), "mse"),
        (json!({"type": "mp4", "value": "avc1.640029"}), "mp4"),
        (json!({"type": "mjpeg"}), "mjpeg"),
    ] {
        client.send(message).await;
        assert_eq!(client.json().await, json!({"type": "error", "value": format!("{about}: not allowed")}));
    }
    assert!(answerer.seen.lock().unwrap().is_empty(), "no session was made");
    client.send(json!({"type": "hls", "value": "avc1.640029"})).await;
    assert_eq!(client.json().await["type"], "hls");
    // And the stream list shows what it may play, by whatever protocol.
    let list = body(server.addr, "hlsonly", "hlspw", "/api/streams").await;
    assert!(list.contains("\"cam1\"") && !list.contains("\"cam2\""), "{list}");
}

#[tokio::test]
async fn a_viewers_microphone_needs_the_talk_permission_on_the_stream() {
    let answerer = answerer();
    let (state, _hub) = state(&answerer);
    let server = serve(state, ServeLimits::default()).await;
    for (user, pass, uri) in [
        ("watcher", "watcherpw", "/api/webrtc?src=cam1"),
        ("watcher", "watcherpw", "/cam1/whep"),
        ("talker", "talkpw", "/api/webrtc?src=cam1"),
        ("talker", "talkpw", "/cam1/whep"),
        ("talker", "talkpw", "/api/webrtc?src=cam2"),
    ] {
        let auth = basic(user, pass);
        let sent = post(server.addr, &auth, uri, "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\n").await;
        assert_eq!(sent, StatusCode::CREATED, "{user} {uri}");
    }
    let refused: Vec<bool> = answerer.talk_offs.lock().unwrap().iter().map(Option::is_some).collect();
    assert_eq!(refused, [true, true, false, false, true]);
    // go2rtc's form of "play on the camera's speaker" is the same action.
    for (user, pass, status) in [("maker", "makerpw", StatusCode::UNAUTHORIZED), ("talker", "talkpw", StatusCode::OK)] {
        let sent = post(server.addr, &basic(user, pass), "/api/streams?dst=cam1", "").await;
        assert_eq!(sent, status, "{user}");
    }
}

async fn post(addr: std::net::SocketAddr, auth: &str, uri: &str, sdp: &str) -> StatusCode {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {auth}\r\nContent-Type: application/sdp\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{sdp}",
        sdp.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = [0u8; 12];
    stream.read_exact(&mut head).await.unwrap();
    StatusCode::from_bytes(&head[9..]).unwrap()
}
