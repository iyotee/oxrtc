#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::time::Duration;

use bytes::Bytes;
use proptest::prelude::*;

use super::*;
use crate::channel::Attachment;
use crate::limits::Limits;
use crate::media::Codec;
use crate::queue::{ConsumerClass, ConsumerQueue};

/// The marks a test frame carries as its last byte: whose frame it is.
pub(super) const SLATE: u8 = 0xAA;
pub(super) const LIVE: u8 = 0xBB;

pub(super) fn h264(key: bool, mark: u8) -> Bytes {
    // One NAL unit behind its length: 4 + 1 + 3 bytes, the last one the mark.
    Bytes::from(vec![0, 0, 0, 4, if key { 0x65 } else { 0x41 }, 0x88, 0x88, mark])
}

pub(super) fn aac(mark: u8) -> Bytes {
    Bytes::from(vec![0x21, 0x10, 0x04, mark])
}

pub(super) fn video() -> TrackInfo {
    TrackInfo::video(Codec::H264)
}

pub(super) fn sound() -> TrackInfo {
    TrackInfo::audio(Codec::Aac, 48_000, 2)
}

pub(super) fn channel() -> Arc<Channel> {
    Channel::new(&Limits::default(), Instant::now(), "rtsp://cam/1".into())
}

pub(super) fn attach(channel: &Channel) -> Attachment {
    channel.attach(Limits::default().queue_budget(ConsumerClass::Live), None)
}

/// What a consumer read, in the words of the tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Seen {
    /// The track list: its kinds ('v' or 'a').
    Tracks(String),
    /// A frame: track, keyframe, the mark, the time.
    Frame(u8, bool, u8, i64),
    Discontinuity,
}

pub(super) async fn read(queue: &ConsumerQueue) -> Vec<Seen> {
    let mut seen = Vec::new();
    while let Ok(Some(item)) = tokio::time::timeout(Duration::from_millis(1), queue.recv()).await {
        seen.push(match item {
            Err(_) => Seen::Discontinuity,
            Ok(Item::Tracks(tracks)) => {
                Seen::Tracks(tracks.iter().map(|t| if t.kind == MediaKind::Video { 'v' } else { 'a' }).collect())
            }
            Ok(Item::Frame(frame)) => Seen::Frame(frame.track, frame.keyframe, *frame.data.last().unwrap(), frame.pts),
            Ok(Item::Discontinuity) => Seen::Discontinuity,
        });
    }
    seen
}

pub(super) fn slate_frame(track: u8, pts: i64, key: bool) -> Frame {
    Frame::new(track, pts, key, if track == 0 { h264(key, SLATE) } else { aac(SLATE) })
}

pub(super) fn live_frame(track: u8, pts: i64, key: bool) -> Frame {
    Frame::new(track, pts, key, if track == 0 { h264(key, LIVE) } else { aac(LIVE) })
}

/// The reading without its times, which the timeline decides.
pub(super) fn untimed(seen: &[Seen]) -> Vec<Seen> {
    seen.iter()
        .map(|s| match s {
            Seen::Frame(track, key, mark, _) => Seen::Frame(*track, *key, *mark, 0),
            other => other.clone(),
        })
        .collect()
}

pub(super) fn marks(seen: &[Seen]) -> Vec<u8> {
    seen.iter().filter_map(|s| if let Seen::Frame(_, _, mark, _) = s { Some(*mark) } else { None }).collect()
}

#[tokio::test(start_paused = true)]
async fn slate_frames_reach_a_consumer_in_order_from_a_keyframe() {
    let channel = channel();
    let (tracks, _, queue) = attach(&channel);
    assert!(tracks.is_none());
    channel.gap_begin(vec![video()]).unwrap();
    for n in 0..4 {
        assert!(channel.gap_publish(slate_frame(0, n * 9000, n == 0)).unwrap());
    }
    let seen = read(&queue).await;
    assert_eq!(seen[0], Seen::Tracks("v".into()));
    let times: Vec<i64> = seen[1..].iter().map(|s| if let Seen::Frame(_, _, _, t) = s { *t } else { -1 }).collect();
    assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
    assert_eq!(seen[1], Seen::Frame(0, true, SLATE, times[0]));
    assert_eq!(seen.len(), 5);
}

#[tokio::test(start_paused = true)]
async fn a_slate_never_counts_as_the_sources_frames() {
    let channel = channel();
    channel.gap_begin(vec![video(), sound()]).unwrap();
    for n in 0..30 {
        channel.gap_publish(slate_frame(0, n * 9000, n % 10 == 0)).unwrap();
        channel.gap_publish(slate_frame(1, n * 1024, true)).unwrap();
        tokio::time::advance(Duration::from_millis(100)).await;
    }
    assert!(channel.last_frame().is_none(), "the watchdog would see a healthy source");
    assert_eq!(channel.counters.frames.load(Ordering::Relaxed), 0);
    assert_eq!(channel.counters.bytes.load(Ordering::Relaxed), 0);
    assert_eq!(channel.counters.rejected.load(Ordering::Relaxed), 0);
    assert_eq!(channel.counters.gap_frames.load(Ordering::Relaxed), 60);
    assert_eq!(channel.counters.gap_runs.load(Ordering::Relaxed), 1);
    assert!(channel.picture_interval().is_none() && channel.picture_rate_interval().is_none());
    assert_eq!(channel.track_frames(), vec![0, 0]);
    assert_eq!(channel.keyframe_lateness(), Duration::ZERO);
    assert_eq!(channel.silence_after(Duration::from_secs(2), Duration::from_secs(20)).1, None);
}

#[tokio::test(start_paused = true)]
async fn a_source_that_delivers_during_a_slate_is_alive_to_the_watchdog_but_its_waiting_frames_are_not_delivered() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video()]).unwrap();
    read(&queue).await;
    channel.set_tracks(vec![video()]).unwrap();
    assert!(channel.last_frame().is_none(), "tracks alone are not a frame");
    channel.publish(live_frame(0, 0, false)).unwrap();
    assert!(channel.last_frame().is_some());
    assert_eq!(channel.counters.frames.load(Ordering::Relaxed), 0, "nothing was delivered");
    assert_eq!(read(&queue).await, vec![]);
}

#[tokio::test(start_paused = true)]
async fn a_late_consumer_is_given_the_slate_group_first() {
    let channel = channel();
    channel.gap_begin(vec![video()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    channel.gap_publish(slate_frame(0, 9000, false)).unwrap();
    let (tracks, group, _queue) = attach(&channel);
    assert_eq!(tracks.unwrap().len(), 1);
    assert_eq!(group.len(), 2);
    assert!(group[0].keyframe && *group[0].data.last().unwrap() == SLATE);
}

#[tokio::test(start_paused = true)]
async fn the_cutover_is_at_the_first_video_keyframe_with_no_duplicate_and_no_lost_keyframe() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.publish(live_frame(0, 0, true)).unwrap_err(); // no tracks yet
    channel.set_tracks(vec![video(), sound()]).unwrap();
    channel.publish(live_frame(0, 0, true)).unwrap();
    assert_eq!(read(&queue).await.len(), 2, "tracks and the keyframe");
    // the source drops: the slate begins
    channel.gap_begin(vec![video()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    assert_eq!(untimed(&read(&queue).await), vec![Seen::Tracks("v".into()), Seen::Frame(0, true, SLATE, 0)]);
    // the source comes back: its tracks are held, its picture before a keyframe is dropped
    channel.reset();
    assert!(channel.gap_active(), "reset keeps the slate");
    channel.set_tracks(vec![video(), sound()]).unwrap();
    channel.publish(live_frame(0, 0, false)).unwrap();
    channel.publish(live_frame(1, 0, true)).unwrap(); // sound, held
    assert_eq!(read(&queue).await, vec![]);
    assert!(channel.last_frame().is_some(), "the source is delivering, the watchdog must see it");
    channel.publish(live_frame(0, 3600, true)).unwrap();
    channel.gap_publish(slate_frame(0, 9000, false)).unwrap_or(false);
    channel.publish(live_frame(0, 7200, false)).unwrap();
    let seen = read(&queue).await;
    assert_eq!(seen[0], Seen::Tracks("va".into()));
    assert_eq!(marks(&seen), vec![LIVE, LIVE, LIVE], "{seen:?}");
    assert!(matches!(seen[1], Seen::Frame(1, _, LIVE, _)), "the held sound, then the keyframe: {seen:?}");
    assert!(matches!(seen[2], Seen::Frame(0, true, LIVE, _)));
    assert!(!channel.gap_active());
    assert!(channel.last_frame().is_some());
}

#[tokio::test(start_paused = true)]
async fn a_driver_without_video_cuts_over_at_its_first_frame() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video(), sound()]).unwrap();
    channel.set_tracks(vec![sound()]).unwrap();
    assert_eq!(read(&queue).await, vec![Seen::Tracks("va".into())]);
    channel.publish(live_frame(0, 0, true)).unwrap();
    let seen = read(&queue).await;
    assert_eq!(seen[0], Seen::Tracks("a".into()));
    assert!(matches!(seen[1], Seen::Frame(0, true, LIVE, _)));
    assert!(!channel.gap_active());
}

#[tokio::test(start_paused = true)]
async fn a_driver_that_never_sends_a_keyframe_is_cut_over_after_three_seconds_with_a_discontinuity() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    channel.gap_begin(vec![video()]).unwrap();
    channel.set_tracks(vec![video()]).unwrap();
    channel.publish(live_frame(0, 0, false)).unwrap();
    tokio::time::advance(Duration::from_millis(2_900)).await;
    channel.publish(live_frame(0, 3600, false)).unwrap();
    assert!(channel.gap_active(), "not before 3 s");
    tokio::time::advance(Duration::from_millis(200)).await;
    channel.publish(live_frame(0, 7200, false)).unwrap();
    assert!(!channel.gap_active());
    let seen = read(&queue).await;
    assert_eq!(seen[1], Seen::Tracks("v".into()), "{seen:?}");
    assert_eq!(seen[2], Seen::Discontinuity);
    assert!(matches!(seen[3], Seen::Frame(0, false, LIVE, _)));
}

#[tokio::test(start_paused = true)]
async fn the_sound_held_for_a_cutover_is_bounded_in_bytes_in_age_and_in_lead() {
    let channel = channel();
    channel.gap_begin(vec![video(), sound()]).unwrap();
    channel.set_tracks(vec![video(), sound()]).unwrap();
    for _ in 0..29 {
        channel.publish(live_frame(1, 0, true)).unwrap();
        tokio::time::advance(Duration::from_millis(100)).await;
    }
    {
        let inner = channel.lock();
        let gap = inner.gap.as_ref().unwrap();
        assert!(gap.held.len() <= 21, "2 s of sound at most: {}", gap.held.len());
        assert!(gap.held_bytes <= CUTOVER_MAX_BYTES);
    }
    let (_, _, queue) = attach(&channel);
    read(&queue).await;
    channel.publish(live_frame(0, 0, true)).unwrap();
    let seen = read(&queue).await;
    let sound_frames = seen.iter().filter(|s| matches!(s, Seen::Frame(1, ..))).count();
    assert!(sound_frames <= 3, "only the sound within 250 ms of the keyframe: {sound_frames}");
}

#[tokio::test(start_paused = true)]
async fn ending_a_slate_by_hand_goes_back_to_the_source_or_to_nothing() {
    // The source never spoke on this connection: nothing to go back to.
    let channel = channel();
    channel.gap_begin(vec![video()]).unwrap();
    channel.gap_publish(slate_frame(0, 0, true)).unwrap();
    channel.gap_end();
    assert!(channel.tracks().is_none() && channel.gop().is_empty() && !channel.gap_active());
    assert!(!channel.gap_publish(slate_frame(0, 9000, false)).unwrap(), "the generator learns it is over");
    // It spoke: its tracks are told, its frames follow.
    channel.set_tracks(vec![video()]).unwrap();
    channel.gap_begin(vec![video()]).unwrap();
    let (_, _, queue) = attach(&channel);
    read(&queue).await;
    channel.gap_end();
    assert_eq!(read(&queue).await, vec![Seen::Tracks("v".into())]);
    channel.publish(live_frame(0, 0, true)).unwrap();
    assert!(matches!(read(&queue).await[0], Seen::Frame(0, true, LIVE, _)));
    assert_eq!(channel.gap_begin(vec![]), Err(PublishError::InvalidTracks("no track")));
    channel.gap_begin(vec![video()]).unwrap();
    assert!(channel.gap_begin(vec![video()]).is_err(), "one slate at a time");
}

#[tokio::test(start_paused = true)]
async fn a_slate_frame_that_is_malformed_is_refused_and_not_the_sources_rejection() {
    let channel = channel();
    channel.gap_begin(vec![video()]).unwrap();
    let bad = Frame::new(0, 0, true, Bytes::from_static(&[0, 0, 0, 9, 0x65]));
    assert!(channel.gap_publish(bad).is_err());
    assert!(channel.gap_publish(Frame::new(3, 0, true, h264(true, SLATE))).is_err());
    assert_eq!(channel.counters.rejected.load(Ordering::Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn time_never_goes_back_across_slate_live_slate_live() {
    let channel = channel();
    let (_, _, queue) = attach(&channel);
    let mut seen = Vec::new();
    for cycle in 0..3 {
        channel.reset();
        channel.set_tracks(vec![video()]).unwrap();
        channel.publish(live_frame(0, 1_000_000 * cycle, true)).unwrap();
        tokio::time::advance(Duration::from_millis(40)).await;
        channel.publish(live_frame(0, 1_000_000 * cycle + 3600, false)).unwrap();
        channel.gap_begin(vec![video()]).unwrap();
        for n in 0..5 {
            channel.gap_publish(slate_frame(0, n * 9000, n == 0)).unwrap();
            tokio::time::advance(Duration::from_millis(100)).await;
        }
        channel.reset();
        channel.set_tracks(vec![video()]).unwrap();
        tokio::time::advance(Duration::from_millis(100)).await;
        channel.publish(live_frame(0, 7, true)).unwrap();
        seen.extend(read(&queue).await);
    }
    let times: Vec<i64> =
        seen.iter().filter_map(|s| if let Seen::Frame(_, _, _, t) = s { Some(*t) } else { None }).collect();
    assert!(times.len() > 15);
    assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
}

#[derive(Debug, Clone)]
enum Op {
    Begin,
    SlateFrame { audio: bool, key: bool },
    End,
    DriverTracks { with_sound: bool, with_video: bool },
    DriverFrame { audio: bool, key: bool },
    Reset,
    Join,
    Leave,
    Advance(u16),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        2 => Just(Op::Begin),
        6 => (any::<bool>(), any::<bool>()).prop_map(|(audio, key)| Op::SlateFrame { audio, key }),
        2 => Just(Op::End),
        3 => (any::<bool>(), any::<bool>()).prop_map(|(with_sound, with_video)| Op::DriverTracks { with_sound, with_video }),
        8 => (any::<bool>(), any::<bool>()).prop_map(|(audio, key)| Op::DriverFrame { audio, key }),
        1 => Just(Op::Reset),
        2 => Just(Op::Join),
        1 => Just(Op::Leave),
        4 => (1u16..1500).prop_map(Op::Advance),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn any_interleaving_keeps_time_keyframes_and_bounds(ops in proptest::collection::vec(op(), 1..120)) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap();
        runtime.block_on(async move {
            let channel = channel();
            let mut queues: Vec<Arc<ConsumerQueue>> = Vec::new();
            // Per consumer: the latest time per kind, and what is awaited after a track list.
            let mut highs: Vec<[i64; 2]> = Vec::new();
            let mut live_announced = false;
            let mut pts = [0i64; 2];
            for op in ops {
                match op {
                    Op::Begin => { let _ = channel.gap_begin(vec![video(), sound()]); }
                    Op::SlateFrame { audio, key } => {
                        let track = u8::from(audio);
                        let _ = channel.gap_publish(slate_frame(track, pts[usize::from(track)], key || audio));
                    }
                    Op::End => channel.gap_end(),
                    Op::DriverTracks { with_sound, with_video } => {
                        let mut tracks = Vec::new();
                        if with_video || !with_sound { tracks.push(video()); }
                        if with_sound { tracks.push(sound()); }
                        let _ = channel.set_tracks(tracks);
                        live_announced = true;
                    }
                    Op::DriverFrame { audio, key } => {
                        let track = u8::from(audio);
                        let _ = channel.publish(live_frame(track, pts[usize::from(track)], key || audio));
                    }
                    Op::Reset => { channel.reset(); live_announced = false; }
                    Op::Join => { let (_, _, q) = attach(&channel); queues.push(q); highs.push([i64::MIN; 2]); }
                    Op::Leave => { queues.pop(); highs.pop(); }
                    Op::Advance(ms) => {
                        tokio::time::advance(Duration::from_millis(u64::from(ms))).await;
                        pts[0] += i64::from(ms) * 90;
                        pts[1] += i64::from(ms) * 48;
                    }
                }
                for (queue, high) in queues.iter().zip(highs.iter_mut()) {
                    let mut kinds: Vec<MediaKind> = Vec::new();
                    for item in read(queue).await {
                        match item {
                            Seen::Tracks(list) => {
                                kinds = list.chars().map(|c| if c == 'v' { MediaKind::Video } else { MediaKind::Audio }).collect();
                                // A kind the list lacks starts its clock again when it returns.
                                for (slot, kind) in [(0, MediaKind::Video), (1, MediaKind::Audio)] {
                                    if !kinds.contains(&kind) { high[slot] = i64::MIN; }
                                }
                            }
                            Seen::Frame(track, _, _, time) => {
                                let slot = match kinds.get(usize::from(track)) {
                                    Some(MediaKind::Video) => 0,
                                    Some(_) => 1,
                                    None => continue,
                                };
                                assert!(time >= high[slot], "time went back: {time} after {}", high[slot]);
                                high[slot] = time;
                            }
                            Seen::Discontinuity => {}
                        }
                    }
                }
                let inner = channel.lock();
                assert!(inner.gop_bytes <= channel.gop_cache_bytes.load(Ordering::Relaxed));
                if let Some(gap) = &inner.gap {
                    assert!(gap.held_bytes <= CUTOVER_MAX_BYTES);
                }
                let _ = live_announced;
            }
        });
    }
}
