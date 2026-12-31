//! A subscription's events as parts and segments: which tracks are written,
//! where a part and a segment end, and when a new run begins. No I/O: it
//! returns [`Action`]s for a sink.
//!
//! - A part is closed once it holds `part_ms`, before each keyframe, and
//!   before a frame would take it past `max_part_mib` (`oxrtc-mp4`'s writer).
//!   MediaMTX 1.21.3 instead fails the recorder over its `recordMaxPartSize`
//!   and restarts it.
//! - A segment is closed at the first keyframe once it holds
//!   `segment_seconds` (any frame of a recording with no picture).
//! - Each fragmented MP4 segment's times start at zero, as MediaMTX writes
//!   them, so that its playback reads them. MPEG-TS segments keep the times of
//!   their run going ([`crate::muxer`]).
//! - A new track list, lost frames, silence and a stop end the run: the next
//!   segment has a new run id and number 0, so that nothing is joined across
//!   a gap.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use oxrtc_core::{Frame, MediaKind, TrackInfo};

use crate::interleave::{Interleave, Ready};
use crate::muxer::{Muxer, Refused};
use crate::section::RecordSettings;
use crate::sink::{EndReason, Part, SegmentEnd, SegmentStart};

/// What the sink is to do, in order.
#[derive(Debug, Clone)]
pub(crate) enum Action {
    Open(Box<SegmentStart>),
    Part(Part),
    Close(SegmentEnd),
}

/// What a track list gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Taken {
    /// The same tracks as before: nothing changes.
    Same,
    /// New tracks, written from the next keyframe.
    Ready,
    /// A track's configuration (parameter sets, AAC's) has not come yet: a
    /// later list carries it.
    MissingConfig,
    /// No track of the list can be written.
    Unsupported,
}

/// The segment being written.
#[derive(Debug)]
struct Open {
    muxer: Muxer,
    /// The time its frames count from, in a track's clock, and that clock: its
    /// first sample's (the run's first, for a writer that runs on).
    zero: (i64, u32),
    /// Its first sample's time on the hub's timeline.
    began: Duration,
    end: Duration,
    parts: u32,
    bytes: u64,
}

/// One recorder's cutting.
#[derive(Debug)]
pub(crate) struct Segmenter {
    settings: RecordSettings,
    /// The wall time of the hub's epoch.
    epoch_wall: SystemTime,
    /// The tracks written.
    chosen: Vec<TrackInfo>,
    /// For each track of the subscription's latest list, its place in them.
    map: Vec<Option<usize>>,
    /// Which of them is the picture.
    video: Option<usize>,
    /// The codecs of the subscription's list that are not written.
    skipped: Vec<&'static str>,
    /// A writer for `chosen` that has taken nothing: each segment's is made
    /// from it.
    blank: Option<Muxer>,
    order: Interleave<Arc<Frame>>,
    open: Option<Open>,
    /// The picture was refused: nothing of it until its next keyframe.
    broken: bool,
    run: [u8; 16],
    number: u64,
    /// Frames the writer refused.
    pub(crate) refused: u64,
}

impl Segmenter {
    pub(crate) fn new(settings: &RecordSettings, epoch_wall: SystemTime) -> Self {
        Self {
            settings: settings.clone(),
            epoch_wall,
            chosen: Vec::new(),
            map: Vec::new(),
            video: None,
            skipped: Vec::new(),
            blank: None,
            order: Interleave::new(0),
            open: None,
            broken: false,
            run: new_run(),
            number: 0,
            refused: 0,
        }
    }

    /// A new track list of the subscription.
    pub(crate) fn tracks(&mut self, tracks: &[TrackInfo], out: &mut Vec<Action>) -> Taken {
        let mut map = vec![None; tracks.len()];
        let mut chosen = Vec::new();
        let mut skipped = Vec::new();
        for (track, slot) in tracks.iter().zip(map.iter_mut()) {
            let taken = chosen.iter().any(|held: &TrackInfo| held.kind == track.kind);
            if !taken && Muxer::supports(self.settings.format, track) {
                *slot = Some(chosen.len());
                chosen.push(track.clone());
            } else {
                skipped.push(track.codec.as_str());
            }
        }
        if self.blank.is_some() && chosen == self.chosen {
            self.map = map;
            self.skipped = skipped;
            return Taken::Same;
        }
        // What is held belongs to the old tracks.
        self.finish(EndReason::Tracks, out);
        self.map = map;
        self.skipped = skipped;
        self.video = chosen.iter().position(|t| t.kind == MediaKind::Video);
        self.order = Interleave::new(chosen.len());
        self.blank = None;
        self.chosen = chosen;
        if self.chosen.is_empty() {
            return Taken::Unsupported;
        }
        match Muxer::new(&self.chosen, &self.settings) {
            Ok(muxer) => {
                self.blank = Some(muxer);
                Taken::Ready
            }
            Err(Refused::MissingConfig) => Taken::MissingConfig,
            Err(Refused::Unsupported(why)) => {
                tracing::debug!("record: the tracks cannot be written: {why}");
                Taken::Unsupported
            }
        }
    }

    /// The codecs of the latest list that are not written.
    pub(crate) fn skipped_codecs(&self) -> &[&'static str] {
        &self.skipped
    }

    /// A frame of track `track` of the latest list.
    pub(crate) fn frame(&mut self, track: usize, frame: Arc<Frame>, out: &mut Vec<Action>) {
        let Some(at) = self.map.get(track).copied().flatten() else { return };
        if self.blank.is_none() {
            return;
        }
        let Some(info) = self.chosen.get(at) else { return };
        // Merged by decode time: sorting B-frames by presentation time would
        // take them out of decode order.
        let time = time_of(frame.decode_time(), info.clock_rate);
        self.order.push(at, time, frame.data.len(), frame);
        while let Some(ready) = self.order.pop() {
            self.write(ready, out);
        }
    }

    /// Whether samples wait for their part to be closed.
    pub(crate) fn pending(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.muxer.pending())
    }

    /// Closes the part being filled: a source that slowed down must not keep
    /// what it sent in memory, where a crash would lose it.
    pub(crate) fn flush_part(&mut self, out: &mut Vec<Action>) {
        let Some(open) = self.open.as_mut() else { return };
        match open.muxer.flush() {
            Ok(Some(closed)) => out.push(part(open, closed)),
            Ok(None) => {}
            Err(error) => tracing::debug!("record: a part was not written: {error}"),
        }
    }

    /// Ends the run: everything held is written, the segment closed, and what
    /// comes next is a new run.
    pub(crate) fn finish(&mut self, reason: EndReason, out: &mut Vec<Action>) {
        while let Some(ready) = self.order.drain() {
            self.write(ready, out);
        }
        self.close(reason, None, out);
        self.next_run();
    }

    /// The sink failed: what is held and open is dropped, and what comes next
    /// is a new run.
    pub(crate) fn abandon(&mut self) {
        while self.order.drain().is_some() {}
        self.open = None;
        self.broken = false;
        self.next_run();
    }

    fn next_run(&mut self) {
        if self.number > 0 {
            self.run = new_run();
            self.number = 0;
        }
    }

    /// One frame, in time order.
    fn write(&mut self, ready: Ready<Arc<Frame>>, out: &mut Vec<Action>) {
        let Ready { track, at, item: frame } = ready;
        let Some(clock) = self.chosen.get(track).map(|info| info.clock_rate) else { return };
        // The track whose frames open and cut segments.
        let lead = self.video.is_none() || self.video == Some(track);
        let key = lead && (self.video.is_none() || frame.keyframe);
        if self.broken && self.video == Some(track) {
            if !frame.keyframe {
                return;
            }
            self.broken = false;
        }
        let cut = key && self.open.as_ref().is_some_and(|open| at.saturating_sub(open.began) >= self.settings.segment);
        let carried = if cut { self.close(EndReason::Rotation, Some(at), out) } else { None };
        if self.open.is_none() {
            if !key {
                return;
            }
            self.start(frame.decode_time(), clock, at, carried, out);
        }
        let Some(open) = self.open.as_mut() else { return };
        // The sound that left the source a hair before the first keyframe of
        // a run is not part of it.
        let Some(decode) = from_zero(frame.decode_time(), clock, open.zero) else { return };
        let moved = frame.moved_to(decode.saturating_add(frame.pts.saturating_sub(frame.decode_time())));
        match open.muxer.push(track, &moved, at.saturating_sub(open.began)) {
            Ok(Some(closed)) => out.push(part(open, closed)),
            Ok(None) => {}
            Err(error) => {
                self.refused += 1;
                tracing::debug!("record: a frame was not written: {error}");
                // A picture lost breaks the ones after it until a keyframe.
                self.broken |= self.video == Some(track);
            }
        }
    }

    fn start(
        &mut self,
        pts: i64,
        clock: u32,
        at: Duration,
        carried: Option<(Muxer, (i64, u32))>,
        out: &mut Vec<Action>,
    ) {
        let (muxer, zero) = if let Some((mut muxer, zero)) = carried {
            muxer.next_segment();
            (muxer, zero)
        } else {
            let Some(muxer) = self.blank.clone() else { return };
            (muxer, (pts, clock))
        };
        out.push(Action::Open(Box::new(SegmentStart {
            run: self.run,
            number: self.number,
            start: at,
            wall: self.epoch_wall.checked_add(at).unwrap_or(self.epoch_wall),
            init: muxer.init_segment(),
            tracks: self.chosen.clone(),
            codecs: muxer.codecs(),
        })));
        self.number += 1;
        self.open = Some(Open { muxer, zero, began: at, end: Duration::ZERO, parts: 0, bytes: 0 });
    }

    /// Closes the open segment. `next` is the time of the keyframe the next
    /// one starts with, when this one is cut for it. The writer the next
    /// segment goes on with, if it does.
    fn close(
        &mut self,
        reason: EndReason,
        next: Option<Duration>,
        out: &mut Vec<Action>,
    ) -> Option<(Muxer, (i64, u32))> {
        self.flush_part(out);
        let open = self.open.take()?;
        let runs_on = open.muxer.runs_on();
        // A transport stream has no sample durations: cut at a keyframe, the
        // segment lasts until it.
        let duration = next.filter(|_| runs_on).map_or(open.end, |next| next.saturating_sub(open.began));
        out.push(Action::Close(SegmentEnd { duration, parts: open.parts, bytes: open.bytes, reason }));
        runs_on.then_some((open.muxer, open.zero))
    }
}

fn part(open: &mut Open, part: Part) -> Action {
    open.end = open.end.max(part.end);
    open.parts = open.parts.saturating_add(1);
    open.bytes = open.bytes.saturating_add(part.bytes.len() as u64);
    Action::Part(part)
}

fn new_run() -> [u8; 16] {
    fastrand::u128(..).to_be_bytes()
}

/// `ticks` of `clock` as time on the hub's timeline.
fn time_of(ticks: i64, clock: u32) -> Duration {
    let ticks = u64::try_from(ticks).unwrap_or(0);
    let clock = u64::from(clock.max(1));
    Duration::from_secs(ticks / clock) + Duration::from_nanos((ticks % clock) * 1_000_000_000 / clock)
}

/// `pts`, in ticks of `clock`, counted from `zero` (ticks and their clock);
/// `None` before it.
fn from_zero(pts: i64, clock: u32, zero: (i64, u32)) -> Option<i64> {
    let base = i128::from(zero.0) * i128::from(clock) / i128::from(zero.1.max(1));
    let moved = i128::from(pts) - base;
    if moved < 0 { None } else { i64::try_from(moved).ok() }
}

#[cfg(test)]
#[path = "segmenter_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "segmenter_ts_tests.rs"]
mod ts_tests;
