//! A page's microphone over `/api/ws` on the running server, the real path
//! (F12B2, D208): Edge's own offer (its sending audio line and the two lines
//! it receives) is answered over the WebSocket of a camera that has no
//! speaker, and the page is told so in a `talk` message, with the viewer's
//! lines answered as they were without the microphone. `api.allow_talk: false`
//! refuses the line with its key named. The speaker-side chain (the sound
//! reaching a camera) is proven in `crates/webrtc/tests/mic*.rs` on the
//! core's speaker and, with a real RTSP speaker, by F12A3's fixture once the
//! talker lands. Skipped (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::time::Duration;

use common::*;
use futures_util::{SinkExt, StreamExt};
use oxrtc::App;
use oxrtc_api::config::parse;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";
/// Edge 158's offer: a microphone, the camera's picture and sound to receive.
const EDGE_OFFER: &str = include_str!("../../../crates/webrtc/tests/data/edge-mic-offer.sdp");

type Socket = WebSocketStream<TcpStream>;

async fn open(api: SocketAddr, src: &str) -> Socket {
    let stream = TcpStream::connect(api).await.unwrap();
    let mut request = format!("ws://{api}/api/ws?src={src}").into_client_request().unwrap();
    let basic = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, format!("{USER}:{PASS}"));
    request.headers_mut().insert("authorization", HeaderValue::from_str(&format!("Basic {basic}")).unwrap());
    tokio_tungstenite::client_async(request, stream).await.unwrap().0
}

/// The next text message, within 30 s (a cold camera).
async fn next(socket: &mut Socket) -> Value {
    loop {
        let item = tokio::time::timeout(Duration::from_secs(30), socket.next()).await.expect("a message");
        match item.expect("the socket is open").unwrap() {
            Message::Text(text) => return serde_json::from_str(text.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// Offers Edge's SDP and returns the answer and the `talk` message that
/// follows it (the candidates, if any, are read past).
async fn offer(api: SocketAddr) -> (String, Value) {
    let mut socket = open(api, "cam").await;
    let text = json!({"type": "webrtc/offer", "value": EDGE_OFFER}).to_string();
    socket.send(Message::Text(text.into())).await.unwrap();
    let mut answer = None;
    loop {
        let message = next(&mut socket).await;
        match message["type"].as_str() {
            Some("webrtc/answer") => answer = message["value"].as_str().map(str::to_owned),
            Some("webrtc/candidate") => {}
            Some("talk") => return (answer.expect("the answer comes before the talk message"), message),
            _ => panic!("unexpected {message}"),
        }
    }
}

async fn serve(extra_api: &str) -> Option<(App, FakeCamera)> {
    let Some(tools) = Tools::find() else {
        skip("FFmpeg or go2rtc not found");
        return None;
    };
    let camera = FakeCamera::start(&tools).await;
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n{extra_api}\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         streams:\n  cam: \"{}\"\n",
        camera.url("h264")
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    Some((app, camera))
}

/// The answer's media sections, each with its `m=` line first.
fn sections(sdp: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in sdp.split_inclusive('\n') {
        if line.starts_with("m=") {
            out.push(String::new());
        }
        if let Some(last) = out.last_mut() {
            last.push_str(line);
        }
    }
    out
}

#[tokio::test]
async fn a_camera_with_no_speaker_refuses_the_microphone_and_the_page_is_told_why() {
    let Some((app, camera)) = serve("").await else { return };
    let api = app.addresses().api;
    let (sdp, told) = offer(api).await;
    assert_eq!(told["type"], "talk");
    assert_eq!(told["value"]["state"], "unavailable", "{told}");
    let reason = told["value"]["reason"].as_str().unwrap();
    assert!(reason.starts_with("no speaker"), "{reason}");
    let lines = sections(&sdp);
    assert_eq!(lines.len(), 3, "every line of Edge's offer is answered:\n{sdp}");
    // It tags the bundle, so it keeps its port and is inactive (Edge refuses port 0 there).
    assert!(
        lines[0].starts_with("m=audio 9 ") && lines[0].contains("a=inactive"),
        "the microphone is refused:\n{}",
        lines[0]
    );
    assert!(
        lines[1].starts_with("m=video 9 ") && lines[1].contains("a=sendonly"),
        "the picture is sent:\n{}",
        lines[1]
    );
    assert!(lines[2].starts_with("m=audio 9 "), "and the sound:\n{}", lines[2]);
    camera.stop().await;
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn api_allow_talk_false_refuses_the_line_naming_its_key() {
    let Some((app, camera)) = serve("  allow_talk: false\n").await else { return };
    let api = app.addresses().api;
    let (sdp, told) = offer(api).await;
    assert_eq!(told["value"]["state"], "unavailable", "{told}");
    assert_eq!(told["value"]["reason"], "talking is switched off (api.allow_talk)");
    assert!(sections(&sdp)[0].contains("a=inactive"));
    camera.stop().await;
    assert!(app.shutdown().await);
}

#[tokio::test]
async fn an_offer_without_a_microphone_is_told_nothing_of_one() {
    let Some((app, camera)) = serve("").await else { return };
    let api = app.addresses().api;
    let mut socket = open(api, "cam").await;
    let viewer = common::whep::Viewer::new(false, true);
    socket
        .send(Message::Text(json!({"type": "webrtc/offer", "value": viewer.offer}).to_string().into()))
        .await
        .unwrap();
    let message = next(&mut socket).await;
    assert_eq!(message["type"], "webrtc/answer");
    // Whatever follows (the candidates) is never a talk message.
    while let Ok(Some(Ok(Message::Text(text)))) = tokio::time::timeout(Duration::from_secs(1), socket.next()).await {
        let message: Value = serde_json::from_str(text.as_str()).unwrap();
        assert_ne!(message["type"], "talk", "{message}");
    }
    drop(socket);
    camera.stop().await;
    assert!(app.shutdown().await);
}
