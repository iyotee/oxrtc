//! The `webrtc` mode through a real hub, the stand-in Home Assistant over a real
//! WebSocket and the contract's own scripted peer (`FakePeer`): what the
//! exchange of `camera/webrtc/*` does and what it hands the engine. The engine
//! itself, on real packets, is proven in `oxrtc-webrtc`'s own tests and by the
//! rig (`scripts/hass`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use oxrtc_core::peer_testing::{FakeCall, FakePeer, FakePeerScript};
use oxrtc_core::{
    Codec, ConsumerTag, Drivers, Frame, Hub, Limits, PeerConfig, PeerError, Secret, SourceState, Stream, TrackInfo,
    Want,
};
use oxrtc_hass::driver::HassFactory;
use oxrtc_hass::fake::{FakeAnswer, FakeConfig, FakeHa, FakeWebrtc};
use oxrtc_hass::modes::webrtc::Peers;
use oxrtc_hass::pool::Pool;
use oxrtc_hass::settings::{Instance, Settings};
use oxrtc_hass::token::TokenSource;

fn script(frames: i64) -> FakePeerScript {
    FakePeerScript {
        offer_sdp: "v=0\r\ns=oxrtc offer\r\n".to_owned(),
        tracks: vec![TrackInfo::video(Codec::H264)],
        frames: (0..frames)
            .map(|n| Frame::new(0, n * 3600, true, Bytes::from_static(&[0, 0, 0, 2, 0x65, 0x88])))
            .collect(),
        ..FakePeerScript::default()
    }
}

fn rig_with(ha: &FakeHa, peer: &FakePeer, max_sessions: usize) -> Arc<Hub> {
    let settings = Settings {
        instance: Some(Instance { url: ha.url(), token: TokenSource::from(Secret::new(ha.token())) }),
        connect_timeout: Duration::from_secs(3),
        command_timeout: Duration::from_secs(3),
        max_sessions,
        ..Settings::default()
    };
    let peers = Peers {
        connector: Arc::new(peer.clone()),
        defaults: Arc::new(|| PeerConfig {
            ice_servers: vec![oxrtc_core::IceServer::new(vec!["stun:own.example.net:3478".to_owned()])],
            ..PeerConfig::default()
        }),
    };
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(HassFactory::new(Pool::new(settings)).with_peers(peers)));
    Hub::new(
        drivers,
        Limits {
            probe_timeout: Duration::from_secs(120),
            // Longer than the source's own waits (30 s for an answer), so they are what ends a session.
            connect_timeout: Duration::from_secs(120),
            stall_timeout: Duration::from_secs(120),
            idle_grace: Duration::from_millis(100),
            backoff_initial: Duration::from_millis(200),
            backoff_max: Duration::from_secs(1),
            ..Limits::default()
        },
    )
}

fn rig(ha: &FakeHa, peer: &FakePeer) -> Arc<Hub> {
    rig_with(ha, peer, 16)
}

async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(Instant::now() < deadline, "{what} did not happen within 10 s");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn state(stream: &Arc<Stream>) -> SourceState {
    stream.snapshot().sources[0].state.clone()
}

/// Keeps a reader on the stream without waiting for its tracks: a source that
/// fails (or never answers) refuses `subscribe` once the probe ends. The reader
/// leaves when the returned guard is dropped.
struct Demand(tokio::task::JoinHandle<()>);

impl Drop for Demand {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn demand(stream: &Arc<Stream>) -> Demand {
    let stream = stream.clone();
    Demand(tokio::spawn(async move {
        let _sub = stream.subscribe(&Want::all(), ConsumerTag::new("t")).await;
        std::future::pending::<()>().await;
    }))
}

async fn ha_with(webrtc: FakeWebrtc) -> FakeHa {
    FakeHa::start(FakeConfig { webrtc, ..FakeConfig::default() }).await.unwrap()
}

#[tokio::test]
async fn a_camera_is_read_over_the_current_protocol_and_the_session_ends_with_the_last_reader() {
    let ha = ha_with(FakeWebrtc {
        candidates: vec!["candidate:9 1 udp 2113937151 192.0.2.7 40000 typ host".to_owned()],
        ..FakeWebrtc::default()
    })
    .await;
    let peer = FakePeer::with_script(script(3));
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let viewer = stream.subscribe(&Want::all(), ConsumerTag::new("t")).await.unwrap();
    until("the source running", || state(&stream) == SourceState::Running).await;

    // The offer left whole, at once, and Home Assistant's answer was applied.
    assert_eq!(ha.offers(), ["v=0\r\ns=oxrtc offer\r\n"]);
    assert_eq!(ha.commands("camera/webrtc/get_client_config"), 1);
    let calls = peer.calls();
    assert!(calls.contains(&FakeCall::AcceptAnswer("v=0\r\ns=fake answer\r\n".to_owned())), "{calls:?}");
    // The camera's candidate reached the engine; this side's reached Home Assistant, then the end.
    until("the candidates", || {
        peer.calls().iter().any(|c| matches!(c, FakeCall::RemoteCandidate(l) if l.contains("192.0.2.7")))
    })
    .await;
    until("this side's candidates", || ha.candidates_received().len() >= 2).await;
    let sent = ha.candidates_received();
    assert!(sent[0].1.contains("192.0.2.1"), "{sent:?}");
    assert_eq!(sent[0].0, "fake-session-1");
    assert_eq!(sent.last().unwrap().1, "", "an empty candidate ends them");
    assert_eq!(ha.webrtc_sessions(), 1);
    assert_eq!(peer.live(), 1);

    drop(viewer);
    until("Home Assistant's session ended", || ha.webrtc_sessions() == 0).await;
    until("the engine's session freed", || peer.live() == 0).await;
    assert_eq!(ha.commands("unsubscribe_events"), 1);
}

#[tokio::test]
async fn home_assistants_ice_servers_and_data_channel_reach_the_engine() {
    let ha = ha_with(FakeWebrtc {
        ice_servers: vec![
            serde_json::json!({"urls": ["stun:stun.home-assistant.io:3478"]}),
            serde_json::json!({"urls": "turn:turn.example.net:3478", "username": "u", "credential": "hunter2hunter2"}),
            serde_json::json!({"urls": ["http://169.254.169.254/"]}),
        ],
        data_channel: Some("oxrtc-probe".to_owned()),
        ..FakeWebrtc::default()
    })
    .await;
    let peer = FakePeer::with_script(script(1));
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let _viewer = stream.subscribe(&Want::all(), ConsumerTag::new("t")).await.unwrap();
    until("a session", || !peer.configs().is_empty()).await;
    let config = peer.configs().remove(0);
    let urls: Vec<String> = config.ice_servers.iter().flat_map(|s| s.urls.clone()).collect();
    assert_eq!(urls, ["stun:own.example.net:3478", "stun:stun.home-assistant.io:3478", "turn:turn.example.net:3478"]);
    assert_eq!(config.data_channel.as_deref(), Some("oxrtc-probe"));
    // The loopback Home Assistant of a test may be reached over loopback; the signalling address is its own.
    assert!(config.address_filters.allow_loopback);
    assert!(
        config.ice_servers.iter().all(|s| !format!("{s:?}").contains("hunter2")),
        "a credential never shows in a Debug"
    );
}

#[tokio::test]
async fn an_error_event_is_declined_with_home_assistants_message() {
    let ha = ha_with(FakeWebrtc {
        answer: FakeAnswer::Error { code: "webrtc_offer_failed".into(), message: "the camera refused".into() },
        ..FakeWebrtc::default()
    })
    .await;
    let peer = FakePeer::with_script(script(1));
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let _viewer = demand(&stream);
    until("the failure", || matches!(state(&stream), SourceState::Retrying { .. } | SourceState::Failed { .. })).await;
    let error = match state(&stream) {
        SourceState::Retrying { error, .. } | SourceState::Failed { error } => error,
        other => panic!("{other:?}"),
    };
    assert!(error.contains("the camera refused"), "{error}");
    assert_eq!(peer.live(), 0, "the failed session is freed");
}

#[tokio::test]
async fn a_camera_without_web_rtc_says_what_it_offers_and_forced_webrtc_does_not_try() {
    let ha = FakeHa::start(FakeConfig::default()).await.unwrap();
    let peer = FakePeer::with_script(script(1));
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("garage", &["hass:camera.garage#mode=webrtc"]).unwrap();
    let _viewer = demand(&stream);
    until("the refusal", || matches!(state(&stream), SourceState::Retrying { .. } | SourceState::Failed { .. })).await;
    let error = match state(&stream) {
        SourceState::Retrying { error, .. } | SourceState::Failed { error } => error,
        other => panic!("{other:?}"),
    };
    assert!(error.contains("does not offer WebRTC") && error.contains("hls"), "{error}");
    assert_eq!(ha.commands("camera/webrtc/offer"), 0);
    assert!(peer.calls().is_empty(), "no session was opened");
}

#[tokio::test]
async fn an_answer_that_never_comes_ends_the_session_it_started() {
    let ha = ha_with(FakeWebrtc { answer: FakeAnswer::Silent, ..FakeWebrtc::default() }).await;
    let peer = FakePeer::with_script(script(1));
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let viewer = demand(&stream);
    until("Home Assistant holds the session", || ha.webrtc_sessions() == 1).await;
    assert_ne!(state(&stream), SourceState::Running, "nothing was answered");
    drop(viewer);
    until("the session ended", || ha.webrtc_sessions() == 0).await;
    until("the engine's session freed", || peer.live() == 0).await;
}

#[tokio::test]
async fn a_connection_that_fails_to_connect_is_retried_and_leaves_no_session() {
    let ha = ha_with(FakeWebrtc::default()).await;
    let failing = FakePeerScript { connect: Err(PeerError::Unreachable("ICE failed".to_owned())), ..script(1) };
    let peer = FakePeer::with_script(failing);
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let _viewer = demand(&stream);
    until("two sessions", || ha.webrtc_opened() >= 2).await;
    assert!(ha.webrtc_sessions() <= 1, "each failed session was ended before the next: {}", ha.webrtc_sessions());
}

#[tokio::test]
async fn sessions_are_bounded_by_hass_max_sessions() {
    let ha = ha_with(FakeWebrtc::default()).await;
    let peer = FakePeer::with_script(script(1));
    let hub = rig_with(&ha, &peer, 1);
    let a = hub.upsert("a", &["hass:camera.front_door"]).unwrap();
    let b = hub.upsert("b", &["hass:camera.front_door"]).unwrap();
    let _va = demand(&a);
    until("the first running", || state(&a) == SourceState::Running).await;
    let _vb = demand(&b);
    until("the second refused", || matches!(state(&b), SourceState::Retrying { .. } | SourceState::Failed { .. }))
        .await;
    let error = match state(&b) {
        SourceState::Retrying { error, .. } | SourceState::Failed { error } => error,
        other => panic!("{other:?}"),
    };
    assert!(error.contains("hass.max_sessions"), "{error}");
    assert_eq!(ha.webrtc_opened(), 1);
}

#[tokio::test]
async fn a_cut_connection_ends_the_session_for_both_sides() {
    let ha = ha_with(FakeWebrtc::default()).await;
    let peer = FakePeer::with_script(script(1));
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let _viewer = stream.subscribe(&Want::all(), ConsumerTag::new("t")).await.unwrap();
    until("running", || state(&stream) == SourceState::Running).await;
    ha.cut_connections();
    until("a new session after the cut", || ha.webrtc_opened() >= 2).await;
    until("one session left", || ha.webrtc_sessions() == 1 && peer.live() == 1).await;
}

fn failure(stream: &Arc<Stream>) -> Option<String> {
    match state(stream) {
        SourceState::Retrying { error, .. } | SourceState::Failed { error } => Some(error),
        _ => None,
    }
}

/// The error the source fails with, caught while it waits to retry (the clock is paused: it only moves when asked).
async fn gave_up(stream: &Arc<Stream>) -> String {
    for _ in 0..2000 {
        if let Some(error) = failure(stream) {
            return error;
        }
        tokio::task::yield_now().await;
    }
    panic!("the source never gave up: {:?}", state(stream));
}

#[tokio::test(flavor = "current_thread")]
async fn no_answer_in_thirty_seconds_and_no_connection_in_fifteen_end_the_session() {
    let ha = ha_with(FakeWebrtc { answer: FakeAnswer::Silent, ..FakeWebrtc::default() }).await;
    let peer = FakePeer::with_script(script(1));
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let _viewer = demand(&stream);
    until("Home Assistant holds the session", || ha.webrtc_sessions() == 1).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(29)).await;
    assert_eq!(failure(&stream), None, "29 s is still within the wait");
    tokio::time::advance(Duration::from_secs(2)).await;
    let error = gave_up(&stream).await;
    assert!(error.contains("no answer within 30 s"), "{error}");
    assert_eq!(peer.live(), 0, "its session was freed");
}

#[tokio::test(flavor = "current_thread")]
async fn an_answer_that_is_followed_by_no_connection_gives_up_after_fifteen_seconds() {
    let ha = ha_with(FakeWebrtc::default()).await;
    let silent = FakePeerScript { connect_delay: Duration::from_secs(3600), ..script(1) };
    let peer = FakePeer::with_script(silent);
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let _viewer = demand(&stream);
    until("the answer was applied", || peer.calls().iter().any(|c| matches!(c, FakeCall::AcceptAnswer(_)))).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(14)).await;
    assert_eq!(failure(&stream), None);
    tokio::time::advance(Duration::from_secs(2)).await;
    let error = gave_up(&stream).await;
    assert!(error.contains("ICE did not connect within 15 s"), "{error}");
}

#[tokio::test]
async fn a_trickled_candidate_names_the_first_media_line_of_the_offer() {
    let ha = ha_with(FakeWebrtc::default()).await;
    let mut script = script(3);
    // The engine picks its own mids (str0m's are three random characters), never "0".
    script.offer_sdp = "v=0\r\ns=oxrtc offer\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:x7K\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:Qp2\r\n".to_owned();
    let peer = FakePeer::with_script(script);
    let hub = rig(&ha, &peer);
    let stream = hub.upsert("door", &["hass:camera.front_door"]).unwrap();
    let viewer = stream.subscribe(&Want::all(), ConsumerTag::new("t")).await.unwrap();
    until("this side's candidates", || ha.candidate_mids_received().len() >= 2).await;
    let mids = ha.candidate_mids_received();
    assert!(mids.iter().all(|mid| mid == "x7K"), "{mids:?}");
    drop(viewer);
}
