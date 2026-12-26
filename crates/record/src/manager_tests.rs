#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::time::Duration;

use oxrtc_core::queue::ConsumerClass;
use oxrtc_core::{Codec, CodecParams, Limits, TrackInfo};
use oxrtc_mp4::fuzzing::{H264_PPS, H264_SPS, hex};

use super::*;
use crate::memory::Memory;
use crate::section::RecordOverrides;
use crate::sink::EndReason;

/// The core's scripted sources.
#[path = "../../core/tests/common/mod.rs"]
mod common;

use common::{FakeFactory, Script, hub_with, limits};

/// A camera that sends H.264, a keyframe every five frames of 40 ms.
fn camera() -> Script {
    let frames = (0..5000).map(|i| (0, i % 5 == 0)).collect();
    let mut script = Script::video(Codec::H264, frames);
    script.tracks =
        vec![TrackInfo::video(Codec::H264).with_params(CodecParams::H264 { sps: hex(H264_SPS), pps: hex(H264_PPS) })];
    script
}

fn quick() -> Pauses {
    Pauses {
        idle: Duration::from_millis(600),
        slack: Duration::from_millis(100),
        retry: Duration::from_millis(100),
        retry_max: Duration::from_millis(200),
        healthy: Duration::from_secs(60),
    }
}

/// `record:` enabled for `entries`, parts of 200 ms, segments of 1 s.
fn section(entries: &[&str]) -> RecordSection {
    let mut section = RecordSection { enabled: true, ..RecordSection::default() };
    section.settings.part = Duration::from_millis(200);
    section.settings.segment = Duration::from_secs(1);
    for entry in entries {
        section.streams.insert(entry, Some(RecordOverrides::default())).unwrap();
    }
    section
}

struct Setup {
    factory: Arc<FakeFactory>,
    hub: Arc<Hub>,
    memory: Memory,
    manager: Arc<Manager>,
}

fn setup_with(section: RecordSection, limits: Limits) -> Setup {
    let factory = Arc::new(FakeFactory::default());
    let hub = hub_with(factory.clone(), limits);
    let memory = Memory::default();
    let manager = Manager::with_pauses(section, Arc::new(memory.clone()), quick());
    Setup { factory, hub, memory, manager }
}

fn setup(entries: &[&str]) -> Setup {
    setup_with(section(entries), limits())
}

impl Setup {
    fn add(&self, name: &str, script: Script) -> Arc<common::Fake> {
        let fake = self.factory.add(name, script);
        self.hub.upsert(name, &[format!("fake:{name}")]).unwrap();
        fake
    }

    fn reconcile(&self) {
        let section = self.manager.section();
        self.manager.reconcile(&self.hub, &section);
    }

    fn status(&self, name: &str) -> Option<Status> {
        self.manager.status().into_iter().find(|s| s.stream == name)
    }

    fn state(&self, name: &str) -> Option<State> {
        self.status(name).map(|s| s.state)
    }

    fn closed(&self, name: &str) -> Vec<crate::memory::Recorded> {
        self.memory.segments().into_iter().filter(|s| s.stream == name && s.end.is_some()).collect()
    }

    /// The recorders listed as consumers of `name`.
    fn consumers(&self, name: &str) -> Vec<(String, Option<String>, ConsumerClass)> {
        let snapshot = self.hub.get(name).unwrap().snapshot();
        snapshot.consumers.into_iter().map(|c| (c.kind, c.remote, c.class)).collect()
    }
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("not within 10 s: {what}");
}

#[tokio::test]
async fn a_selected_stream_is_recorded_into_segments_and_listed_as_a_consumer() {
    let s = setup(&["cam"]);
    s.add("cam", camera());
    s.add("other", camera());
    s.manager.start(&s.hub);
    until("two segments", || s.closed("cam").len() >= 2).await;
    assert_eq!(s.consumers("cam"), [("record".to_owned(), Some("record".to_owned()), ConsumerClass::Recorder)]);
    assert!(s.consumers("other").is_empty(), "not selected");
    let segments = s.closed("cam");
    assert_eq!(segments[0].end.unwrap().reason, EndReason::Rotation);
    assert_eq!((segments[0].start.number, segments[1].start.number), (0, 1));
    assert_eq!(segments[0].start.run, segments[1].start.run);
    assert!(segments[0].parts.len() >= 4, "{} parts of 200 ms in 1 s", segments[0].parts.len());
    let status = s.status("cam").unwrap();
    assert_eq!(status.state, State::Recording);
    assert!(status.segments >= 2 && status.bytes > 0, "{status:?}");
    let stats = s.manager.stats();
    assert_eq!((stats.recorders, stats.recording), (1, 1));
    assert!(stats.parts >= status.parts);
    s.manager.shutdown().await;
    let last = s.memory.segments().pop().unwrap();
    assert_eq!(last.end.unwrap().reason, EndReason::Stopped, "a stop closes the segment");
    assert!(s.consumers("cam").is_empty());
}

#[tokio::test]
async fn a_stream_added_changed_and_removed_starts_replaces_and_stops_its_recorder() {
    let s = setup(&["~^cam"]);
    s.manager.start(&s.hub);
    s.add("cam_door", camera());
    s.manager.wake();
    until("recording", || s.state("cam_door") == Some(State::Recording)).await;
    // Other sources: a new recorder, and the old one's segment closed first.
    let second = s.factory.add("second", camera());
    s.hub.upsert("cam_door", &["fake:second"]).unwrap();
    s.manager.wake();
    until("the new source recorded", || second.runs() == 1 && s.closed("cam_door").len() == 1).await;
    assert_eq!(s.closed("cam_door")[0].end.unwrap().reason, EndReason::Stopped);
    until("recording again", || s.memory.segments().len() == 2).await;
    assert_ne!(s.memory.segments()[0].start.run, s.memory.segments()[1].start.run);
    // Removed: its recorder stops and nothing is listed.
    s.hub.remove("cam_door");
    s.manager.wake();
    until("gone", || s.manager.status().is_empty()).await;
    s.manager.shutdown().await;
}

#[tokio::test]
async fn nothing_is_recorded_unless_enabled_and_a_new_section_applies() {
    let mut off = section(&["*"]);
    off.enabled = false;
    let s = setup_with(off, limits());
    s.add("cam", camera());
    s.manager.start(&s.hub);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(s.manager.status().is_empty());
    assert!(s.consumers("cam").is_empty());
    s.manager.configure(section(&["*"]));
    until("recording", || s.state("cam") == Some(State::Recording)).await;
    s.manager.configure(section(&[]));
    until("stopped", || s.consumers("cam").is_empty()).await;
    s.manager.shutdown().await;
}

#[tokio::test]
async fn any_leaves_out_a_stream_made_from_others_unless_it_is_named() {
    let s = setup(&["*"]);
    s.add("cam", camera());
    let mut relay = camera();
    relay.local = true;
    s.add("relay", relay);
    s.hub.upsert("view", &["stream:cam?video"]).unwrap();
    s.reconcile();
    assert_eq!(s.manager.status().iter().map(|s| s.stream.as_str()).collect::<Vec<_>>(), ["cam"]);
    s.manager.configure(section(&["*", "~^rel", "view"]));
    s.reconcile();
    assert_eq!(s.manager.status().iter().map(|s| s.stream.as_str()).collect::<Vec<_>>(), ["cam", "relay", "view"]);
    s.manager.shutdown().await;
}

#[tokio::test]
async fn max_streams_recorders_run_at_once_and_the_rest_are_listed_as_refused() {
    let bounded = section(&["*"]);
    assert_eq!(bounded.max_streams, 64, "the default");
    let s = setup_with(bounded, limits());
    for index in 0..70 {
        s.add(&format!("cam{index:02}"), camera());
    }
    s.reconcile();
    let status = s.manager.status();
    assert_eq!(status.len(), 70);
    assert_eq!(s.manager.stats().recorders, 64);
    assert_eq!(s.manager.stats().refused, 6);
    assert!(status[64..].iter().all(|s| s.state == State::Refused), "the last in order wait");
    // A recorder that runs keeps its place when a stream before it appears.
    s.add("a_new_one", camera());
    s.reconcile();
    assert_eq!(s.state("a_new_one"), Some(State::Refused));
    // A place that frees is taken.
    s.hub.remove("cam00");
    s.reconcile();
    assert_eq!(s.state("a_new_one"), Some(State::Starting));
    s.manager.shutdown().await;
}

#[tokio::test]
async fn a_named_stream_that_does_not_exist_is_listed_as_waiting() {
    let s = setup(&["later"]);
    s.reconcile();
    let status = s.status("later").unwrap();
    assert_eq!((status.state, status.last_error.as_deref()), (State::Waiting, Some("no such stream")));
    s.add("later", camera());
    s.reconcile();
    until("recording", || s.state("later") == Some(State::Recording)).await;
    s.manager.shutdown().await;
}

#[tokio::test]
async fn a_source_that_fails_is_asked_again_after_a_pause() {
    let s = setup(&["cam"]);
    let fake = s.add("cam", camera());
    fake.set_down(true);
    s.manager.start(&s.hub);
    until("restarts", || s.status("cam").is_some_and(|s| s.restarts >= 2)).await;
    assert!(s.status("cam").unwrap().last_error.is_some());
    assert!(s.memory.segments().is_empty());
    fake.set_down(false);
    until("recording", || s.state("cam") == Some(State::Recording)).await;
    s.manager.shutdown().await;
}

#[tokio::test]
async fn a_silent_source_has_its_segment_closed_and_the_next_one_is_a_new_run() {
    let s = setup(&["cam"]);
    let mut script = camera();
    // 1.5 s without a frame, past the 600 ms the tests close a segment after.
    script.pause_at = Some((12, Duration::from_millis(1500)));
    s.add("cam", script);
    s.manager.start(&s.hub);
    until("closed while silent", || s.closed("cam").len() == 1 && s.state("cam") == Some(State::Waiting)).await;
    assert_eq!(s.closed("cam")[0].end.unwrap().reason, EndReason::Idle);
    until("recording again", || s.memory.segments().len() >= 2).await;
    let segments = s.memory.segments();
    assert_ne!(segments[0].start.run, segments[1].start.run);
    assert_eq!(segments[1].start.number, 0);
    s.manager.shutdown().await;
}

#[tokio::test]
async fn a_sink_that_fails_is_retried_with_the_camera_still_read() {
    let s = setup(&["cam"]);
    let fake = s.add("cam", camera());
    s.manager.start(&s.hub);
    until("recording", || s.state("cam") == Some(State::Recording)).await;
    s.memory.fail(true);
    until("errors", || s.status("cam").is_some_and(|s| s.errors >= 2)).await;
    let status = s.status("cam").unwrap();
    assert_eq!(status.last_error.as_deref(), Some("the disk failed"));
    assert!(s.memory.segments().iter().any(|s| s.abandoned));
    let before = s.memory.segments().len();
    s.memory.fail(false);
    until("recording again", || s.memory.segments().len() > before && s.state("cam") == Some(State::Recording)).await;
    assert_eq!(fake.runs(), 1, "the source was never stopped");
    assert_eq!(s.status("cam").unwrap().restarts, 0);
    s.manager.shutdown().await;
}

#[tokio::test]
async fn a_recorder_that_cannot_keep_up_takes_a_hole_instead_of_memory() {
    // A queue of 256 bytes, and a disk that takes half a second a part.
    let mut tight = limits();
    tight.recorder_queue.max_bytes = 256;
    let s = setup_with(section(&["cam"]), tight);
    s.memory.delay(Duration::from_millis(500));
    let mut script = camera();
    script.interval = Duration::from_millis(5);
    s.add("cam", script);
    s.manager.start(&s.hub);
    until("a hole", || s.status("cam").is_some_and(|s| s.holes >= 1)).await;
    until("a segment after it", || s.closed("cam").iter().any(|s| s.end.unwrap().reason == EndReason::Lost)).await;
    until("a new run", || {
        let segments = s.memory.segments();
        segments.iter().any(|segment| segment.start.run != segments[0].start.run)
    })
    .await;
    s.manager.shutdown().await;
}

#[tokio::test]
async fn a_stream_with_nothing_that_can_be_written_says_so() {
    let s = setup(&["cam"]);
    s.add("cam", Script::video(Codec::Jpeg, Script::gop(500)));
    s.manager.start(&s.hub);
    until("unsupported", || s.state("cam") == Some(State::Unsupported)).await;
    assert_eq!(s.status("cam").unwrap().skipped, ["jpeg"]);
    assert!(s.memory.segments().is_empty());
    s.manager.shutdown().await;
}

#[tokio::test]
async fn nothing_starts_after_a_shutdown() {
    let s = setup(&["cam"]);
    s.add("cam", camera());
    s.manager.shutdown().await;
    s.reconcile();
    assert!(s.manager.status().is_empty());
}
