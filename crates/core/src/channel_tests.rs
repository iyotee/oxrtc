#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::io::Write;
use std::sync::{Arc, Mutex};

use bytes::Bytes;

use super::*;
use crate::media::Codec;

/// Every log line written on this thread while the guard lives.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
        let logs = Self::default();
        let writer = logs.clone();
        let subscriber = tracing_subscriber::fmt().with_ansi(false).with_writer(move || writer.clone()).finish();
        // A second dispatcher, alive for the whole test binary: while this
        // capture is the only one registered, a callsite another test's
        // thread reaches first is disabled for every thread, this one
        // included (`crates/api/tests/common/mod.rs` says how it was found).
        static SECOND: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
        SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()));
        let guard = tracing::subscriber::set_default(subscriber);
        // A callsite another test thread registered first, with no
        // subscriber of its own, must not stay disabled for this one.
        tracing::callsite::rebuild_interest_cache();
        (logs, guard)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// An H.264 frame of `size` bytes: one NAL unit behind its length.
fn h264(size: usize, key: bool) -> Bytes {
    let mut data = u32::try_from(size - 4).unwrap().to_be_bytes().to_vec();
    data.push(if key { 0x65 } else { 0x41 });
    data.resize(size, 0x88);
    Bytes::from(data)
}

/// A group of pictures: a keyframe and `deltas` frames, each of `size` bytes.
fn group(channel: &Channel, at: &mut i64, size: usize, deltas: usize) {
    for n in 0..=deltas {
        channel.publish(Frame::new(0, *at, n == 0, h264(size, n == 0))).unwrap();
        *at += 3600;
    }
}

const OVERFLOW: &str = "group of pictures larger than the keyframe cache";

#[test]
fn a_group_of_pictures_over_the_cache_is_said_once_per_source() {
    let (logs, _guard) = Logs::capture();
    let limits = Limits { gop_cache_bytes: 1000, ..Limits::default() };
    let channel = Channel::new(&limits, Instant::now(), "rtsp://***@cam/1".into());
    channel.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    let mut at = 0;
    // Three frames of 400 bytes: the third outgrows the cache.
    group(&channel, &mut at, 400, 2);
    assert!(channel.gop().is_empty(), "the group is not cached");
    let first = logs.text();
    assert_eq!(first.matches(OVERFLOW).count(), 1, "{first}");
    assert!(first.contains("WARN"), "{first}");
    assert!(first.contains("source=rtsp://***@cam/1"), "{first}");
    // The group as it outgrew the cache: its three frames and their bytes
    // (the count left out the frame that outgrew it, the bytes did not).
    assert!(first.contains("frames=3 bytes=1200 limit=1000"), "{first}");
    // Every later group, a reconnection included, is the same source.
    group(&channel, &mut at, 400, 4);
    channel.reset();
    channel.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    group(&channel, &mut at, 600, 1);
    assert_eq!(logs.text().matches(OVERFLOW).count(), 1, "{}", logs.text());
    // A group that fits is cached again, and said nothing about.
    group(&channel, &mut at, 300, 2);
    assert_eq!(channel.gop().len(), 3);
    // Another source has its own warning.
    let other = Channel::new(&limits, Instant::now(), "rtsp://***@cam/2".into());
    other.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    group(&other, &mut at, 2000, 0);
    let text = logs.text();
    assert_eq!(text.matches(OVERFLOW).count(), 2, "{text}");
    assert!(text.contains("source=rtsp://***@cam/2"), "{text}");
    // A keyframe alone over the cache is a group of one frame, not of none.
    assert!(text.contains("frames=1 bytes=2000 limit=1000"), "{text}");
}

#[test]
fn a_disabled_cache_says_nothing() {
    let (logs, _guard) = Logs::capture();
    let limits = Limits { gop_cache_bytes: 0, ..Limits::default() };
    let channel = Channel::new(&limits, Instant::now(), "cam".into());
    channel.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    group(&channel, &mut 0, 4000, 3);
    assert!(channel.gop().is_empty());
    assert!(!logs.text().contains(OVERFLOW), "{}", logs.text());
}

#[test]
fn the_cache_is_resized_while_the_source_runs() {
    let limits = Limits { gop_cache_bytes: 2000, ..Limits::default() };
    let channel = Channel::new(&limits, Instant::now(), "cam".into());
    channel.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    let mut at = 0;
    group(&channel, &mut at, 300, 2);
    assert_eq!(channel.gop().len(), 3);
    // Larger: the group held stays, the next one may be bigger.
    channel.set_gop_cache_bytes(5000);
    assert_eq!(channel.gop_cache_limit(), 5000);
    assert_eq!(channel.gop().len(), 3);
    group(&channel, &mut at, 1000, 3);
    assert_eq!(channel.gop().len(), 4);
    // Smaller than the group held: a new consumer would start from a cache the
    // setting forbids, so it is dropped at once and the next keyframe refills it.
    channel.set_gop_cache_bytes(500);
    assert!(channel.gop().is_empty());
    group(&channel, &mut at, 100, 2);
    assert_eq!(channel.gop().len(), 3);
    // Off: nothing is cached from now on.
    channel.set_gop_cache_bytes(0);
    assert!(channel.gop().is_empty());
    group(&channel, &mut at, 100, 2);
    assert!(channel.gop().is_empty());
}

/// A source that cuts a frame itself (R11) still shows it to the operator:
/// the source's `rejected` counts it, as it counts a frame `publish` refuses.
#[test]
fn a_frame_the_source_could_not_build_is_counted_as_rejected() {
    let channel = Channel::new(&Limits::default(), Instant::now(), "cam".into());
    let sink = ProducerSink::new(channel.clone());
    let rejected = || channel.counters.rejected.load(Ordering::Relaxed);
    assert_eq!(rejected(), 0);
    sink.reject();
    assert_eq!(rejected(), 1);
    assert!(sink.publish(Frame::new(0, 0, true, Bytes::new())).is_err());
    assert_eq!(rejected(), 2, "the two kinds add up");
}

#[test]
fn the_sink_says_the_frame_size_it_takes_and_takes_no_more() {
    let limits = Limits { max_frame_bytes: 600, ..Limits::default() };
    let sink = ProducerSink::new(Channel::new(&limits, Instant::now(), "cam".into()));
    assert_eq!(sink.max_frame_bytes(), 600);
    sink.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
    sink.publish(Frame::new(0, 0, true, h264(sink.max_frame_bytes(), true))).unwrap();
    let refused = sink.publish(Frame::new(0, 3600, false, h264(sink.max_frame_bytes() + 1, false)));
    assert!(matches!(refused, Err(PublishError::TooLarge { size: 601, limit: 600 })), "{refused:?}");
}

/// A camera read through a relay that replays its group of pictures (or one
/// that sends in bursts) delivers a second of pictures in a millisecond: their
/// pace is what their dates say, 70 ms here as the owner's cameras send, not
/// how fast they arrived (read by arrival, a transcode of such a camera was
/// told thousands of pictures a second, or nothing; W4 review).
#[test]
fn the_pace_of_pictures_is_read_from_their_dates_not_their_arrival() {
    let channel = Channel::new(&Limits::default(), Instant::now(), "cam".into());
    channel.set_tracks(vec![TrackInfo::video(Codec::H265), TrackInfo::audio(Codec::Pcma, 8000, 1)]).unwrap();
    assert_eq!(channel.picture_interval(), None);
    for n in 0..10_i64 {
        channel.publish(Frame::new(0, 6300 * n, n == 0, h264(100, n == 0))).unwrap();
        // The sound between two pictures is not a picture.
        channel.publish(Frame::new(1, 560 * n, true, Bytes::from_static(&[0; 160]))).unwrap();
    }
    assert_eq!(channel.picture_interval(), Some(Duration::from_millis(70)));
    // Every date a multiple of 6300 ticks: the grid a reader's guess reads.
    assert_eq!(channel.picture_grid(), Some(Duration::from_millis(70)));
}

/// A pooled reader's floor is one group of pictures of its stream; a stream
/// with no picture has no group (D45 review): its byte count never reset,
/// so the floor of a microphone's readers grew with every frame and their
/// fair share of the output budget stopped bounding them once it passed it.
#[test]
fn a_stream_without_a_picture_gives_its_pooled_readers_no_floor() {
    use crate::host_memory::{Fixed, HostReading, MemorySource};
    use crate::memory::{BudgetSize, MIN_BUDGET, MemoryBudget};
    let reading = HostReading { limit: 8 << 30, available: 8 << 30, source: MemorySource::Meminfo };
    let pool = MemoryBudget::new(BudgetSize::Bytes(MIN_BUDGET), Box::new(Fixed(reading)));
    let live = QueueBudget { max_bytes: 8 << 20, max_age: std::time::Duration::from_secs(3600) };
    // 40 readers: a share of 32 MiB / 40, about 820 KiB each.
    let others: Vec<_> = (0..39).map(|_| crate::queue::ConsumerQueue::pooled(live, pool.clone())).collect();
    let channel = Channel::new(&Limits::default(), Instant::now(), "mic".into());
    channel.set_tracks(vec![TrackInfo::audio(Codec::Opus, 48_000, 2)]).unwrap();
    let (_, _, stalled) = channel.attach(live, Some(pool.clone()));
    for n in 0..4_000i64 {
        channel.publish(Frame::new(0, n * 960, true, Bytes::from(vec![7u8; 1_000]))).unwrap();
    }
    let share = usize::try_from(MIN_BUDGET).unwrap() / 40;
    let held = usize::try_from(pool.snapshot().held).unwrap();
    assert!(held <= share + 2_000, "the stalled reader holds {held} bytes, its share {share}");
    drop((others, stalled));
}

fn with_data(limits: &Limits) -> Arc<Channel> {
    let channel = Channel::new(limits, Instant::now(), "cam".into());
    channel.set_tracks(vec![TrackInfo::video(Codec::H264), TrackInfo::data(Codec::Klv)]).unwrap();
    channel
}

#[test]
fn a_data_unit_over_its_bound_is_refused_and_counted_and_the_picture_goes_on() {
    let limits = Limits { max_data_unit: 8, ..Limits::default() };
    let channel = with_data(&limits);
    group(&channel, &mut 0, 100, 1);
    assert!(matches!(
        channel.publish(Frame::new(1, 0, false, Bytes::from_static(&[7; 9]))),
        Err(PublishError::TooLarge { size: 9, limit: 8 })
    ));
    channel.publish(Frame::new(1, 0, false, Bytes::from_static(&[7; 8]))).unwrap();
    let counters = &channel.counters;
    assert_eq!(counters.data_refused.load(Ordering::Relaxed), 1);
    assert_eq!(counters.rejected.load(Ordering::Relaxed), 1, "a refused unit is a rejected frame too");
    assert_eq!(counters.frames.load(Ordering::Relaxed), 3, "two pictures and the unit that fit");
    // The same size on the video track is no data unit: only the frame limit judges it.
    channel.publish(Frame::new(0, 9000, false, h264(100, false))).unwrap();
    assert_eq!(counters.data_refused.load(Ordering::Relaxed), 1);
}

#[test]
fn a_data_unit_is_a_keyframe_of_its_own_and_never_part_of_the_cached_group() {
    let channel = with_data(&Limits::default());
    assert!(channel.gop().is_empty());
    group(&channel, &mut 0, 100, 1);
    let unit = Bytes::from_static(b"klv");
    channel.publish(Frame::new(1, 0, false, unit.clone())).unwrap();
    channel.publish(Frame::new(1, 3600, false, unit)).unwrap();
    let cached = channel.gop();
    assert_eq!(cached.len(), 2, "the keyframe and its delta: no data unit");
    assert!(cached.iter().all(|f| f.track == 0));
    let (_, _, queue) = channel.attach(Limits::default().live_queue, None);
    channel.publish(Frame::new(1, 7200, false, Bytes::from_static(b"klv"))).unwrap();
    let Some(Ok(Item::Frame(got))) = futures_util::FutureExt::now_or_never(queue.recv()).flatten() else {
        panic!("the unit published after the attach is queued")
    };
    assert_eq!((got.track, got.keyframe), (1, true), "marked as one that can be started at");
}

#[test]
fn a_data_unit_does_not_count_in_the_pictures_group_bytes() {
    let channel = with_data(&Limits::default());
    group(&channel, &mut 0, 100, 1);
    for at in 0..4 {
        channel.publish(Frame::new(1, at, false, Bytes::from(vec![1; 1000]))).unwrap();
    }
    assert_eq!(channel.memory().0.bytes, 200, "the cached group is the picture's alone");
}
