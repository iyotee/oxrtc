//! F13C3: `#transport=auto` against a scripted camera that serves UDP, refuses
//! it, or accepts it and never sends (a network that drops datagrams). The
//! real servers (MediaMTX with only TCP, go2rtc, a black-holing proxy) are
//! `auto_real.rs`.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::auto_camera::{AutoCamera, Behaviour, Udp};
use oxrtc_core::{ConsumerTag, Event, SourceDetail, Stream, Want};
use oxrtc_rtsp_client::{RtspClientConfig, UdpSettings};

const AUTO: &str = "#transport=auto";

fn config(silence_ms: u32, grace_ms: u32) -> RtspClientConfig {
    RtspClientConfig {
        udp: UdpSettings { silence_ms, grace_ms, ..UdpSettings::default() },
        ..RtspClientConfig::default()
    }
}

/// Starts the source and reads `frames` frames; the stream, and when the
/// first came since the start.
async fn play(camera: &AutoCamera, fragment: &str, config: RtspClientConfig, frames: usize) -> (Arc<Stream>, Duration) {
    let hub = common::hub_with(config);
    let started = tokio::time::Instant::now();
    let stream = hub.upsert("cam", &[camera.url(fragment)]).unwrap();
    let want = Want::from_query("video").unwrap();
    let deadline = started + Duration::from_secs(20);
    let mut sub = loop {
        match stream.subscribe(&want, ConsumerTag::new("t")).await {
            Ok(sub) => break sub,
            Err(_) if tokio::time::Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(20)).await,
            Err(e) => panic!("no subscription: {e:?}"),
        }
    };
    let (mut seen, mut first) = (0, None);
    while seen < frames {
        match tokio::time::timeout_at(deadline, sub.recv()).await {
            Ok(Ok(Event::Frame { .. })) => {
                first.get_or_insert(started.elapsed());
                seen += 1;
            }
            Ok(Ok(_)) => {}
            other => panic!("after {seen} of {frames} frames: {other:?}; the camera saw {:?}", camera.setups()),
        }
    }
    // The hub and the reader live as long as the test: the source stays wanted.
    std::mem::forget((hub, sub));
    (stream, first.unwrap())
}

fn detail(stream: &Stream) -> SourceDetail {
    stream.snapshot().sources[0].detail.clone().expect("a connected source has a detail")
}

#[tokio::test]
async fn a_camera_that_serves_udp_is_read_over_udp_on_one_connection() {
    let camera = AutoCamera::start(Behaviour::default()).await;
    let (stream, _) = play(&camera, AUTO, config(3000, 750), 30).await;
    let d = detail(&stream);
    assert_eq!((d.transport.as_deref(), d.protocol.as_deref()), (Some("udp"), Some("rtsp+udp")));
    assert_eq!(d.fallback, None);
    assert!(d.udp.is_some(), "the UDP counters are shown");
    // Nothing was opened beside it: the packets came within the grace.
    assert_eq!(camera.setups(), [(0, "udp")]);
    assert_eq!(camera.connections(), 1);
}

#[tokio::test]
async fn a_camera_that_answers_461_to_udp_is_asked_again_over_tcp_on_the_same_connection() {
    for status in [461, 400, 406] {
        let camera = AutoCamera::start(Behaviour { udp: Udp::Refuse(status), ..Behaviour::default() }).await;
        let (stream, first) = play(&camera, AUTO, config(3000, 750), 30).await;
        let d = detail(&stream);
        assert_eq!((d.transport.as_deref(), d.protocol.as_deref()), (Some("tcp"), Some("rtsp+tcp")), "{status}");
        assert_eq!(d.fallback, Some(format!("udp: the camera answered {status} to SETUP")));
        assert_eq!(d.udp, None, "a TCP session shows no UDP counters");
        assert_eq!(camera.setups(), [(0, "udp"), (0, "tcp")], "{status}: the same connection, UDP then TCP");
        assert_eq!(camera.connections(), 1, "{status}");
        assert!(first < Duration::from_secs(2), "{status}: the picture came after {first:?}, not after a silence");
    }
}

#[tokio::test]
async fn a_forced_udp_source_never_falls_back() {
    let camera = AutoCamera::start(Behaviour { udp: Udp::Refuse(461), ..Behaviour::default() }).await;
    let hub = common::hub_with(config(300, 100));
    let stream = hub.upsert("cam", &[camera.url("#transport=udp")]).unwrap();
    let _demand = common::camera::demand(&stream);
    let error = common::retry_error(&stream, Duration::from_secs(10)).await;
    assert!(error.contains("461"), "{error}");
    assert!(camera.setups().iter().all(|(_, transport)| *transport == "udp"), "{:?}", camera.setups());
}

#[tokio::test]
async fn silent_udp_opens_tcp_beside_it_after_the_grace_and_the_picture_does_not_wait_the_silence() {
    let camera = AutoCamera::start(Behaviour { udp: Udp::Silent, ..Behaviour::default() }).await;
    let (stream, first) = play(&camera, AUTO, config(5000, 300), 30).await;
    let d = detail(&stream);
    assert_eq!(d.transport.as_deref(), Some("tcp"));
    assert!(d.fallback.as_deref().is_some_and(|f| f.starts_with("udp: no packet in ")), "{:?}", d.fallback);
    let setups = camera.setups();
    assert_eq!(setups[0], (0, "udp"), "{setups:?}");
    assert!(setups.contains(&(1, "tcp")), "{setups:?}");
    // The TCP session was opened about the grace after the UDP PLAY, and the
    // first picture came long before the 5 s of silence (MediaMTX's 3 s).
    let udp_play = camera.of("PLAY")[0].at;
    let tcp_setup = camera.of("SETUP").into_iter().find(|r| r.conn == 1).unwrap().at;
    let opened_after = tcp_setup.duration_since(udp_play);
    assert!(opened_after >= Duration::from_millis(250), "TCP opened {opened_after:?} after PLAY");
    assert!(first < Duration::from_millis(2500), "first picture after {first:?}");
}

#[tokio::test]
async fn with_no_grace_the_silence_is_waited_out_as_mediamtx_does() {
    let camera = AutoCamera::start(Behaviour { udp: Udp::Silent, ..Behaviour::default() }).await;
    let (stream, first) = play(&camera, AUTO, config(700, 0), 30).await;
    assert_eq!(detail(&stream).transport.as_deref(), Some("tcp"));
    let udp_play = camera.of("PLAY")[0].at;
    let tcp_setup =
        camera.of("SETUP").into_iter().rfind(|r| r.transport.as_deref().is_some_and(|t| t.contains("TCP"))).unwrap().at;
    assert!(tcp_setup.duration_since(udp_play) >= Duration::from_millis(650), "TCP before the silence was over");
    assert!(first >= Duration::from_millis(700), "{first:?}");
}

#[tokio::test]
async fn a_zero_silence_never_switches_for_silence() {
    let camera = AutoCamera::start(Behaviour { udp: Udp::Silent, ..Behaviour::default() }).await;
    let hub = common::hub_with(config(0, 100));
    let stream = hub.upsert("cam", &[camera.url(AUTO)]).unwrap();
    let _demand = common::camera::demand(&stream);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(camera.setups(), [(0, "udp")], "no TCP was tried");
}

#[tokio::test]
async fn a_slow_udp_camera_is_kept_when_it_delivers_before_the_tcp_session_beside_it() {
    // The camera starts its media 600 ms after PLAY on both carriers: UDP
    // delivers at 600 ms, the TCP session opened at the 150 ms grace at
    // about 750 ms.
    let camera =
        AutoCamera::start(Behaviour { first_media_after: Duration::from_millis(600), ..Behaviour::default() }).await;
    let (stream, _) = play(&camera, AUTO, config(5000, 150), 30).await;
    let d = detail(&stream);
    assert_eq!(d.transport.as_deref(), Some("udp"), "UDP delivered first: {:?}", camera.setups());
    assert_eq!(d.fallback, None);
    // The session opened beside it is closed: TEARDOWN reaches the camera.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while camera.of("TEARDOWN").iter().all(|r| r.conn != 1) {
        assert!(tokio::time::Instant::now() < deadline, "the loser was never torn down: {:?}", camera.requests);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_source_that_fell_back_does_not_try_udp_again_on_reconnection() {
    let camera = AutoCamera::start(Behaviour { udp: Udp::Silent, ..Behaviour::default() }).await;
    let (stream, _) = play(&camera, AUTO, config(5000, 200), 20).await;
    let before = camera.setups().len();
    for round in 0..3 {
        camera.cut();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while camera.setups().len() <= before + round {
            assert!(tokio::time::Instant::now() < deadline, "no reconnection: {:?}", camera.setups());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut sub = stream.subscribe(&Want::from_query("video").unwrap(), ConsumerTag::new("again")).await.unwrap();
        let got = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if matches!(sub.recv().await, Ok(Event::Frame { .. })) {
                    return;
                }
            }
        })
        .await;
        assert!(got.is_ok(), "no frame after reconnection {round}: {:?}", camera.setups());
    }
    let setups = camera.setups();
    let udp_after: Vec<_> = setups[before..].iter().filter(|(_, t)| *t == "udp").collect();
    assert!(udp_after.is_empty(), "UDP was tried again within its memory: {setups:?}");
    assert!(
        detail(&stream).fallback.as_deref().is_some_and(|f| f.starts_with("udp: failed before")),
        "{:?}",
        detail(&stream).fallback
    );
}

#[tokio::test]
async fn a_camera_that_rations_its_sessions_still_ends_up_on_tcp() {
    // One session at a time: the TCP session opened beside the silent UDP one
    // is refused (503), and once UDP is given up TCP is asked again alone.
    let camera =
        AutoCamera::start(Behaviour { udp: Udp::Silent, session_limit: Some(1), ..Behaviour::default() }).await;
    let (stream, _) = play(&camera, AUTO, config(900, 200), 20).await;
    assert_eq!(detail(&stream).transport.as_deref(), Some("tcp"), "{:?}", camera.setups());
}

#[tokio::test]
async fn a_udp_session_is_kept_alive_with_get_parameter_at_half_its_timeout() {
    // `timeout=2` asks for a keepalive every second; the camera lists
    // GET_PARAMETER in its Public header, which is what retina prefers.
    let camera = AutoCamera::start(Behaviour { session_timeout: 2, ..Behaviour::default() }).await;
    let (_stream, _) = play(&camera, AUTO, config(3000, 750), 10).await;
    tokio::time::sleep(Duration::from_millis(3300)).await;
    let keepalives = camera.of("GET_PARAMETER");
    assert!(keepalives.len() >= 2, "{} keepalives in 3.3 s: {:?}", keepalives.len(), camera.requests);
    let gap = keepalives[1].at.duration_since(keepalives[0].at);
    assert!((Duration::from_millis(800)..=Duration::from_millis(1300)).contains(&gap), "{gap:?} between keepalives");
}
