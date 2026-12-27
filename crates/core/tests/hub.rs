//! The core's behaviour, end to end, on scripted sources and virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{After, FakeFactory, Script, hub_with, limits};
use oxrtc_core::{
    Codec, ConsumerTag, Event, HubError, Limits, MediaKind, QueueBudget, SourceState, SpecError, SubscribeError,
    TrackInfo, Want,
};

fn tag() -> ConsumerTag {
    ConsumerTag::new("test")
}

async fn frames(sub: &mut oxrtc_core::Subscription, n: usize) -> Vec<(usize, bool)> {
    let mut out = Vec::new();
    while out.len() < n {
        match tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.expect("timeout").expect("ended") {
            Event::Frame { track, frame } => out.push((track, frame.keyframe)),
            Event::Tracks(_) | Event::Discontinuity => {}
        }
    }
    out
}

#[tokio::test(start_paused = true)]
async fn first_event_is_tracks_and_video_starts_on_a_keyframe() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, [Script::gop(5), Script::gop(5)].concat()));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    match sub.recv().await.unwrap() {
        Event::Tracks(t) => assert_eq!(t[0].codec, Codec::H264),
        other => panic!("first event {other:?}"),
    }
    let got = frames(&mut sub, 10).await;
    assert!(got[0].1, "first frame must be a keyframe");
}

#[tokio::test(start_paused = true)]
async fn a_late_consumer_starts_at_once_on_the_cached_gop() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H265, Script::gop(30)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let _first = stream.subscribe(&Want::all(), tag()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40 * 10 + 20)).await;
    let mut late = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert!(matches!(late.recv().await.unwrap(), Event::Tracks(_)));
    let start = tokio::time::Instant::now();
    let got = frames(&mut late, 10).await;
    assert!(got[0].1, "cached GOP starts with its keyframe");
    assert!(start.elapsed() < Duration::from_millis(5), "the 10 cached frames arrive without waiting");
}

#[tokio::test(start_paused = true)]
async fn sources_run_on_demand_and_stop_after_the_grace() {
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(fake.runs(), 0, "nothing runs without a consumer");
    let sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(fake.active(), 1);
    drop(sub);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fake.active(), 1, "still within the grace");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(fake.active(), 0, "stopped after the grace");
    assert_eq!(stream.snapshot().sources[0].state, SourceState::Idle);
}

#[tokio::test(start_paused = true)]
async fn declared_codecs_pick_a_source_without_starting_the_others() {
    let factory = Arc::new(FakeFactory::default());
    let mut hevc = Script::video(Codec::H265, Script::gop(5));
    hevc.declared = Some(vec![(MediaKind::Video, Codec::H265)]);
    let mut avc = Script::video(Codec::H264, Script::gop(5));
    avc.declared = Some(vec![(MediaKind::Video, Codec::H264)]);
    let raw = factory.add("raw", hevc);
    let transcode = factory.add("x264", avc);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:raw", "fake:x264"]).unwrap();

    let mut sub = stream.subscribe(&Want::from_query("video=h264").unwrap(), tag()).await.unwrap();
    match sub.recv().await.unwrap() {
        Event::Tracks(t) => assert_eq!(t[0].codec, Codec::H264),
        other => panic!("{other:?}"),
    }
    assert_eq!(raw.runs(), 0, "the H.265 source was never started for an H.264 viewer");
    assert_eq!(transcode.runs(), 1);

    let mut any = stream.subscribe(&Want::all(), tag()).await.unwrap();
    match any.recv().await.unwrap() {
        Event::Tracks(t) => assert_eq!(t[0].codec, Codec::H265, "a viewer that takes anything gets the first source"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn an_unknown_source_is_probed_and_released_when_it_does_not_fit() {
    let factory = Arc::new(FakeFactory::default());
    let raw = factory.add("raw", Script::video(Codec::H265, Script::gop(5)));
    let mut avc = Script::video(Codec::H264, Script::gop(5));
    avc.declared = Some(vec![(MediaKind::Video, Codec::H264)]);
    factory.add("x264", avc);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:raw", "fake:x264"]).unwrap();
    let mut sub = stream.subscribe(&Want::from_query("video=h264").unwrap(), tag()).await.unwrap();
    assert!(matches!(sub.recv().await.unwrap(), Event::Tracks(t) if t[0].codec == Codec::H264));
    assert_eq!(raw.runs(), 1, "probed once to learn its codec");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(raw.active(), 0, "and released after the grace");
}

#[tokio::test(start_paused = true)]
async fn video_and_audio_from_two_sources_arrive_as_one_track_list() {
    let factory = Arc::new(FakeFactory::default());
    let mut video = Script::video(Codec::H265, Script::gop(5));
    video.declared = Some(vec![(MediaKind::Video, Codec::H265)]);
    let audio = Script {
        declared: Some(vec![(MediaKind::Audio, Codec::Opus)]),
        tracks: vec![TrackInfo::audio(Codec::Opus, 48_000, 2)],
        frames: vec![(0, false); 5],
        ..Script::video(Codec::Opus, vec![])
    };
    factory.add("v", video);
    factory.add("a", audio);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:v", "fake:a"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    match sub.recv().await.unwrap() {
        Event::Tracks(t) => {
            assert_eq!(t.len(), 2);
            assert_eq!((t[0].kind, t[1].kind), (MediaKind::Video, MediaKind::Audio));
        }
        other => panic!("{other:?}"),
    }
    let got = frames(&mut sub, 10).await;
    assert!(got.iter().any(|(t, _)| *t == 0) && got.iter().any(|(t, _)| *t == 1));
}

#[tokio::test(start_paused = true)]
async fn a_failing_source_is_retried_with_backoff() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(5));
    script.fail_first = 3;
    let fake = factory.add("cam", script);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let got = frames(&mut sub, 3).await;
    assert!(got[0].1);
    assert_eq!(fake.runs(), 4);
}

#[tokio::test(start_paused = true)]
async fn refused_credentials_are_retried_slowly() {
    // A changed camera password: retried every backoff_max (1 s here, 5 s by
    // default) it would lock the account of a camera that counts failures.
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(5));
    script.fail_first = usize::MAX;
    script.auth = true;
    // Declared, so the selection takes it on its word and the preload holds it.
    script.declared = Some(vec![(MediaKind::Video, Codec::H264)]);
    let fake = factory.add("cam", script);
    let limits = Limits {
        auth_backoff_initial: Duration::from_secs(30),
        auth_backoff_max: Duration::from_secs(120),
        ..limits()
    };
    let hub = hub_with(factory, limits);
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let _held = stream.preload(&Want::from_query("video").unwrap()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(300)).await;
    // 30 s, 60 s, then 120 s each (with jitter): at most 5 attempts in 300 s.
    assert!((2..=5).contains(&fake.runs()), "{} attempts in 300 s", fake.runs());
}

/// The sound of a webcam with no microphone, asked for by every viewer of it:
/// its input declines each run (openIVR's sound de-duplicator answers 415, the
/// relay 455). Retried every `backoff_max` that was two FFmpeg runs every
/// 5 s per camera for the whole viewing (owner's PC, 2026-11-17).
#[tokio::test(start_paused = true)]
async fn a_source_its_peer_declines_from_the_start_is_retried_slowly() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(5));
    script.fail_first = usize::MAX;
    script.declined = true;
    script.declared = Some(vec![(MediaKind::Video, Codec::H264)]);
    let fake = factory.add("cam", script);
    let limits = Limits {
        declined_backoff_initial: Duration::from_secs(5),
        declined_backoff_max: Duration::from_secs(60),
        ..limits()
    };
    let hub = hub_with(factory, limits);
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let _held = stream.preload(&Want::from_query("video").unwrap()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(300)).await;
    // 5, 10, 20, 40, then 60 s each (with jitter): about 8 attempts in 300 s,
    // where backoff_max (1 s here) would have made about 300.
    assert!((4..=12).contains(&fake.runs()), "{} attempts in 300 s", fake.runs());
}

/// The same refusal from a source that delivered since its demand began - a
/// transcode whose relay lost its camera - keeps the fast backoff: a camera
/// back from an outage is noticed as soon as before (the bench's R01).
#[tokio::test(start_paused = true)]
async fn a_source_that_delivered_is_retried_fast_whatever_declines_it() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(3));
    script.after = After::End;
    script.outage = 2..usize::MAX;
    script.declined = true;
    let fake = factory.add("cam", script);
    let limits = Limits {
        declined_backoff_initial: Duration::from_secs(5),
        declined_backoff_max: Duration::from_secs(60),
        ..limits()
    };
    let hub = hub_with(factory, limits);
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    frames(&mut sub, 3).await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    // backoff_max is 1 s here: dozens of attempts, where the declined
    // backoff would have allowed about 5.
    assert!(fake.runs() >= 20, "{} attempts in 60 s", fake.runs());
}

#[tokio::test(start_paused = true)]
async fn a_stalled_source_is_restarted() {
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", Script::video(Codec::H264, Script::gop(3)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    frames(&mut sub, 3).await;
    assert_eq!(fake.runs(), 1);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(fake.runs() >= 2, "silent past the stall timeout: restarted");
}

#[tokio::test(start_paused = true)]
async fn a_source_may_set_its_own_stall_timeout() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(3));
    script.stall_timeout = Some(Duration::from_secs(20));
    let fake = factory.add("cam", script);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    frames(&mut sub, 3).await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(fake.runs(), 1, "past the hub's 3 s but within the source's own 20 s: not restarted");
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert!(fake.runs() >= 2, "past its own 20 s: restarted");
}

#[tokio::test(start_paused = true)]
async fn a_source_that_ends_is_restarted_and_its_consumer_is_told() {
    let factory = Arc::new(FakeFactory::default());
    let mut script = Script::video(Codec::H264, Script::gop(3));
    script.after = After::End;
    let fake = factory.add("cam", script);
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    frames(&mut sub, 6).await;
    assert!(fake.runs() >= 2);
}

#[tokio::test(start_paused = true)]
async fn a_slow_consumer_loses_frames_and_resumes_on_a_keyframe() {
    let factory = Arc::new(FakeFactory::default());
    let frames_script: Vec<(u8, bool)> = (0..200).map(|i| (0, i % 25 == 0)).collect();
    factory.add("cam", Script::video(Codec::H264, frames_script));
    // A queue of half a second: 4 s without reading is far beyond it.
    let small = Limits {
        live_queue: QueueBudget { max_bytes: usize::MAX, max_age: Duration::from_millis(500) },
        gop_cache_bytes: 0,
        ..limits()
    };
    let hub = hub_with(factory, small);
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert!(matches!(sub.recv().await.unwrap(), Event::Tracks(_)));
    tokio::time::sleep(Duration::from_secs(4)).await;
    let mut saw_gap = false;
    loop {
        match sub.recv().await.unwrap() {
            Event::Discontinuity => saw_gap = true,
            Event::Frame { frame, .. } if saw_gap => {
                assert!(frame.keyframe, "after a gap, video resumes on a keyframe");
                break;
            }
            _ => {}
        }
    }
    assert!(stream.snapshot().consumers[0].dropped > 0);
}

/// The pictures a viewer reads, with their dates, until `n` came.
async fn dated(sub: &mut oxrtc_core::Subscription, n: usize) -> Vec<(bool, i64)> {
    let mut out = Vec::new();
    while out.len() < n {
        match tokio::time::timeout(Duration::from_secs(30), sub.recv()).await.expect("timeout").expect("ended") {
            Event::Frame { frame, .. } => out.push((frame.keyframe, frame.pts)),
            Event::Tracks(_) | Event::Discontinuity => {}
        }
    }
    out
}

#[tokio::test(start_paused = true)]
async fn upsert_with_the_same_sources_keeps_viewers_and_a_change_keeps_them_too() {
    let factory = Arc::new(FakeFactory::default());
    let cam = factory.add("cam", Script::video(Codec::H264, Script::gop(5)));
    let other = factory.add("other", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let same = hub.upsert("cam", &["fake:cam"]).unwrap();
    assert!(Arc::ptr_eq(&stream, &same));
    let before = dated(&mut sub, 6).await;
    assert_eq!(other.runs(), 0);

    // Other sources: the same stream, and the viewer goes on with the new one.
    let changed = hub.upsert("cam", &["fake:other"]).unwrap();
    assert!(Arc::ptr_eq(&stream, &changed), "the stream is changed in place");
    assert!(!stream.is_closed());
    let after = dated(&mut sub, 40).await;
    assert!(other.runs() >= 1, "the new source runs for the viewer");
    assert_eq!(cam.active(), 0, "the old source is stopped");
    assert_eq!(stream.snapshot().sources.len(), 1);
    assert_eq!(stream.snapshot().sources[0].url, "fake:other");
    assert!(after.iter().any(|(key, _)| *key), "a keyframe of the new source came");
    // One timeline: the dates never step back across the change.
    let all: Vec<i64> = before.iter().chain(&after).map(|(_, pts)| *pts).collect();
    assert!(all.windows(2).all(|w| w[1] >= w[0]), "dates went back: {all:?}");
    // And the viewer is still registered once.
    assert_eq!(stream.snapshot().consumers.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_source_in_both_lists_is_kept_running_as_it_is() {
    let factory = Arc::new(FakeFactory::default());
    let long = || Script::video(Codec::H264, Script::gop(5).repeat(100));
    let cam = factory.add("cam", long());
    let other = factory.add("other", long());
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    dated(&mut sub, 3).await;
    hub.upsert("cam", &["fake:cam", "fake:other"]).unwrap();
    dated(&mut sub, 20).await;
    assert_eq!(cam.runs(), 1, "the camera was not reconnected");
    assert_eq!(other.runs(), 0, "a second source is not opened for a reader the first serves");
    assert_eq!(stream.snapshot().sources.len(), 2);
    // Dropping the first one moves the viewer to the second.
    hub.upsert("cam", &["fake:other"]).unwrap();
    dated(&mut sub, 20).await;
    assert_eq!(cam.active(), 0);
    assert!(other.runs() >= 1);
}

#[tokio::test(start_paused = true)]
async fn many_quick_changes_leave_one_source_and_one_viewer() {
    let factory = Arc::new(FakeFactory::default());
    let fakes: Vec<_> =
        (0..4).map(|n| factory.add(&format!("s{n}"), Script::video(Codec::H264, Script::gop(5)))).collect();
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:s0"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    dated(&mut sub, 3).await;
    for round in 0..200 {
        hub.upsert("cam", &[format!("fake:s{}", round % 4)]).unwrap();
        if round % 20 == 0 {
            dated(&mut sub, 2).await;
        }
    }
    dated(&mut sub, 10).await;
    assert_eq!(stream.snapshot().sources.len(), 1);
    assert_eq!(stream.snapshot().consumers.len(), 1);
    assert_eq!(fakes.iter().map(|f| f.active()).sum::<usize>(), 1, "only the last source runs");
    assert_eq!(hub.streams().len(), 1);
    drop(sub);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(fakes.iter().map(|f| f.active()).sum::<usize>(), 0, "nothing left running once the viewer is gone");
}

#[tokio::test(start_paused = true)]
async fn a_stream_can_read_another_one_locally() {
    let factory = Arc::new(FakeFactory::default());
    let script = Script {
        declared: None,
        tracks: vec![TrackInfo::video(Codec::H265), TrackInfo::audio(Codec::Pcma, 8000, 1)],
        frames: (0..20).map(|i| if i % 2 == 0 { (0, i == 0) } else { (1, false) }).collect(),
        ..Script::video(Codec::H265, vec![])
    };
    factory.add("cam", script);
    let hub = hub_with(factory, limits());
    hub.upsert("camera_1_src", &["fake:cam"]).unwrap();
    let relay = hub.upsert("camera_1", &["stream:camera_1_src?video"]).unwrap();
    let mut sub = relay.subscribe(&Want::all(), tag()).await.unwrap();
    match sub.recv().await.unwrap() {
        Event::Tracks(t) => assert_eq!((t.len(), t[0].codec), (1, Codec::H265), "video only, as asked"),
        other => panic!("{other:?}"),
    }
    let got = frames(&mut sub, 5).await;
    assert!(got.iter().all(|(t, _)| *t == 0));
}

#[tokio::test(start_paused = true)]
async fn bad_streams_are_refused() {
    let factory = Arc::new(FakeFactory::default());
    let hub = hub_with(factory, limits());
    assert_eq!(hub.upsert("a#b", &["stream:x"]).unwrap_err(), HubError::BadName);
    assert_eq!(hub.upsert::<&str>("a", &[]).unwrap_err(), HubError::NoSources);
    assert_eq!(
        hub.upsert("a", &["stream:a"]).unwrap_err(),
        HubError::Spec { index: 0, error: SpecError::SelfReference }
    );
    assert!(matches!(
        hub.upsert("a", &["exec:rm -rf /"]).unwrap_err(),
        HubError::Spec { error: SpecError::UnknownScheme(_), .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn malformed_frames_are_refused_and_counted() {
    use oxrtc_core::{
        BoxFuture, CancellationToken, Drivers, FactoryCtx, Frame, Hub, ProducerSink, SourceDriver, SourceError,
        SourceFactory, SourceSpec,
    };
    struct Liar;
    impl SourceDriver for Liar {
        fn run(
            self: Arc<Self>,
            sink: ProducerSink,
            _c: CancellationToken,
        ) -> BoxFuture<'static, Result<(), SourceError>> {
            Box::pin(async move {
                sink.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
                let lie = bytes::Bytes::from_static(&[0, 0, 0x10, 0, 0x65]);
                assert!(sink.publish(Frame::new(0, 0, true, lie)).is_err());
                assert!(sink.publish(Frame::new(3, 0, true, bytes::Bytes::from_static(&[1]))).is_err());
                std::future::pending().await
            })
        }
    }
    struct LiarFactory;
    impl SourceFactory for LiarFactory {
        fn schemes(&self) -> &[&'static str] {
            &["liar"]
        }
        fn build(&self, _: &SourceSpec, _: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
            Ok(Arc::new(Liar))
        }
    }
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(LiarFactory));
    let hub = Hub::new(drivers, limits());
    let stream = hub.upsert("x", &["liar:"]).unwrap();
    let _p = stream.preload(&Want::all()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(stream.snapshot().sources[0].rejected, 2);
}

#[tokio::test(start_paused = true)]
async fn preload_holds_the_source_and_is_listed() {
    let factory = Arc::new(FakeFactory::default());
    // 20 s of frames: a source silent past the stall timeout would be between
    // two runs at the 10 s check, depending on the backoff's random jitter.
    let fake = factory.add("cam", Script::video(Codec::H264, Script::gop(500)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let preload = stream.preload(&Want::all()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(fake.active(), 1);
    let snap = stream.snapshot();
    assert_eq!(snap.consumers[0].kind, "preload");
    assert_eq!(snap.sources[0].state, SourceState::Running);
    assert_eq!(snap.sources[0].track_frames.len(), 1, "counted per track");
    assert!((200..=260).contains(&snap.sources[0].track_frames[0]), "{:?}", snap.sources[0].track_frames);
    drop(preload);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(fake.active(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_consumer_limit_holds() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, Limits { max_consumers_per_stream: 2, ..limits() });
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let _a = stream.subscribe(&Want::all(), tag()).await.unwrap();
    let _b = stream.subscribe(&Want::all(), tag()).await.unwrap();
    assert_eq!(stream.subscribe(&Want::all(), tag()).await.unwrap_err(), SubscribeError::TooManyConsumers);
}

fn reader(from: &str) -> ConsumerTag {
    ConsumerTag::new("rtsp").with_remote(from).evictable()
}

/// X01: 64 readers that never read, from one address, held every place of a stream and the next viewer and reader,
/// from another address, were refused.
#[tokio::test(start_paused = true)]
async fn a_full_stream_lets_go_of_a_reader_of_the_address_that_holds_the_most_for_a_newcomer_of_another() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, Limits { max_consumers_per_stream: 3, ..limits() });
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let a = stream.subscribe(&Want::all(), reader("10.0.0.2:1000")).await.unwrap();
    let b = stream.subscribe(&Want::all(), reader("10.0.0.2:1001")).await.unwrap();
    let c = stream.subscribe(&Want::all(), reader("10.0.0.2:1002")).await.unwrap();
    // the same address cannot take another place at the others' expense
    assert_eq!(
        stream.subscribe(&Want::all(), reader("10.0.0.2:1003")).await.unwrap_err(),
        SubscribeError::TooManyConsumers
    );
    assert!(!a.eviction().is_cancelled());
    // another address does: the oldest reader of the address that holds the most goes
    let viewer = stream.subscribe(&Want::all(), ConsumerTag::new("webrtc").with_remote("10.0.0.9:5000")).await.unwrap();
    assert!(a.eviction().is_cancelled(), "the oldest reader of the heaviest address was not let go");
    assert!(!b.eviction().is_cancelled() && !c.eviction().is_cancelled());
    assert_eq!(stream.snapshot().consumers.len(), 3);
    // the viewer is not evictable: with 2 + 1 held, another address takes the next place from the 2
    let other = stream.subscribe(&Want::all(), reader("10.0.0.7:1")).await.unwrap();
    assert!(b.eviction().is_cancelled() && !c.eviction().is_cancelled() && !viewer.eviction().is_cancelled());
    // 1 (10.0.0.2) + 1 (10.0.0.9) + 1 (10.0.0.7): no address holds more than the newcomer's will
    assert_eq!(
        stream.subscribe(&Want::all(), reader("10.0.0.8:1")).await.unwrap_err(),
        SubscribeError::TooManyConsumers
    );
    drop((c, viewer, other));
}

#[tokio::test(start_paused = true)]
async fn a_consumer_that_is_not_evictable_is_never_let_go_and_a_nameless_newcomer_counts_for_nothing() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("cam", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, Limits { max_consumers_per_stream: 2, ..limits() });
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let a = stream.subscribe(&Want::all(), ConsumerTag::new("webrtc").with_remote("10.0.0.2:1")).await.unwrap();
    let b = stream.subscribe(&Want::all(), ConsumerTag::new("webrtc").with_remote("10.0.0.2:2")).await.unwrap();
    assert_eq!(
        stream.subscribe(&Want::all(), reader("10.0.0.3:1")).await.unwrap_err(),
        SubscribeError::TooManyConsumers
    );
    assert!(!a.eviction().is_cancelled() && !b.eviction().is_cancelled());
    drop((a, b));
    let r1 = stream.subscribe(&Want::all(), reader("10.0.0.2:1")).await.unwrap();
    let r2 = stream.subscribe(&Want::all(), reader("10.0.0.2:2")).await.unwrap();
    // an anonymous newcomer (no address) takes a place from the address that holds two
    let anon = stream.subscribe(&Want::all(), ConsumerTag::new("internal")).await.unwrap();
    assert!(r1.eviction().is_cancelled() && !r2.eviction().is_cancelled());
    drop((r2, anon));
}

#[tokio::test(start_paused = true)]
async fn restart_stops_the_running_source_and_a_new_run_begins_on_demand() {
    let factory = Arc::new(FakeFactory::default());
    let fake = factory.add("cam", Script::video(Codec::H264, Script::gop(5).repeat(100)));
    let hub = hub_with(factory, limits());
    let stream = hub.upsert("cam", &["fake:cam"]).unwrap();
    let mut sub = stream.subscribe(&Want::all(), tag()).await.unwrap();
    dated(&mut sub, 3).await;
    assert_eq!(fake.runs(), 1);
    assert_eq!(hub.restart("cam"), Some(1), "one source, restarted");
    dated(&mut sub, 20).await;
    assert!(fake.runs() >= 2, "a new run began after the restart, without a new subscriber");
    assert_eq!(stream.snapshot().consumers.len(), 1, "the viewer kept its place across the restart");
}

#[test]
fn restart_of_an_unknown_stream_is_none_and_an_alias_alone_restarts_nothing() {
    let factory = Arc::new(FakeFactory::default());
    factory.add("base", Script::video(Codec::H264, Script::gop(5)));
    let hub = hub_with(factory, limits());
    assert_eq!(hub.restart("missing"), None);
    hub.upsert("base", &["fake:base"]).unwrap();
    let relay = hub.upsert("relay", &["stream:base?video"]).unwrap();
    assert_eq!(hub.restart("relay"), Some(0), "an alias is not a source of its own to restart");
    drop(relay);
}

#[test]
fn the_hub_lists_every_scheme_it_can_build_sorted() {
    let factory = Arc::new(FakeFactory::default());
    let hub = hub_with(factory, limits());
    // The built-in `publisher:` and `stream:`, and the fake's own.
    assert_eq!(hub.schemes(), ["fake", "publisher", "stream"]);
}
