//! A state machine against the channel (F24A3): any order of the slate's
//! frames, the source's tracks and frames, a source that drops and returns, a
//! slate held to its minimum, and consumers that come and go keeps the
//! invariants of the contract. The channel is Off, Waiting (a slate within its
//! minimum), Slate, or at the Cutover; the properties are on what a consumer
//! reads, which is all a consumer can rely on:
//!
//! - one producer at a time: between two track lists every frame is the
//!   slate's or the source's, never both;
//! - the cutover is on a keyframe of the picture;
//! - time never goes back on a kind of track;
//! - when the source stays up, the last list a consumer is told is the source's,
//!   and nothing of the slate follows it;
//! - what the channel keeps stays within its bounds, and no slate is left over.

use std::time::Duration;

use futures_util::FutureExt;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

use super::tests::{LIVE, SLATE, attach, channel, live_frame, slate_frame, sound, video};
use super::*;
use crate::queue::ConsumerQueue;

#[derive(Debug, Clone)]
enum Op {
    Begin { minimum: bool },
    SlateFrame { audio: bool, key: bool },
    Release,
    End,
    DriverTracks(u8),
    DriverFrame { audio: bool, key: bool },
    Reset,
    Join,
    Leave,
    Advance(u16),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        2 => any::<bool>().prop_map(|minimum| Op::Begin { minimum }),
        6 => (any::<bool>(), any::<bool>()).prop_map(|(audio, key)| Op::SlateFrame { audio, key }),
        1 => Just(Op::Release),
        1 => Just(Op::End),
        3 => (0u8..3).prop_map(Op::DriverTracks),
        8 => (any::<bool>(), any::<bool>()).prop_map(|(audio, key)| Op::DriverFrame { audio, key }),
        1 => Just(Op::Reset),
        2 => Just(Op::Join),
        1 => Just(Op::Leave),
        4 => (1u16..900).prop_map(Op::Advance),
    ]
}

/// The source's track lists: a picture, a picture and sound, a sound alone.
fn shape(which: u8) -> Vec<TrackInfo> {
    match which {
        0 => vec![video()],
        1 => vec![video(), sound()],
        _ => vec![sound()],
    }
}

fn word(tracks: &[TrackInfo]) -> String {
    tracks.iter().map(|t| if t.kind == MediaKind::Video { 'v' } else { 'a' }).collect()
}

/// What one consumer has been told, checked as it reads.
struct Reader {
    queue: Arc<ConsumerQueue>,
    kinds: Vec<MediaKind>,
    last_list: String,
    producer: Option<u8>,
    need_key: bool,
    came_from_slate: bool,
    high: [i64; 2],
}

impl Reader {
    fn new(queue: Arc<ConsumerQueue>, tracks: Option<Arc<[TrackInfo]>>, gop: &[Arc<Frame>], strict: bool) -> Self {
        let mut reader = Self {
            queue,
            kinds: Vec::new(),
            last_list: String::new(),
            producer: None,
            need_key: false,
            came_from_slate: false,
            high: [i64::MIN; 2],
        };
        if let Some(tracks) = tracks {
            reader.told(&tracks);
            for frame in gop {
                reader.frame(frame, strict);
            }
        }
        reader
    }

    fn told(&mut self, tracks: &[TrackInfo]) {
        self.kinds = tracks.iter().map(|t| t.kind).collect();
        self.last_list = word(tracks);
        self.came_from_slate = self.producer == Some(SLATE);
        self.producer = None;
        self.need_key = self.kinds.contains(&MediaKind::Video);
        for (slot, kind) in [(0, MediaKind::Video), (1, MediaKind::Audio)] {
            if !self.kinds.contains(&kind) {
                self.high[slot] = i64::MIN;
            }
        }
    }

    fn frame(&mut self, frame: &Frame, strict: bool) {
        let mark = *frame.data.last().unwrap();
        assert!(self.producer.is_none_or(|p| p == mark), "the slate's and the source's frames in one list");
        self.producer = Some(mark);
        let Some(kind) = self.kinds.get(usize::from(frame.track)) else { return };
        if *kind == MediaKind::Video {
            if self.need_key && strict && self.came_from_slate && mark == LIVE {
                assert!(frame.keyframe, "the cutover is on a keyframe");
            }
            self.need_key = false;
        }
        let slot = usize::from(*kind != MediaKind::Video);
        assert!(frame.pts >= self.high[slot], "time went back: {} after {}", frame.pts, self.high[slot]);
        self.high[slot] = frame.pts;
    }

    fn drain(&mut self, strict: bool) {
        while let Some(Some(item)) = self.queue.recv().now_or_never() {
            match item {
                Err(_) => self.need_key = false,
                Ok(Item::Tracks(tracks)) => self.told(&tracks),
                Ok(Item::Frame(frame)) => self.frame(&frame, strict),
                Ok(Item::Discontinuity) => self.need_key = false,
            }
        }
    }
}

async fn run(ops: Vec<Op>) {
    let channel = channel();
    let mut readers: Vec<Reader> = Vec::new();
    let mut pts = [0i64; 2];
    let mut slate_has_picture = false;
    let mut by_hand = false;
    let mut live_kinds: Vec<MediaKind> = Vec::new();
    let mut ops = ops;
    // The source stays up at the end: its list, a keyframe, then past the minimum.
    ops.extend([
        Op::Reset,
        Op::DriverTracks(1),
        Op::DriverFrame { audio: true, key: true },
        Op::DriverFrame { audio: false, key: true },
        Op::Advance(600),
        Op::DriverFrame { audio: false, key: false },
        Op::Release,
        Op::DriverFrame { audio: true, key: true },
    ]);
    for op in ops {
        match op {
            Op::Begin { minimum } => {
                let min = if minimum { Duration::from_millis(500) } else { Duration::ZERO };
                if channel.gap_begin_for(vec![video(), sound()], min).is_ok() {
                    slate_has_picture = false;
                    by_hand = false;
                }
            }
            Op::SlateFrame { audio, key } => {
                let track = u8::from(audio);
                let key = key || audio || !slate_has_picture;
                if channel.gap_active() {
                    slate_has_picture |= !audio;
                }
                let _ = channel.gap_publish(slate_frame(track, pts[usize::from(track)], key));
            }
            Op::Release => channel.gap_release(),
            Op::End => {
                by_hand = true;
                channel.gap_end();
            }
            Op::DriverTracks(which) => {
                live_kinds = shape(which).iter().map(|t| t.kind).collect();
                let _ = channel.set_tracks(shape(which));
            }
            Op::DriverFrame { audio, key } => {
                let kind = if audio { MediaKind::Audio } else { MediaKind::Video };
                if let Some(track) = live_kinds.iter().position(|k| *k == kind).and_then(|p| u8::try_from(p).ok()) {
                    let _ = channel.publish(live_frame(track, pts[usize::from(audio)], key || audio));
                }
            }
            Op::Reset => channel.reset(),
            Op::Join => {
                let (tracks, gop, queue) = attach(&channel);
                readers.push(Reader::new(queue, tracks, &gop, !by_hand));
            }
            Op::Leave => {
                readers.pop();
            }
            Op::Advance(ms) => {
                tokio::time::advance(Duration::from_millis(u64::from(ms))).await;
                pts[0] += i64::from(ms) * 90;
                pts[1] += i64::from(ms) * 48;
            }
        }
        for reader in &mut readers {
            reader.drain(!by_hand);
        }
        let inner = channel.lock();
        assert!(inner.gop_bytes <= channel.gop_cache_bytes.load(Ordering::Relaxed));
        if let Some(gap) = &inner.gap {
            assert!(gap.held_bytes <= CUTOVER_MAX_BYTES);
        }
    }
    // The source stayed up: no slate is left, and every consumer was last told its list.
    assert!(!channel.gap_active(), "a slate is left over");
    for reader in &readers {
        assert_eq!(reader.last_list, "va", "the last list a consumer was told is the source's");
    }
}

#[test]
fn any_order_of_events_keeps_one_producer_a_keyframe_cutover_time_forward_and_ends_on_the_source() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap();
    let mut runner = TestRunner::new(Config { cases: 10_000, ..Config::default() });
    let strategy = proptest::collection::vec(op(), 1..40);
    runner
        .run(&strategy, |ops| {
            runtime.block_on(run(ops));
            Ok(())
        })
        .unwrap();
}
