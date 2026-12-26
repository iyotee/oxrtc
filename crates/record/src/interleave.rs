//! The frames of several tracks put back in the order of their times, so that
//! a segment can be cut with nothing of before the cut still on its way.
//!
//! A source delivers its picture and its sound each in order, but one a
//! little behind the other. Cut as they arrive, the sound of just before a
//! segment's keyframe would come after the segment was closed and be lost, or
//! be written with a time before the next segment's start, which fragmented
//! MP4 cannot say. MediaMTX 1.21.3 holds one sample per track back and starts
//! a segment up to 1 s before its keyframe (`recorder/format_fmp4_track.go`);
//! here a frame is held until every other track has gone past it, for
//! [`MAX_SPAN`] at most, and each segment starts at its keyframe with all of
//! the earlier sound in the segment before.

use std::collections::VecDeque;
use std::time::Duration;

/// The most media a track is waited for: past it, the earliest frame goes
/// out whatever the others did (a sound that stopped, a track that never
/// sends).
pub(crate) const MAX_SPAN: Duration = Duration::from_secs(1);
/// Most frames held, all tracks together.
pub(crate) const MAX_HELD: usize = 512;
/// Most bytes held, all tracks together.
pub(crate) const MAX_HELD_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug)]
struct Held<T> {
    at: Duration,
    bytes: usize,
    item: T,
}

/// A frame given back.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ready<T> {
    pub(crate) track: usize,
    /// Its time, as it was given.
    pub(crate) at: Duration,
    pub(crate) item: T,
}

/// The merge of `tracks` queues by time. Each track keeps its own order.
#[derive(Debug)]
pub(crate) struct Interleave<T> {
    tracks: Vec<VecDeque<Held<T>>>,
    held: usize,
    bytes: usize,
    newest: Duration,
}

impl<T> Interleave<T> {
    pub(crate) fn new(tracks: usize) -> Self {
        Self { tracks: (0..tracks).map(|_| VecDeque::new()).collect(), held: 0, bytes: 0, newest: Duration::ZERO }
    }

    /// Holds a frame of `track` at time `at`, of `bytes` bytes. A track out of
    /// range is dropped.
    pub(crate) fn push(&mut self, track: usize, at: Duration, bytes: usize, item: T) {
        let Some(queue) = self.tracks.get_mut(track) else { return };
        queue.push_back(Held { at, bytes, item });
        self.held += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.newest = self.newest.max(at);
    }

    /// The next frame in time order, once no earlier one can still come (or
    /// the wait for it is over).
    pub(crate) fn pop(&mut self) -> Option<Ready<T>> {
        let (track, at) = self.earliest()?;
        let all_there = self.tracks.iter().all(|queue| !queue.is_empty());
        let waited = self.newest.saturating_sub(at) > MAX_SPAN;
        if !(all_there || waited || self.held > MAX_HELD || self.bytes > MAX_HELD_BYTES) {
            return None;
        }
        self.take(track)
    }

    /// The next frame in time order, waiting for nothing: the end of a run.
    pub(crate) fn drain(&mut self) -> Option<Ready<T>> {
        let (track, _) = self.earliest()?;
        self.take(track)
    }

    /// Frames held.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.held
    }

    /// The track whose next frame is the earliest (the first of them on a tie:
    /// video is listed first).
    fn earliest(&self) -> Option<(usize, Duration)> {
        self.tracks
            .iter()
            .enumerate()
            .filter_map(|(track, queue)| queue.front().map(|held| (track, held.at)))
            .min_by_key(|&(track, at)| (at, track))
    }

    fn take(&mut self, track: usize) -> Option<Ready<T>> {
        let held = self.tracks.get_mut(track)?.pop_front()?;
        self.held -= 1;
        self.bytes = self.bytes.saturating_sub(held.bytes);
        Some(Ready { track, at: held.at, item: held.item })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn popped(merge: &mut Interleave<u32>) -> Vec<u32> {
        std::iter::from_fn(|| merge.pop()).map(|ready| ready.item).collect()
    }

    #[test]
    fn a_frame_waits_for_the_other_track_and_comes_out_in_time_order() {
        let mut merge = Interleave::new(2);
        merge.push(0, ms(100), 1, 100);
        assert!(popped(&mut merge).is_empty(), "the sound of before 100 ms may still come");
        merge.push(1, ms(40), 1, 40);
        merge.push(1, ms(80), 1, 80);
        assert_eq!(popped(&mut merge), [40, 80]);
        merge.push(1, ms(120), 1, 120);
        assert_eq!(popped(&mut merge), [100]);
        assert_eq!(merge.drain().map(|r| r.item), Some(120));
        assert_eq!(merge.drain(), None);
    }

    #[test]
    fn one_track_is_never_waited_on() {
        let mut merge = Interleave::new(1);
        merge.push(0, ms(5), 1, 5);
        assert_eq!(popped(&mut merge), [5]);
    }

    #[test]
    fn a_silent_track_is_waited_for_one_second_at_most() {
        let mut merge = Interleave::new(2);
        for at in 0..=10 {
            merge.push(0, ms(at * 100), 1, u32::try_from(at).unwrap_or(0));
        }
        assert!(popped(&mut merge).is_empty(), "1 s held, not more");
        merge.push(0, ms(1100), 1, 11);
        assert_eq!(popped(&mut merge), [0], "only what is more than 1 s behind the newest");
    }

    #[test]
    fn what_is_held_is_bounded_in_frames_and_in_bytes() {
        let mut frames = Interleave::new(2);
        for index in 0..2000_u32 {
            frames.push(0, ms(0), 1, index);
            while frames.pop().is_some() {}
        }
        assert_eq!(frames.len(), MAX_HELD);
        let mut bytes = Interleave::new(2);
        for index in 0..20_u32 {
            bytes.push(0, ms(0), 1024 * 1024, index);
            while bytes.pop().is_some() {}
        }
        assert_eq!(bytes.len(), MAX_HELD_BYTES / (1024 * 1024));
    }

    #[test]
    fn a_track_that_goes_back_in_time_keeps_its_own_order() {
        let mut merge = Interleave::new(2);
        merge.push(0, ms(200), 1, 1);
        merge.push(0, ms(100), 1, 2);
        merge.push(1, ms(300), 1, 3);
        assert_eq!(popped(&mut merge), [1, 2]);
    }
}
