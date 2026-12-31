//! The driver against a scripted RTSP server on 127.0.0.1:0: failure mapping,
//! SETUP order, the bounds, and TEARDOWN on drop. Needs no external binary.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::Duration;

use bytes::Bytes;
use common::camera::{FakeCamera, IDR, LATE_TEARDOWN, P_SLICE, PPS, SPS, Script, demand, header};
use oxrtc_core::frame::validate_avcc;
use oxrtc_core::{Codec, CodecParams, ConsumerTag, Event, HubError, MediaKind, SourceState, SpecError, Want};
use oxrtc_rtsp_client::{MAX_STALE_WAIT, SILENT_STALE_WAIT};

#[tokio::test]
async fn refused_credentials_are_auth_and_travel_decoded_outside_the_url() {
    let camera = FakeCamera::start(Script::Unauthorized).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("admin:p%40ss@", "")]).unwrap();
    let viewer = demand(&stream);
    assert_eq!(common::retry_error(&stream, Duration::from_secs(10)).await, "authentication refused");
    viewer.abort();
    let requests = camera.requests();
    assert!(requests.iter().all(|r| !r.contains("p@ss") && !r.contains("admin:")), "{requests:?}");
    // Basic base64("admin:p@ss"): the password reached the camera decoded, in the header only.
    assert!(requests.iter().any(|r| header(r, "Authorization") == Some("Basic YWRtaW46cEBzcw==")), "{requests:?}");
    assert!(requests.iter().all(|r| header(r, "User-Agent").is_some_and(|ua| ua.starts_with("oxrtc/"))));
}

#[tokio::test]
async fn a_closed_port_is_unreachable() {
    let port = common::free_port();
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[format!("rtsp://127.0.0.1:{port}/cam")]).unwrap();
    let viewer = demand(&stream);
    let error = common::retry_error(&stream, Duration::from_secs(10)).await;
    viewer.abort();
    assert!(error.starts_with("unreachable: Unable to connect"), "{error}");
}

#[tokio::test]
async fn a_silent_camera_times_out_the_handshake_after_its_own_timeout() {
    let camera = FakeCamera::start(Script::Silent).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=1")]).unwrap();
    let viewer = demand(&stream);
    let error = common::retry_error(&stream, Duration::from_secs(5)).await;
    viewer.abort();
    assert_eq!(error, "unreachable: no answer to DESCRIBE within 1s");
}

#[tokio::test]
async fn an_oversized_answer_is_refused_before_it_is_read() {
    let camera = FakeCamera::start(Script::Oversized).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=5")]).unwrap();
    let viewer = demand(&stream);
    let error = common::retry_error(&stream, Duration::from_secs(10)).await;
    viewer.abort();
    // Without the bound the driver would wait for the body and time out instead.
    assert!(error.starts_with("protocol error: RTSP framing error"), "{error}");
}

#[tokio::test]
async fn video_is_set_up_first_metadata_never_and_silence_after_play_is_a_stall() {
    let camera = FakeCamera::start(Script::PlayThenSilence).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=1")]).unwrap();
    let viewer = demand(&stream);
    common::wait_state(&stream, Duration::from_secs(5), |_| !stream.snapshot().sources[0].tracks.is_empty()).await;
    let tracks = stream.snapshot().sources[0].tracks.clone();
    assert_eq!(tracks.len(), 2, "{tracks:?}");
    assert_eq!((tracks[0].kind, tracks[0].codec, tracks[0].clock_rate), (MediaKind::Video, Codec::H264, 90_000));
    assert_eq!((tracks[1].kind, tracks[1].codec, tracks[1].clock_rate), (MediaKind::Audio, Codec::Pcma, 8_000));

    let error = common::retry_error(&stream, Duration::from_secs(5)).await;
    assert_eq!(error, "no media within the stall timeout");
    viewer.abort();

    let setups: Vec<String> = camera.requests().into_iter().filter(|r| r.starts_with("SETUP ")).collect();
    assert!(setups.len() >= 2, "{setups:?}");
    assert!(setups[0].contains("/cam/trackID=1 "), "video must be set up first: {setups:?}");
    assert!(setups[1].contains("/cam/trackID=0 "), "{setups:?}");
    assert!(setups.iter().all(|s| !s.contains("trackID=2")), "metadata was set up: {setups:?}");
    assert!(setups.iter().all(|s| header(s, "Transport").is_some_and(|t| t.contains("RTP/AVP/TCP"))));
}

#[tokio::test]
async fn audio_and_rtcp_without_pictures_is_a_stall() {
    let camera = FakeCamera::start(Script::PlayThenAudioOnly).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=1")]).unwrap();
    let viewer = demand(&stream);
    // The microphone is heard (the hub's own stall timeout is 20 s, so only
    // the driver's 1 s can end this run)...
    common::wait_state(&stream, Duration::from_secs(5), |_| stream.snapshot().sources[0].frames >= 3).await;
    // ...but the picture never comes.
    let error = common::retry_error(&stream, Duration::from_secs(5)).await;
    viewer.abort();
    assert_eq!(error, "no media within the stall timeout");
}

#[tokio::test]
async fn an_unanswered_audio_setup_fails_the_session_instead_of_playing_on() {
    let camera = FakeCamera::start(Script::AudioSetupUnanswered).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=1")]).unwrap();
    let viewer = demand(&stream);
    let error = common::retry_error(&stream, Duration::from_secs(5)).await;
    viewer.abort();
    // Going on to PLAY would read the late SETUP answer as PLAY's.
    assert_eq!(error, "unreachable: no answer to SETUP within 1s");
    assert!(!camera.requests().iter().any(|r| r.starts_with("PLAY ")), "{:?}", camera.requests());
}

#[tokio::test]
async fn the_last_viewer_leaving_tears_the_session_down() {
    let camera = FakeCamera::start(Script::PlayThenSilence).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
    let viewer = demand(&stream);
    common::wait_state(&stream, Duration::from_secs(5), |_| !stream.snapshot().sources[0].tracks.is_empty()).await;
    viewer.abort();
    common::wait_state(&stream, Duration::from_secs(5), |s| *s == SourceState::Idle).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !camera.requests().iter().any(|r| r.starts_with("TEARDOWN ")) {
        assert!(tokio::time::Instant::now() < deadline, "no TEARDOWN: {:?}", camera.requests());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// One viewer, as L03's: it takes the source up, sees pictures, leaves, and
/// the call returns once the camera has seen the TEARDOWN of its session.
/// Gives how long the viewer waited for the camera's DESCRIBE.
async fn viewer_cycle(camera: &FakeCamera, stream: &std::sync::Arc<oxrtc_core::Stream>) -> Duration {
    let count = |method: &str| camera.requests().iter().filter(|r| r.starts_with(method)).count();
    let (describes, teardowns) = (count("DESCRIBE "), count("TEARDOWN "));
    let started = tokio::time::Instant::now();
    let viewer = demand(stream);
    while count("DESCRIBE ") == describes {
        assert!(started.elapsed() < Duration::from_secs(6), "no DESCRIBE: {:?}", camera.requests());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let waited = started.elapsed();
    common::wait_state(stream, Duration::from_secs(8), |_| !stream.snapshot().sources[0].tracks.is_empty()).await;
    viewer.abort();
    while count("TEARDOWN ") == teardowns {
        assert!(started.elapsed() < Duration::from_secs(12), "no TEARDOWN: {:?}", camera.requests());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    waited
}

/// The first viewer of a source nothing used before, on a silent camera of its
/// own, up to five times until one waited less than `none`; the shortest wait
/// goes to `shortest`. Gives the last source, which has had its first viewer.
async fn fresh_source(
    none: Duration,
    shortest: &mut Duration,
) -> (FakeCamera, std::sync::Arc<oxrtc_core::Hub>, std::sync::Arc<oxrtc_core::Stream>) {
    let mut tries = 0;
    loop {
        let camera = FakeCamera::start(Script::IgnoresTeardown).await;
        let hub = common::hub(vec![]);
        let stream = hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
        *shortest = (*shortest).min(viewer_cycle(&camera, &stream).await);
        tries += 1;
        if *shortest < none || tries == 5 {
            return (camera, hub, stream);
        }
    }
}

/// A server that never answers TEARDOWN (go2rtc 1.9.15 while it plays) kept
/// retina's attempt, and the connection, open for 5 s, and every next viewer
/// waited all of `MAX_STALE_WAIT` for it (L03: 2.97 s against 2.49 s, R35).
/// Then the first one still did, once, and that second made one cold start in
/// twenty miss the camera's keyframe (L03, M4 fix round 1). The first waits the
/// short courtesy now, which teaches that the camera is silent, and the
/// others do not wait at all.
#[tokio::test]
async fn a_camera_that_never_answers_teardown_costs_the_short_wait_once() {
    // The waits are read by polling every 5 ms, beside a DESCRIBE on loopback.
    // A busy machine adds to any of them (162 ms seen on a CI runner) and never
    // takes away: a wait that is there is in the shortest of several too.
    let none = SILENT_STALE_WAIT / 2;
    let mut nobody_before = Duration::MAX;
    let (camera, _hub, stream) = fresh_source(none, &mut nobody_before).await;
    assert!(nobody_before < none, "a source with nothing before it waited {nobody_before:?}");
    let first = viewer_cycle(&camera, &stream).await;
    let mut later = Duration::MAX;
    for _ in 0..5 {
        later = later.min(viewer_cycle(&camera, &stream).await);
        if later < none {
            break;
        }
    }
    assert!(first >= SILENT_STALE_WAIT - Duration::from_millis(10), "the first waited only {first:?}");
    assert!(first < MAX_STALE_WAIT / 2, "the first waited {first:?} (short wait {SILENT_STALE_WAIT:?})");
    assert!(later < none, "every later viewer of a silent camera waited, {later:?} at least");
}

/// A camera that answers TEARDOWN ends the wait at once, whatever has been
/// learned: nobody waits for what has already happened.
#[tokio::test]
async fn a_camera_that_answers_teardown_is_never_waited_for() {
    let camera = FakeCamera::start(Script::PlayThenSilence).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
    for _ in 0..4 {
        let waited = viewer_cycle(&camera, &stream).await;
        assert!(waited < MAX_STALE_WAIT / 2, "waited {waited:?} for a camera that answers");
    }
}

/// A camera that answers TEARDOWN, but only after the next viewer has asked
/// for the source, is waited for until it answers (`LATE_TEARDOWN`, within the
/// first, short wait), and so is every later reconnection: it has been heard to
/// answer, so it is not taken for silent and its old session is never raced.
#[tokio::test]
async fn a_camera_that_answers_teardown_late_is_waited_for_each_time() {
    let camera = FakeCamera::start(Script::AnswersTeardownLate).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
    let _nobody_before = viewer_cycle(&camera, &stream).await;
    // viewer_cycle returns once the camera has seen the TEARDOWN (polled every
    // 10 ms, 16 on a Windows timer), so the next one finds it pending for most
    // of LATE_TEARDOWN; without a wait, the DESCRIBE comes in about 15 ms.
    let floor = Duration::from_millis(25);
    for n in 1..=3 {
        let waited = viewer_cycle(&camera, &stream).await;
        assert!(
            waited >= floor,
            "reconnection {n} waited only {waited:?} for a camera that answers in {LATE_TEARDOWN:?}"
        );
        assert!(waited < MAX_STALE_WAIT / 2, "reconnection {n} waited {waited:?} for an answer in {LATE_TEARDOWN:?}");
    }
}

/// What a silent camera taught is doubted again when it refuses a session it
/// was not made to wait for: it may have said no for want of the old session's
/// end, so the retry waits in full. The gap between the refused DESCRIBE and
/// the next one is the backoff (150 to 250 ms here) plus that wait: about 1.2 s
/// with the full wait, under 0.3 s without it.
#[tokio::test]
async fn a_refusal_after_the_short_wait_makes_the_retry_wait_in_full() {
    let camera = FakeCamera::start(Script::IgnoresTeardown).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
    let _nobody_before = viewer_cycle(&camera, &stream).await;
    let _learns_silence = viewer_cycle(&camera, &stream).await;
    let short = viewer_cycle(&camera, &stream).await;
    assert!(short < MAX_STALE_WAIT / 2, "the camera was not taken for silent: {short:?}");

    let count = || camera.requests().iter().filter(|r| r.starts_with("DESCRIBE ")).count();
    let before = count();
    camera.refuse_next_describes(1);
    let viewer = demand(&stream);
    let started = tokio::time::Instant::now();
    while count() == before {
        assert!(started.elapsed() < Duration::from_secs(6), "no DESCRIBE: {:?}", camera.requests());
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let refused_at = tokio::time::Instant::now();
    while count() == before + 1 {
        assert!(refused_at.elapsed() < Duration::from_secs(6), "no retry: {:?}", camera.requests());
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let gap = refused_at.elapsed();
    viewer.abort();
    assert!(gap >= MAX_STALE_WAIT, "the retry after a refusal waited only {gap:?} (stale wait {MAX_STALE_WAIT:?})");
}

#[tokio::test]
async fn sources_are_checked_when_the_stream_is_created() {
    let port = common::free_port();
    let hub = common::hub(vec![port]);
    let refused_as = |name: &str, source: String| match hub.upsert(name, std::slice::from_ref(&source)) {
        Err(HubError::Spec { error, .. }) => error,
        other => panic!("{source} gave {other:?}"),
    };
    let refused = |source: String| refused_as("cam", source);
    assert_eq!(refused(format!("rtsp://127.0.0.1:{port}/cam")), SpecError::SelfReference);
    for bad in [
        format!("rtsp://127.0.0.1:{port}/not\\name"),
        format!("rtsp://127.0.0.1:{port}/other?video=nope"),
        "rtsp:///live".to_owned(),
        "rtsp://cam/x#timeout=0".to_owned(),
    ] {
        assert!(matches!(refused(bad.clone()), SpecError::Invalid(_)), "{bad}");
    }
    assert!(hub.upsert("tls", &["rtsps://cam.example/live"]).is_ok());
    // Loopback URLs are aliases: one that would lead back is a cycle.
    assert!(hub.upsert("x", &[format!("rtsp://127.0.0.1:{port}/y?video#timeout=20")]).is_ok());
    assert_eq!(refused_as("y", format!("rtsp://localhost:{port}/x")), SpecError::Cycle("x -> y".into()));
}

#[tokio::test]
async fn a_url_on_our_own_port_is_read_in_process() {
    let camera = FakeCamera::start(Script::PlayThenSilence).await;
    // Nothing listens on this port: only the in-process path can work.
    let port = common::free_port();
    let hub = common::hub(vec![port]);
    hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
    let relay = hub.upsert("relay", &[format!("rtsp://localhost:{port}/cam?audio")]).unwrap();
    let mut sub = tokio::time::timeout(Duration::from_secs(10), relay.subscribe(&Want::all(), ConsumerTag::new("t")))
        .await
        .unwrap()
        .unwrap();
    let Ok(Event::Tracks(tracks)) = sub.recv().await else { panic!("first event is not Tracks") };
    assert_eq!(tracks.iter().map(|t| t.codec).collect::<Vec<_>>(), [Codec::Pcma]);
    assert!(matches!(relay.snapshot().sources[0].state, SourceState::Connecting { .. } | SourceState::Running));
    assert_eq!(camera.requests().iter().filter(|r| r.starts_with("DESCRIBE ")).count(), 1);
}

#[tokio::test]
async fn parameters_found_in_band_publish_a_new_track_list_and_frames_are_avcc() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
    let want = Want::from_query("video").unwrap();
    let mut sub = tokio::time::timeout(Duration::from_secs(10), stream.subscribe(&want, ConsumerTag::new("t")))
        .await
        .unwrap()
        .unwrap();
    let mut tracks = None;
    let mut frames = Vec::new();
    while frames.len() < 2 {
        match tokio::time::timeout(Duration::from_secs(10), sub.recv()).await.unwrap().unwrap() {
            Event::Tracks(t) => tracks = Some(t),
            Event::Frame { frame, .. } => frames.push(frame),
            Event::Discontinuity => panic!("discontinuity"),
        }
    }
    // The SDP announced no parameter sets: these came from the first frame.
    let tracks = tracks.unwrap();
    assert_eq!(tracks[0].params, CodecParams::H264 { sps: Bytes::from_static(SPS), pps: Bytes::from_static(PPS) });

    let (first, second) = (&frames[0], &frames[1]);
    assert!(first.keyframe && !second.keyframe);
    // On the hub's timeline, the camera's own step kept: the track list
    // published again for the parameter sets moved nothing.
    assert_eq!(second.pts - first.pts, 3000);
    let nals: Vec<&[u8]> = first.nal_units().collect();
    assert_eq!(nals, [SPS, PPS, IDR]);
    assert_eq!(second.nal_units().collect::<Vec<_>>(), [P_SLICE]);
    assert_eq!(validate_avcc(&first.data), Ok(3));
}

/// R11: a camera that never ends an access unit costs the cap, not the stall
/// timeout's worth of memory, and not the session: the depacketizer starts
/// over at the cap (20 kB here, for 60 kB offered) and the next picture, at the
/// next timestamp, comes out whole on the same connection.
#[tokio::test]
async fn an_access_unit_that_never_ends_is_cut_and_the_next_picture_plays() {
    let camera = FakeCamera::start(Script::PlayThenEndlessAccessUnit).await;
    let hub = common::hub_capped(20_000);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
    let want = Want::from_query("video").unwrap();
    let mut sub = tokio::time::timeout(Duration::from_secs(10), stream.subscribe(&want, ConsumerTag::new("t")))
        .await
        .unwrap()
        .unwrap();
    let mut frames = Vec::new();
    while frames.len() < 2 {
        match tokio::time::timeout(Duration::from_secs(10), sub.recv()).await.unwrap().unwrap() {
            Event::Tracks(_) => {}
            Event::Frame { frame, .. } => frames.push(frame),
            Event::Discontinuity => panic!("discontinuity"),
        }
    }
    let (first, second) = (&frames[0], &frames[1]);
    assert!(first.keyframe && !second.keyframe);
    assert_eq!(first.nal_units().collect::<Vec<_>>(), [SPS, PPS, IDR], "nothing of the cut unit is in the picture");
    assert_eq!(second.nal_units().collect::<Vec<_>>(), [P_SLICE]);
    let describes = camera.requests().iter().filter(|r| r.starts_with("DESCRIBE")).count();
    assert_eq!(describes, 1, "the camera was not reconnected: {:?}", camera.requests());
    // What tells the cut in progress from the refusal of a unit that came out
    // whole (which the hub's own cap would also give, once): 1,002-byte
    // fragments over a 20,000 byte cap are cut at the 20th, the 40th and the
    // 60th, and each is counted in the source's `rejected`.
    assert_eq!(stream.snapshot().sources[0].rejected, 3, "the cut is counted, not only the end");
}

#[tokio::test]
async fn the_cameras_sender_reports_are_counted_beside_its_media_packets() {
    // Audio packets and video sender reports every 50 ms.
    let camera = FakeCamera::start(Script::PlayThenAudioOnly).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[camera.url("", "#timeout=30")]).unwrap();
    let viewer = demand(&stream);
    common::wait_state(&stream, Duration::from_secs(10), |_| {
        let detail = stream.snapshot().sources[0].detail.clone();
        detail.is_some_and(|d| d.control_packets >= 3 && d.packets >= 3)
    })
    .await;
    viewer.abort();
}
