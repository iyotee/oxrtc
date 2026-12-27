//! `/api/ws` and a page's microphone (F12B2): the `talk` messages that tell a
//! page what became of its microphone line and follow it, and `api.allow_talk`
//! reaching the offer. Over real TCP, with an answerer whose line the test
//! drives.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::ws::{Next, open_ok, serve};
use common::*;
use oxrtc_api::config::Permissions;
use oxrtc_api::{ApiState, MicAnswer, ServeLimits, TalkState};
use oxrtc_core::Codec;
use serde_json::json;
use tokio::sync::watch;

const ANSWER: &str = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 8\r\n\
                      a=candidate:1 1 udp 2130706431 127.0.0.1 40000 typ host\r\n";
const OFFER: &str = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\n";

fn state(answerer: &Arc<FakeAnswerer>) -> ApiState {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam1", Script::video(Codec::H264, 0));
    let hub = hub(factory);
    hub.upsert("cam", &["fake:cam1"]).unwrap();
    ApiState::new(hub, "1.9.15", auth()).with_webrtc(answerer.clone())
}

/// The answer and its one candidate, read off the socket.
async fn answered(client: &mut common::ws::Client) {
    assert_eq!(client.json().await["type"], "webrtc/answer");
    assert_eq!(client.json().await["type"], "webrtc/candidate");
}

fn talk(value: serde_json::Value) -> serde_json::Value {
    json!({"type": "talk", "value": value})
}

#[tokio::test]
async fn a_page_is_told_its_line_is_idle_then_each_change_of_it() {
    let answerer = FakeAnswerer::new(Ok(ANSWER.into()));
    let (line, follow) = watch::channel(TalkState::Idle);
    *answerer.mic.lock().unwrap() = Some(MicAnswer::Accepted(follow));
    let server = serve(state(&answerer), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?src=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    answered(&mut client).await;
    assert_eq!(client.json().await, talk(json!({"state": "idle"})), "after the answer and its candidates");

    line.send_replace(TalkState::Opening);
    assert_eq!(client.json().await, talk(json!({"state": "opening"})));
    line.send_replace(TalkState::Active { speaker: "pcma/8000".into() });
    assert_eq!(client.json().await, talk(json!({"state": "active", "speaker": "pcma/8000"})));
    line.send_replace(TalkState::Ended { reason: "taken over by another page".into() });
    assert_eq!(client.json().await, talk(json!({"state": "ended", "reason": "taken over by another page"})));

    // The session ends: nothing more is said, and the socket stays open.
    drop(line);
    assert_eq!(client.next(Duration::from_millis(300)).await, Next::Nothing);
}

#[tokio::test]
async fn a_refused_line_is_told_once_with_its_reason_and_nothing_follows() {
    let answerer = FakeAnswerer::new(Ok(ANSWER.into()));
    *answerer.mic.lock().unwrap() = Some(MicAnswer::Refused("no speaker: no source of cam has one".into()));
    let server = serve(state(&answerer), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?src=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    answered(&mut client).await;
    assert_eq!(
        client.json().await,
        talk(json!({"state": "unavailable", "reason": "no speaker: no source of cam has one"}))
    );
    assert_eq!(client.next(Duration::from_millis(300)).await, Next::Nothing);
}

#[tokio::test]
async fn an_offer_without_a_microphone_line_hears_no_talk_message() {
    let answerer = FakeAnswerer::new(Ok(ANSWER.into()));
    let server = serve(state(&answerer), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?src=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    answered(&mut client).await;
    assert_eq!(client.next(Duration::from_millis(300)).await, Next::Nothing);
}

#[tokio::test]
async fn the_offer_carries_the_reason_when_the_file_switches_talking_off() {
    let answerer = FakeAnswerer::new(Ok(ANSWER.into()));
    let off = state(&answerer).with_permissions(Permissions { talk: false, ..Permissions::default() });
    let server = serve(off, ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?src=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    answered(&mut client).await;
    assert_eq!(*answerer.talk_offs.lock().unwrap(), vec![Some("talking is switched off (api.allow_talk)".to_owned())]);

    let on = FakeAnswerer::new(Ok(ANSWER.into()));
    let server = serve(state(&on), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?src=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    answered(&mut client).await;
    assert_eq!(*on.talk_offs.lock().unwrap(), vec![None], "talking is on by default");
}

#[tokio::test]
async fn the_reason_of_a_line_is_redacted_and_bounded_on_the_wire() {
    let answerer = FakeAnswerer::new(Ok(ANSWER.into()));
    let reason = format!("rtsp://admin:hunter2@10.0.0.9/live refused {}", "x".repeat(1000));
    *answerer.mic.lock().unwrap() = Some(MicAnswer::Refused(reason));
    let server = serve(state(&answerer), ServeLimits::default()).await;
    let mut client = open_ok(server.addr, "?src=cam").await;
    client.send(json!({"type": "webrtc/offer", "value": OFFER})).await;
    answered(&mut client).await;
    let told = client.json().await;
    let said = told["value"]["reason"].as_str().unwrap();
    assert!(!said.contains("hunter2"), "{said}");
    assert!(said.chars().count() <= oxrtc_api::MAX_TEXT_CHARS, "{}", said.chars().count());
}
