//! A Home Assistant camera read over WebRTC by the binary's own drivers, on the
//! real engine and real packets (N-HASS HASAPI3): the stand-in Home Assistant
//! answers `camera/webrtc/offer` the way Home Assistant's go2rtc integration
//! does, by handing the offer to a provider - here a second oxrtc fed by a real
//! camera (go2rtc and FFmpeg) - and FFmpeg reads the first oxrtc's RTSP. The
//! pictures advance, Home Assistant holds one session while they are read and
//! none once the reader has left, the offer carries the camera's data channel,
//! and the token is nowhere in what the stream lists.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::{Duration, Instant};

use common::reader::Reader;
use common::{CAMERA_PASS, CAMERA_USER, FakeCamera, Request, Tools, free_tcp_port};
use oxrtc::App;
use oxrtc_api::config::parse;
use oxrtc_hass::fake::{FakeAnswer, FakeConfig, FakeHa, FakeWebrtc};

async fn start(text: &str) -> App {
    let (config, warnings) = parse(text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    App::start(&config, None).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_assistant_camera_is_read_over_webrtc_with_its_data_channel_and_leaves_no_session() {
    let Some(tools) = Tools::find() else { return };
    let camera = FakeCamera::start(&tools).await;
    // The provider: an oxrtc with the camera, behind the password Home Assistant's integration holds.
    let provider = start(&format!(
        "api:\n  listen: 127.0.0.1:0\n  username: a\n  password: b\nrtsp:\n  listen: 127.0.0.1:{}\n\
         webrtc:\n  listen: 127.0.0.1:0\nstreams:\n  cam: rtsp://{CAMERA_USER}:{CAMERA_PASS}@127.0.0.1:{}/h264\n",
        free_tcp_port(),
        camera.rtsp_port
    ))
    .await;
    let ha = FakeHa::start(FakeConfig {
        webrtc: FakeWebrtc {
            data_channel: Some("oxrtc-probe".to_owned()),
            answer: FakeAnswer::Provider {
                url: format!("http://{}", provider.addresses().api),
                stream: "cam".to_owned(),
                authorization: Some("Basic YTpi".to_owned()),
            },
            ..FakeWebrtc::default()
        },
        ..FakeConfig::default()
    })
    .await
    .unwrap();
    let rtsp = free_tcp_port();
    let token = ha.token().to_owned();
    let app = start(&format!(
        "api:\n  listen: 127.0.0.1:0\n  username: a\n  password: b\nrtsp:\n  listen: 127.0.0.1:{rtsp}\n\
         webrtc:\n  listen: 127.0.0.1:0\nhass:\n  url: {}\n  token: {token}\n\
         streams:\n  door: hass:camera.front_door\n",
        ha.url()
    ))
    .await;
    let reader = Reader::start(&tools, &format!("rtsp://127.0.0.1:{rtsp}/door"));
    reader.advances_within("the pictures of the Home Assistant camera", Duration::from_secs(60)).await;
    assert_eq!(ha.webrtc_sessions(), 1, "Home Assistant holds the session while it is read");
    let offers = ha.offers();
    assert_eq!(offers.len(), 1);
    assert!(
        offers[0].contains("m=application") && offers[0].contains("webrtc-datachannel"),
        "the camera's data channel is offered"
    );
    assert!(offers[0].contains("a=candidate:"), "the offer is complete: its host candidates are in it");
    assert!(offers[0].contains("m=video") && offers[0].contains("a=recvonly"), "{offers:?}");

    let listed = Request::new("GET", "/api/streams?src=door").auth("a", "b").send(app.addresses().api).await.text();
    assert!(!listed.contains(&token), "the token is in no listing: {listed}");

    drop(reader);
    let deadline = Instant::now() + Duration::from_secs(30);
    while ha.webrtc_sessions() != 0 {
        assert!(Instant::now() < deadline, "Home Assistant still holds a session 30 s after the last reader left");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(app.shutdown().await);
    assert!(provider.shutdown().await);
    camera.stop().await;
}
