#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Mutex;
use std::time::Duration;

use bytes::Bytes;
use tokio::time::Instant;

use super::control::{Facts, MAX_FRAMES_PER_POLL, Verdict, decide};
use super::*;
use crate::channel::ProducerSink;
use crate::driver::{BoxFuture, SourceDriver};
use crate::frame::Frame;
use crate::gap::{GapError, GapFrame, GapRequest, GapRun};
use crate::limits::{Limits, LimitsCell};
use crate::slot::Offer;
use crate::spec::SourceSpec;
use crate::want::MediaWant;

const KEY: &[u8] = &[0, 0, 0, 2, 0x65, 0x88];

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A source that never runs, or never has a client (passive).
struct Idle(bool);

impl SourceDriver for Idle {
    fn passive(&self) -> bool {
        self.0
    }

    fn run(
        self: Arc<Self>,
        _sink: ProducerSink,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(std::future::pending())
    }
}

/// Makes slates of `burst` frames at the first poll, in the codecs it supports.
struct Maker {
    codecs: Vec<Codec>,
    burst: usize,
    requests: Mutex<Vec<GapRequest>>,
}

impl Maker {
    fn new(codecs: &[Codec], burst: usize) -> Arc<Self> {
        Arc::new(Self { codecs: codecs.to_vec(), burst, requests: Mutex::new(Vec::new()) })
    }
}

struct Burst {
    tracks: Vec<TrackInfo>,
    burst: usize,
}

impl GapRun for Burst {
    fn tracks(&self) -> Vec<TrackInfo> {
        self.tracks.clone()
    }

    fn poll(&mut self, _elapsed: Duration, out: &mut Vec<GapFrame>) {
        for i in 0..std::mem::take(&mut self.burst) {
            out.push(GapFrame { track: 0, pts: i as i64, keyframe: i == 0, data: Bytes::from_static(KEY) });
        }
    }

    fn next_due(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn update(&mut self, _cause: GapCause, _now: std::time::SystemTime) {}
}

impl GapMaker for Maker {
    fn supports(&self, codec: Codec) -> bool {
        self.codecs.contains(&codec)
    }

    fn open(&self, request: &GapRequest) -> Result<Box<dyn GapRun>, GapError> {
        self.requests.lock().unwrap().push(request.clone());
        Ok(Box::new(Burst { tracks: request.shape.clone(), burst: self.burst }))
    }
}

fn slot(passive: bool, hub: &Arc<GapHub>) -> Arc<Slot> {
    let limits = LimitsCell::new(Limits::default());
    let slot = Slot::new(SourceSpec::parse("fake:x").unwrap(), Arc::new(Idle(passive)), &limits, Instant::now());
    slot.bind_gap(GapLink::new(hub.clone(), "s"));
    slot
}

fn config(connect_ms: u64) -> GapConfig {
    GapConfig { connect: ms(connect_ms), after: ms(500), min_slate: Duration::ZERO, ..GapConfig::default() }
}

fn facts(epoch: Instant) -> Facts {
    let slot = slot(false, &Arc::default());
    let mut facts = Facts::new(&slot, epoch);
    facts.known_failing = false;
    facts
}

// decide: the thresholds

#[test]
fn never_delivered_waits_for_connect_and_a_known_failing_source_for_after() {
    let epoch = Instant::now();
    let mut f = facts(epoch);
    let cfg = config(2000);
    assert_eq!(decide(&f, &cfg, ms(2000), epoch + ms(1999)), Verdict::Wait(Some(epoch + ms(2000))));
    assert_eq!(decide(&f, &cfg, ms(2000), epoch + ms(2000)), Verdict::Away(epoch));
    f.known_failing = true;
    assert_eq!(decide(&f, &cfg, ms(2000), epoch + ms(499)), Verdict::Wait(Some(epoch + ms(500))));
    assert_eq!(decide(&f, &cfg, ms(2000), epoch + ms(500)), Verdict::Away(epoch));
}

#[test]
fn a_failure_in_the_connect_window_does_not_shorten_it() {
    let epoch = Instant::now();
    let mut f = facts(epoch);
    f.down_since = Some(epoch + ms(10));
    assert_eq!(decide(&f, &config(2000), ms(2000), epoch + ms(600)), Verdict::Wait(Some(epoch + ms(2000))));
}

#[test]
fn a_delivering_source_is_away_after_after_from_its_failure_or_after_quiet_from_its_last_frame() {
    let epoch = Instant::now();
    let mut f = facts(epoch);
    f.last_good = Some(epoch + ms(100));
    let cfg = config(2000);
    assert_eq!(decide(&f, &cfg, ms(1000), epoch + ms(1099)), Verdict::Wait(Some(epoch + ms(1100))));
    assert_eq!(decide(&f, &cfg, ms(1000), epoch + ms(1100)), Verdict::Away(epoch + ms(100)));
    f.down_since = Some(epoch + ms(300));
    assert_eq!(decide(&f, &cfg, ms(1000), epoch + ms(799)), Verdict::Wait(Some(epoch + ms(800))));
    assert_eq!(decide(&f, &cfg, ms(1000), epoch + ms(800)), Verdict::Away(epoch + ms(100)));
}

#[test]
fn a_source_that_cannot_be_retried_and_a_forced_slate_are_away_at_once() {
    let epoch = Instant::now();
    let mut f = facts(epoch);
    f.fatal = true;
    assert_eq!(decide(&f, &config(2000), ms(2000), epoch), Verdict::Away(epoch));
    f.fatal = false;
    f.forced = true;
    f.last_good = Some(epoch);
    assert!(matches!(decide(&f, &config(2000), ms(2000), epoch), Verdict::Away(_)));
    assert_eq!(f.cause(), GapCause::Forced);
}

#[test]
fn the_cause_is_the_last_errors_else_connecting_before_a_delivery_and_away_after() {
    let epoch = Instant::now();
    let mut f = facts(epoch);
    assert_eq!(f.cause(), GapCause::Connecting);
    f.last_good = Some(epoch);
    assert_eq!(f.cause(), GapCause::Away);
    f.cause = Some(GapCause::Refused);
    assert_eq!(f.cause(), GapCause::Refused);
}

#[test]
fn an_error_gives_its_cause() {
    assert_eq!(cause_of(&SourceError::Auth), GapCause::Refused);
    assert_eq!(cause_of(&SourceError::Unsupported("x".into())), GapCause::Failed);
    assert_eq!(cause_of(&SourceError::Declined("x".into())), GapCause::Failed);
    for away in [SourceError::Ended, SourceError::Stalled, SourceError::NoMedia, SourceError::Unreachable("x".into())] {
        assert_eq!(cause_of(&away), GapCause::Away);
    }
}

// the shape

fn h265_with_sound() -> Vec<TrackInfo> {
    vec![TrackInfo::video(Codec::H265), TrackInfo::audio(Codec::Opus, 48_000, 2)]
}

#[test]
fn the_shape_is_h264_alone_when_nothing_says_otherwise() {
    let hub: Arc<GapHub> = Arc::default();
    let maker = Maker::new(&[Codec::H264, Codec::Opus], 1);
    assert_eq!(shape(&slot(false, &hub), &config(0), maker.as_ref()), vec![TrackInfo::video(Codec::H264)]);
}

#[test]
fn the_last_list_the_source_announced_is_the_shape_and_survives_a_reset() {
    let hub: Arc<GapHub> = Arc::default();
    let slot = slot(false, &hub);
    let maker = Maker::new(&[Codec::H265, Codec::Opus], 1);
    slot.channel.set_tracks(h265_with_sound()).unwrap();
    slot.channel.reset();
    assert_eq!(shape(&slot, &config(0), maker.as_ref()), h265_with_sound());
}

#[test]
fn what_the_maker_cannot_make_is_replaced_for_a_picture_and_dropped_for_a_sound() {
    let hub: Arc<GapHub> = Arc::default();
    let slot = slot(false, &hub);
    slot.channel.set_tracks(h265_with_sound()).unwrap();
    let h264_only = Maker::new(&[Codec::H264], 1);
    assert_eq!(shape(&slot, &config(0), h264_only.as_ref()), vec![TrackInfo::video(Codec::H264)]);
    let mut jpeg = config(0);
    jpeg.codec = Some(Codec::Jpeg);
    let both = Maker::new(&[Codec::H264, Codec::Jpeg], 1);
    assert_eq!(shape(&slot, &jpeg, both.as_ref()), vec![TrackInfo::video(Codec::Jpeg)]);
    let sound_only = Maker::new(&[Codec::Opus], 1);
    assert!(shape(&slot, &config(0), sound_only.as_ref()).len() == 1, "the sound alone");
    assert!(shape(&slot, &config(0), Maker::new(&[], 1).as_ref()).is_empty(), "nothing to make");
}

#[test]
fn configured_tracks_come_first() {
    let hub: Arc<GapHub> = Arc::default();
    let slot = slot(false, &hub);
    slot.channel.set_tracks(h265_with_sound()).unwrap();
    let mut cfg = config(0);
    cfg.tracks = Some(vec![TrackInfo::audio(Codec::Opus, 16_000, 1)]);
    let maker = Maker::new(&[Codec::H264, Codec::Opus], 1);
    assert_eq!(shape(&slot, &cfg, maker.as_ref()), vec![TrackInfo::audio(Codec::Opus, 16_000, 1)]);
}

#[test]
fn a_viewer_asking_before_the_source_spoke_is_answered_only_by_a_shape_the_slate_is_sure_of() {
    let hub: Arc<GapHub> = Arc::default();
    let slot = slot(false, &hub);
    hub.set_maker(Maker::new(&[Codec::H264, Codec::H265], 1));
    let any = MediaWant::Any;
    assert_eq!(slot.offers(MediaKind::Video, &any), Offer::Unknown, "no slate configured");
    hub.set("s", Some(config(0))).unwrap();
    assert_eq!(slot.offers(MediaKind::Video, &any), Offer::Unknown, "the default shape is a guess");
    slot.channel.set_tracks(vec![TrackInfo::video(Codec::H265)]).unwrap();
    slot.channel.reset();
    assert_eq!(slot.offers(MediaKind::Video, &any), Offer::Yes);
    assert_eq!(slot.offers(MediaKind::Audio, &any), Offer::Unknown, "never No: the camera may have grown a sound");
}

// the task

#[tokio::test(start_paused = true)]
async fn a_generator_that_floods_one_poll_is_cut_at_the_bound() {
    let hub: Arc<GapHub> = Arc::default();
    let slot = slot(true, &hub);
    hub.set_maker(Maker::new(&[Codec::H264], 5000));
    hub.set("s", Some(config(0))).unwrap();
    let _guard = slot.acquire();
    tokio::time::sleep(ms(50)).await;
    assert!(slot.channel.gap_active());
    let published = slot.channel.counters.gap_frames.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(published, MAX_FRAMES_PER_POLL as u64);
}

#[tokio::test(start_paused = true)]
async fn a_passive_slot_is_away_until_a_client_holds_it_and_again_after_it_leaves() {
    let hub: Arc<GapHub> = Arc::default();
    let slot = slot(true, &hub);
    let maker = Maker::new(&[Codec::H264], 1);
    hub.set_maker(maker.clone());
    hub.set("s", Some(config(200))).unwrap();
    let _guard = slot.acquire();
    tokio::time::sleep(ms(150)).await;
    assert!(!slot.channel.gap_active(), "within connect");
    tokio::time::sleep(ms(100)).await;
    assert!(slot.channel.gap_active());
    assert_eq!(maker.requests.lock().unwrap()[0].cause, GapCause::Connecting);
    // A client arrives and publishes: the channel cuts over at its keyframe.
    slot.set_present(true);
    slot.channel.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    slot.channel.publish(Frame::new(0, 0, true, Bytes::from_static(KEY))).unwrap();
    tokio::time::sleep(ms(1100)).await;
    assert!(!slot.channel.gap_active());
    assert_eq!(hub.running(), 0, "the generator was given back");
    // It leaves: the slate is back after `after`.
    slot.set_present(false);
    tokio::time::sleep(ms(400)).await;
    assert!(!slot.channel.gap_active());
    tokio::time::sleep(ms(200)).await;
    assert!(slot.channel.gap_active());
    assert_eq!(maker.requests.lock().unwrap()[1].cause, GapCause::Away);
}

#[tokio::test(start_paused = true)]
async fn the_maintenance_slate_runs_at_once_and_ends_when_it_is_lifted() {
    let hub: Arc<GapHub> = Arc::default();
    let slot = slot(true, &hub);
    let maker = Maker::new(&[Codec::H264], 1);
    hub.set_maker(maker.clone());
    hub.set("s", Some(config(60_000))).unwrap();
    let _guard = slot.acquire();
    tokio::time::sleep(ms(100)).await;
    assert!(!slot.channel.gap_active());
    slot.set_forced(true);
    tokio::time::sleep(ms(10)).await;
    assert!(slot.channel.gap_active());
    assert_eq!(maker.requests.lock().unwrap()[0].cause, GapCause::Forced);
    slot.set_forced(false);
    tokio::time::sleep(ms(10)).await;
    assert!(!slot.channel.gap_active(), "lifted, and the source is not away");
    assert_eq!(hub.running(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_slates_of_a_hub_are_bounded_and_a_stream_beyond_the_bound_is_refused() {
    let hub: Arc<GapHub> = Arc::default();
    for n in 0..MAX_CONFIGURED {
        hub.set(&format!("s{n}"), Some(config(0))).unwrap();
    }
    assert!(hub.set("one-more", Some(config(0))).is_err());
    assert!(hub.set("s0", Some(config(1))).is_ok(), "a stream that has one may change it");
    assert!(hub.set("s1", None).is_ok());
    assert!(hub.set("one-more", Some(config(0))).is_ok(), "a place was given back");
}

#[test]
fn a_change_of_shape_is_told_once_however_many_outages_repeat_it() {
    let gap = SlotGap::default();
    let (h264, h265) = (vec![TrackInfo::video(Codec::H264)], vec![TrackInfo::video(Codec::H265)]);
    assert_eq!(gap.shape_change(&h264, &h264), None, "the same shape says nothing");
    assert_eq!(gap.shape_change(&h264, &h265).as_deref(), Some("h264 -> h265"));
    assert_eq!(gap.shape_change(&h264, &h265), None, "the next outage does not repeat it");
    let with_sound = vec![TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Aac, 48_000, 2)];
    assert_eq!(gap.shape_change(&with_sound, &h264).as_deref(), Some("h264 + aac -> h264"));
    assert_eq!(
        gap.shape_change(&h264, &h265).as_deref(),
        Some("h264 -> h265"),
        "a different change in between is told"
    );
}

#[test]
fn a_size_the_parameters_carry_is_in_the_words_of_the_log() {
    let gap = SlotGap::default();
    let vp8 = |w, h| vec![TrackInfo::video(Codec::Vp8).with_params(CodecParams::vp8(w, h).unwrap())];
    assert_eq!(gap.shape_change(&vp8(1280, 720), &vp8(640, 480)), None, "the codec and clock are the same");
    let h264 = vec![TrackInfo::video(Codec::H264)];
    assert_eq!(gap.shape_change(&h264, &vp8(640, 480)).as_deref(), Some("h264 -> vp8 640x480"));
}
