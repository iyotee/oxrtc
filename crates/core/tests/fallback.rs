//! Sources that fail before they deliver: falling through to the next one,
//! and answering without a track whose source cannot produce it.
//!
//! openIVR's layout depends on both. Its de-duplicated sound transcode exits
//! for audio it cannot de-duplicate, and go2rtc then falls through to the
//! plain transcode listed after it. Its public stream lists a sound transcode
//! third, which exits at once on a camera without a microphone, and the
//! picture must still play.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{FakeFactory, Script, hub_with, limits};
use oxrtc_core::{Codec, ConsumerTag, Event, MediaKind, SubEnd, TrackInfo, Want};
use tokio::time::Instant;

fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}

/// An Opus source that declares its codec, as an `ffmpeg:...#audio=opus` does.
fn opus(fail_first: usize) -> Script {
    Script {
        declared: Some(vec![(MediaKind::Audio, Codec::Opus)]),
        tracks: vec![TrackInfo::audio(Codec::Opus, 48_000, 2)],
        frames: vec![(0, false); 50],
        fail_first,
        ..Script::video(Codec::Opus, vec![])
    }
}

async fn first_tracks(sub: &mut oxrtc_core::Subscription) -> Arc<[TrackInfo]> {
    match tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.expect("timeout").expect("ended") {
        Event::Tracks(tracks) => tracks,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_declared_source_that_fails_falls_through_to_the_next() {
    let factory = Arc::new(FakeFactory::default());
    let dedup = factory.add("dedup", opus(usize::MAX));
    let plain = factory.add("plain", opus(0));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam_rec", &["fake:dedup", "fake:plain"]).unwrap();

    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::from_query("audio=opus").unwrap(), tag()).await.unwrap();
    let tracks = first_tracks(&mut sub).await;
    assert_eq!(tracks[0].codec, Codec::Opus);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "fell through at its first failure: {:?}",
        started.elapsed()
    );
    assert!(dedup.runs() >= 1, "the first source was tried");
    assert_eq!(plain.runs(), 1, "and the next one serves");

    // A source that is failing right now is passed over without a new wait.
    let started = Instant::now();
    let mut again = stream.subscribe(&Want::from_query("audio=opus").unwrap(), tag()).await.unwrap();
    first_tracks(&mut again).await;
    assert!(started.elapsed() < Duration::from_millis(50), "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_preload_falls_through_too() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("dedup", opus(usize::MAX));
    let plain = factory.add("plain", opus(0));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam_rec", &["fake:dedup", "fake:plain"]).unwrap();
    let _preload = stream.preload(&Want::from_query("audio=opus").unwrap()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(plain.active(), 1, "the preload holds the source that works");
}

#[tokio::test(start_paused = true)]
async fn a_sole_source_keeps_its_chance_after_a_failed_attempt() {
    // Nowhere else to go: a camera that refuses one connection (cameras that
    // ration them do) is retried until the deadline, not abandoned.
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(5));
    script.declared = Some(vec![(MediaKind::Video, Codec::H264)]);
    script.fail_first = 2;
    let fake = factory.add("cam", script);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert_eq!(first_tracks(&mut sub).await[0].codec, Codec::H264);
    assert_eq!(fake.runs(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_failing_unknown_source_falls_through_to_a_declared_one() {
    let factory = Arc::new(FakeFactory::default());
    let mut camera = Script::video(Codec::H265, Script::gop(5));
    camera.fail_first = usize::MAX;
    factory.add("cam", camera);
    let mut avc = Script::video(Codec::H264, Script::gop(5));
    avc.declared = Some(vec![(MediaKind::Video, Codec::H264)]);
    factory.add("x264", avc);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam", "fake:x264"]).unwrap();
    let started = Instant::now();
    // Video only: for sound the camera is the one candidate, which keeps its
    // chance until the deadline.
    let mut sub = stream.subscribe(&Want::from_query("video").unwrap(), tag()).await.unwrap();
    assert_eq!(first_tracks(&mut sub).await[0].codec, Codec::H264);
    assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_sound_source_that_fails_does_not_hold_back_the_picture() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(25)));
    factory.add("sound", opus(usize::MAX));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_1", &["fake:video", "fake:sound"]).unwrap();

    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let tracks = first_tracks(&mut sub).await;
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert_eq!(tracks[0].kind, MediaKind::Video);
    // Before this, the answer waited the whole probe deadline (2 s here,
    // 8 s by default) for a sound that was never coming.
    assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
    match tokio::time::timeout(Duration::from_secs(5), sub.recv()).await.unwrap().unwrap() {
        Event::Frame { track: 0, frame } => assert!(frame.keyframe),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_working_sound_source_is_kept() {
    // Giving up a failed sound must not drop a sound that works.
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(25)));
    factory.add("sound", opus(0));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_1", &["fake:video", "fake:sound"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let tracks = first_tracks(&mut sub).await;
    assert_eq!(tracks.len(), 2, "{tracks:?}");
    assert_eq!((tracks[0].kind, tracks[1].kind), (MediaKind::Video, MediaKind::Audio));
}

#[tokio::test(start_paused = true)]
async fn the_first_track_list_arrives_within_the_deadline_of_the_subscribe_call() {
    // A sound source that runs without ever delivering a sound track: the
    // picture goes out at the probe deadline counted from the subscribe call.
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(250)));
    let mut sound = opus(0);
    sound.tracks = vec![TrackInfo::video(Codec::H264)];
    sound.frames = Vec::new();
    factory.add("sound", sound);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_1", &["fake:video", "fake:sound"]).unwrap();
    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let tracks = first_tracks(&mut sub).await;
    assert_eq!(tracks.len(), 1);
    let waited = started.elapsed();
    assert!(waited <= limits().probe_timeout + Duration::from_millis(150), "{waited:?}");
}

#[tokio::test(start_paused = true)]
async fn a_subscription_nothing_serves_ends_at_the_deadline() {
    // The only sound source fails on every attempt: the subscription ends at
    // the deadline (a preload then answers 500 and openIVR holds the video),
    // instead of waiting for a track list that is never sent.
    let factory = Arc::new(FakeFactory::default());
    factory.add("sound", opus(usize::MAX));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_2_rec", &["fake:sound"]).unwrap();
    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::from_query("audio=opus").unwrap(), tag()).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.unwrap().unwrap_err();
    assert_eq!(end, SubEnd::NoTracks);
    let waited = started.elapsed();
    assert!(
        waited >= limits().probe_timeout && waited <= limits().probe_timeout + Duration::from_millis(150),
        "{waited:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_failure_of_this_server_is_not_waited_out() {
    // openIVR's camera_N reads its sound from camera_N_rec?audio=opus, whose
    // only sound source is a transcode of the server's own relay. On a camera
    // without a microphone that transcode fails at once, and so does every
    // retry: neither level waits for the deadline, and the viewer gets the
    // picture at once.
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(250)));
    let mut sound = opus(usize::MAX);
    sound.local = true;
    factory.add("sound", sound);
    let hub = hub_with(factory, limits());
    let rec = hub.upsert("camera_2_rec", &["fake:sound"]).unwrap();
    let viewed = hub.upsert("camera_2", &["fake:video", "stream:camera_2_rec?audio=opus"]).unwrap();

    let started = Instant::now();
    let mut held = rec.subscribe(&Want::from_query("audio=opus").unwrap(), tag()).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(30), held.recv()).await.unwrap().unwrap_err();
    assert_eq!(end, SubEnd::NoTracks);
    assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());

    let started = Instant::now();
    let mut sub = viewed.subscribe(&Want::all(), tag()).await.unwrap();
    let tracks = first_tracks(&mut sub).await;
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert_eq!(tracks[0].kind, MediaKind::Video);
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
}

/// A sound source whose input declines it, as a transcode of a camera with no
/// microphone is declined by openIVR's de-duplicator (415) or by the relay (455).
fn declined_opus() -> Script {
    Script { declined: true, ..opus(usize::MAX) }
}

#[tokio::test(start_paused = true)]
async fn a_declined_sound_is_let_go_and_not_run_again_for_the_viewer() {
    // The owner's PC, 2026-11-17: each viewer of a webcam held its sound
    // transcode for the whole viewing, and it was run again every few seconds.
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(25)));
    let sound = factory.add("sound", declined_opus());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_5", &["fake:video", "fake:sound"]).unwrap();

    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let tracks = first_tracks(&mut sub).await;
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert_eq!(tracks[0].kind, MediaKind::Video);
    assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());

    tokio::time::sleep(Duration::from_secs(300)).await;
    assert_eq!(sound.runs(), 1, "tried once for this viewer, then let go");
    assert_eq!(sound.active(), 0);
    drop(sub);
}

#[tokio::test(start_paused = true)]
async fn a_viewer_that_comes_while_a_declined_sound_waits_out_its_backoff_is_answered_at_once() {
    // RC2 on the owner's webcams (W4): the sound transcode was declined, still
    // demanded when its supervisor looked (the first viewer let it go a moment
    // later), so it slept its declined backoff. Each viewer in that sleep took
    // it on its word and waited for the next attempt or the probe deadline:
    // answers 2.95 s, 5.38 s and 8.01 s where the picture was ready at 0.73 s.
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(25)));
    let sound = factory.add("sound", declined_opus());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_5", &["fake:video", "fake:sound"]).unwrap();
    let mut first = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert_eq!(first_tracks(&mut first).await.len(), 1);

    tokio::time::sleep(Duration::from_secs(1)).await;
    let started = Instant::now();
    let mut second = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let tracks = first_tracks(&mut second).await;
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert_eq!(tracks[0].kind, MediaKind::Video);
    assert!(started.elapsed() < Duration::from_millis(500), "answered after {:?}", started.elapsed());
    assert_eq!(sound.runs(), 1, "not asked again during its backoff");
    drop((first, second));
}

#[tokio::test(start_paused = true)]
async fn a_sound_declined_after_the_first_track_list_is_let_go_too() {
    // A sound that takes longer to fail than the probe deadline: the picture
    // went out without it, and the route was still waiting when it was declined.
    let factory = Arc::new(FakeFactory::default());
    factory.add("video", Script::video(Codec::H264, Script::gop(250)));
    let mut late = declined_opus();
    // Past the probe deadline, within the connect timeout (whose own failure
    // would not be a decline).
    late.start_delay = limits().probe_timeout + Duration::from_secs(1);
    let sound = factory.add("sound", late);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_5", &["fake:video", "fake:sound"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert_eq!(first_tracks(&mut sub).await.len(), 1);

    // The decline is only seen while the consumer reads.
    let reading = async {
        loop {
            sub.recv().await.unwrap();
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(300), reading).await;
    assert_eq!(sound.runs(), 1, "declined once, then let go");
}

#[tokio::test(start_paused = true)]
async fn a_subscription_whose_only_source_is_declined_ends_at_once() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("sound", declined_opus());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_5_rec", &["fake:sound"]).unwrap();
    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::from_query("audio=opus").unwrap(), tag()).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.unwrap().unwrap_err();
    assert_eq!(end, SubEnd::NoTracks);
    assert!(started.elapsed() < Duration::from_millis(500), "not the whole deadline: {:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_source_no_one_wants_any_more_is_not_retried_through_the_idle_grace() {
    let factory = Arc::new(FakeFactory::default());
    let camera = factory.add(
        "cam",
        Script {
            fail_first: usize::MAX,
            declared: Some(vec![(MediaKind::Video, Codec::H264)]),
            ..Script::video(Codec::H264, Script::gop(5))
        },
    );
    let limits = oxrtc_core::Limits { idle_grace: Duration::from_secs(30), ..limits() };
    let hub = hub_with(factory, limits);
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::from_query("video").unwrap(), tag()).await.unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.unwrap().unwrap_err(), SubEnd::NoTracks);
    drop(sub);
    let runs = camera.runs();
    tokio::time::sleep(Duration::from_secs(30)).await;
    // backoff_max is 1 s here: about 30 more runs before, through the grace.
    assert!(camera.runs() <= runs + 1, "{} runs after the last consumer left, {runs} before", camera.runs());
}

/// An `ffmpeg:` transcode that does not say its codecs (`#audio=copy`, as
/// Home Assistant writes a mirrored camera) and is still probing its camera
/// at the probe deadline.
fn slow_transcode() -> Script {
    Script {
        transcodes: true,
        start_delay: limits().probe_timeout + Duration::from_secs(3),
        start_timeout: Some(Duration::from_secs(20)),
        ..Script::video(Codec::H264, Script::gop(250))
    }
}

#[tokio::test(start_paused = true)]
async fn a_transcode_still_starting_at_the_probe_deadline_is_waited_for() {
    // Home Assistant's mirrored camera, 2026-12-06: FFmpeg took more than 8 s
    // to publish and frame.jpeg answered "no source offers the wanted codecs"
    // where go2rtc 1.9.15 waited for it.
    let factory = Arc::new(FakeFactory::default());
    factory.add("mirror", slow_transcode());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("generic_1", &["fake:mirror"]).unwrap();
    let started = Instant::now();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let tracks = first_tracks(&mut sub).await;
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert!(started.elapsed() >= Duration::from_secs(5), "{:?}", started.elapsed());
    assert!(started.elapsed() < Duration::from_secs(6), "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_transcode_still_starting_gives_its_picture_and_its_sound() {
    let factory = Arc::new(FakeFactory::default());
    let tracks = vec![TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Pcma, 8_000, 1)];
    factory.add("mirror", Script { tracks, ..slow_transcode() });
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("generic_1", &["fake:mirror"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let tracks = first_tracks(&mut sub).await;
    assert_eq!(tracks.iter().map(|t| t.kind).collect::<Vec<_>>(), [MediaKind::Video, MediaKind::Audio]);
}

#[tokio::test(start_paused = true)]
async fn a_camera_that_has_said_nothing_by_the_probe_deadline_is_not_waited_for() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("camera", Script { transcodes: false, ..slow_transcode() });
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("camera_1", &["fake:camera"]).unwrap();
    let started = Instant::now();
    assert!(stream.subscribe(&Want::all(), tag()).await.is_err());
    assert!(started.elapsed() <= limits().probe_timeout + Duration::from_millis(150), "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_transcode_whose_attempt_failed_is_not_waited_for() {
    let factory = Arc::new(FakeFactory::default());
    let broken = Script { fail_first: usize::MAX, start_delay: Duration::ZERO, ..slow_transcode() };
    factory.add("broken", broken);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("generic_2", &["fake:broken"]).unwrap();
    let started = Instant::now();
    assert!(stream.subscribe(&Want::all(), tag()).await.is_err());
    assert!(started.elapsed() <= limits().probe_timeout + Duration::from_millis(150), "{:?}", started.elapsed());
}
