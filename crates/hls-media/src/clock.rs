//! The media clock of an HLS source: the times of the containers, segment after
//! segment, as one axis that only goes forward.
//!
//! A segment says when its samples are on the clock of the machine that packaged
//! it. That clock starts again at an `EXT-X-DISCONTINUITY`, when an origin is
//! restarted at the same URL and when an encoder resets. Here:
//!
//! - the first frame of the run is time 0, and every track keeps the offset the
//!   stream gave it from the others (all are shifted by the same amount);
//! - an announced discontinuity starts a new **epoch** right after the last
//!   frame given, again keeping the offset between the tracks of the new one;
//! - so does a step back of more than [`MAX_STEP_BACK_SECS`] or a jump forward
//!   of more than [`MAX_LEAD_SECS`] that nothing announced (the bounds of the
//!   core's own timeline, [`oxrtc_core::timeline`]);
//! - decode times never go back on a track; presentation times keep their
//!   distance from the decode time, and no time is negative;
//! - `EXT-X-PROGRAM-DATE-TIME` dates the first sample of its segment and the
//!   frames after it, until the next discontinuity.

use std::time::{Duration, SystemTime};

use oxrtc_core::MediaKind;
use oxrtc_core::timeline::{MAX_LEAD_SECS, MAX_STEP_BACK_SECS};

/// Sound and picture further apart than this, in one segment, is reported.
pub const MAX_SKEW: Duration = Duration::from_secs(1);

const NANOS: i128 = 1_000_000_000;

/// Which track of the run a frame belongs to: its kind and its rank among the
/// tracks of that kind, which survive a change of the track list.
pub(crate) type TrackKey = (MediaKind, u8);

/// A frame's times as its container said them, on its track's clock.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Source {
    pub(crate) key: TrackKey,
    pub(crate) rate: u32,
    pub(crate) dts: i64,
    pub(crate) pts: i64,
}

/// A frame's times on the axis.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placed {
    pub(crate) dts: i64,
    pub(crate) pts: i64,
    /// The decode time as a duration from the start of the run.
    pub(crate) at: Duration,
    /// The wall-clock time the playlist gives it.
    pub(crate) wall: Option<SystemTime>,
    /// A new epoch starts with this frame.
    pub(crate) restarts: bool,
}

/// One stretch of the source's clock.
#[derive(Debug, Clone, Copy)]
struct Epoch {
    id: u64,
    /// What is added to a source time, in nanoseconds.
    shift: i128,
    /// The first and the latest source time seen.
    low: i128,
    high: i128,
}

#[derive(Debug, Clone, Copy)]
struct Track {
    key: TrackKey,
    /// The last source time read, and the epoch it was read in.
    source: (u64, i128),
    /// The last decode time given, and the step before it.
    given: i128,
    step: i128,
}

/// The clock of one source.
#[derive(Debug, Default)]
pub(crate) struct MediaClock {
    epoch: Option<Epoch>,
    previous: Option<Epoch>,
    tracks: Vec<Track>,
    /// A discontinuity was announced and no frame has come since.
    announced: bool,
    /// The segment the last announcement was for (its parts repeat it).
    announced_at: Option<u64>,
    /// The axis time and the wall-clock time of the last program date.
    date: Option<(i128, SystemTime)>,
    /// The segment that date was for.
    dated: Option<u64>,
    skewed: bool,
}

fn nanos(ticks: i64, rate: u32) -> i128 {
    let rate = i128::from(rate.max(1));
    (i128::from(ticks) * NANOS + rate / 2).div_euclid(rate)
}

fn ticks(nanos: i128, rate: u32) -> i64 {
    let scaled = nanos.saturating_mul(i128::from(rate.max(1))).saturating_add(NANOS / 2).div_euclid(NANOS);
    i64::try_from(scaled).unwrap_or(if scaled < 0 { i64::MIN } else { i64::MAX })
}

fn duration(nanos: i128) -> Duration {
    Duration::from_nanos(u64::try_from(nanos.max(0)).unwrap_or(u64::MAX))
}

fn date_at((from, date): (i128, SystemTime), at: i128) -> Option<SystemTime> {
    if at >= from { date.checked_add(duration(at - from)) } else { date.checked_sub(duration(from - at)) }
}

impl MediaClock {
    /// Segment `msn` follows an `EXT-X-DISCONTINUITY`. Said again for each
    /// part of the segment, it counts once.
    pub(crate) fn announce(&mut self, msn: u64) {
        if self.announced_at != Some(msn) {
            self.announced_at = Some(msn);
            self.announced = true;
            self.date = None;
            self.dated = None;
        }
    }

    /// Places the frames of one push of segment `msn`, in the order they came.
    /// `date` is the segment's program date.
    pub(crate) fn place(&mut self, frames: &[Source], msn: u64, date: Option<SystemTime>) -> Vec<Placed> {
        let mut date = date.filter(|_| self.dated != Some(msn));
        let mut out = Vec::with_capacity(frames.len());
        for (i, frame) in frames.iter().enumerate() {
            let source = nanos(frame.dts, frame.rate);
            let rest = frames.get(i..).unwrap_or_default();
            let (epoch, restarts) = self.epoch_for(frame.key, source, rest);
            if restarts && date.is_none() {
                self.date = None;
            }
            if let Some(wall) = date.take() {
                let first = first_times(rest).into_iter().map(|(_, t)| t).min().unwrap_or(source);
                self.date = Some((first.saturating_add(epoch.shift), wall));
                self.dated = Some(msn);
            }
            out.push(self.give(frame, source, epoch, restarts));
        }
        out
    }

    /// The epoch `source` belongs to, and whether it is a new one that breaks
    /// with an earlier one.
    fn epoch_for(&mut self, key: TrackKey, source: i128, rest: &[Source]) -> (Epoch, bool) {
        let announced = std::mem::take(&mut self.announced);
        if let Some(current) = self.epoch
            && !announced
        {
            if self.fits(&current, key, source) {
                return (current, false);
            }
            // A frame of the old clock that came after the first of the new one.
            let entered = self.tracks.iter().any(|t| t.key == key && t.source.0 == current.id);
            if !entered
                && let Some(previous) = self.previous
                && self.fits(&previous, key, source)
            {
                return (previous, false);
            }
        }
        let had = self.epoch.is_some();
        (self.begin(source, rest), had)
    }

    fn fits(&self, epoch: &Epoch, key: TrackKey, source: i128) -> bool {
        let lead = i128::from(MAX_LEAD_SECS) * NANOS;
        let back = i128::from(MAX_STEP_BACK_SECS) * NANOS;
        let from = match self.tracks.iter().find(|t| t.key == key) {
            Some(track) if track.source.0 == epoch.id => track.source.1.saturating_sub(back),
            _ => epoch.low.saturating_sub(lead),
        };
        source >= from && source <= epoch.high.saturating_add(lead)
    }

    /// A new epoch after everything given so far. It is anchored on the
    /// earliest of the first times of each track in what is left of the push,
    /// so that a track which starts earlier but comes later does not step back.
    fn begin(&mut self, source: i128, rest: &[Source]) -> Epoch {
        let low = first_times(rest).into_iter().map(|(_, t)| t).min().unwrap_or(source).min(source);
        let end = self.tracks.iter().map(|t| t.given.saturating_add(t.step)).max().unwrap_or(0);
        let id = self.epoch.map_or(1, |e| e.id.saturating_add(1));
        let epoch = Epoch { id, shift: end.saturating_sub(low), low, high: low };
        self.previous = self.epoch.replace(epoch);
        epoch
    }

    fn give(&mut self, frame: &Source, source: i128, epoch: Epoch, restarts: bool) -> Placed {
        for held in [&mut self.epoch, &mut self.previous].into_iter().flatten() {
            if held.id == epoch.id {
                held.high = held.high.max(source);
            }
        }
        let mut dts = frame.dts.saturating_add(ticks(epoch.shift, frame.rate)).max(0);
        let found = self.tracks.iter().position(|t| t.key == frame.key);
        if let Some(track) = found.and_then(|at| self.tracks.get(at)) {
            dts = dts.max(ticks(track.given, frame.rate).saturating_add(1));
        }
        let pts = dts.saturating_add(frame.pts.saturating_sub(frame.dts)).max(0);
        let at = nanos(dts, frame.rate);
        match found.and_then(|i| self.tracks.get_mut(i)) {
            Some(track) => {
                let step = at - track.given;
                if step > 0 && step <= NANOS {
                    track.step = step;
                }
                track.given = at;
                track.source = (epoch.id, source);
            }
            // A frame of 40 ms until the track shows its own step.
            None => {
                self.tracks.push(Track { key: frame.key, source: (epoch.id, source), given: at, step: NANOS / 25 });
            }
        }
        let wall = self.date.and_then(|date| date_at(date, at));
        Placed { dts, pts, at: duration(at), wall, restarts }
    }

    /// How late the sound of one push is on its picture (negative: early),
    /// when it first passes [`MAX_SKEW`].
    pub(crate) fn skew(&mut self, frames: &[Source]) -> Option<i64> {
        let first = first_times(frames);
        let of = |kind| first.iter().filter(|(key, _)| key.0 == kind).map(|&(_, t)| t).min();
        let late = of(MediaKind::Audio)?.saturating_sub(of(MediaKind::Video)?);
        let over = late.unsigned_abs() > MAX_SKEW.as_nanos();
        let report = over && !self.skewed;
        self.skewed = over;
        report.then(|| i64::try_from(late / 1_000_000).unwrap_or(i64::MAX))
    }
}

/// The first decode time of each track in `frames`, in nanoseconds.
fn first_times(frames: &[Source]) -> Vec<(TrackKey, i128)> {
    let mut first: Vec<(TrackKey, i128)> = Vec::new();
    for frame in frames {
        if !first.iter().any(|&(key, _)| key == frame.key) {
            first.push((frame.key, nanos(frame.dts, frame.rate)));
        }
    }
    first
}

#[cfg(test)]
#[path = "clock_tests.rs"]
mod tests;
