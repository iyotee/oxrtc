//! The reading side of a session's [`Window`]: its segments and parts as
//! the playlists, the manifest and the media routes ask for them.

use std::time::Duration;

use bytes::Bytes;

use super::{Segment, Window};

impl Window {
    /// The bytes held, every segment and part.
    pub(crate) fn size(&self) -> usize {
        self.size
    }

    /// The complete segments, oldest first.
    pub(crate) fn segments(&self) -> impl Iterator<Item = &Segment> {
        self.done.iter()
    }

    /// The segment being written, with its complete parts.
    pub(crate) fn open(&self) -> Option<&Segment> {
        self.open.as_ref()
    }

    /// How far behind its live edge a Low-Latency player plays
    /// (`PART-HOLD-BACK`): RFC 8216bis' floor, twice the part target - hls.js
    /// holds back what it is told, and three parts were 0.7 s behind the
    /// camera where go2rtc's fMP4 is 0.5 s (F6's measurement).
    pub(crate) fn part_hold_back(&self) -> Duration {
        self.part_target() * 2
    }

    /// The media of the complete parts of the segment being written.
    pub(crate) fn open_media(&self) -> Duration {
        self.open.iter().flat_map(|s| &s.parts).map(|p| p.duration).sum()
    }

    /// Whether a session's first media playlist can be answered: a complete
    /// segment (a player that reads no part finds nothing to play in one
    /// without), and for a Low-Latency player the segment being written
    /// holding `PART-HOLD-BACK` of parts, so that hls.js, which starts that
    /// far behind the newest part and from the keyframe before, starts at its
    /// keyframe (F6P). With `sound_first` (MPEG-TS with sound: hls.js builds
    /// its buffers from the first parts it reads, and a TS part names no track
    /// it holds no frame of) only when that segment's first part holds sound;
    /// when it holds none (a camera whose sound comes a few frames a packet:
    /// FFmpeg's five, every keyframe's part on the real path), at once, before
    /// the parts reach `PART-HOLD-BACK`, so that hls.js starts in the complete
    /// segment and reads its parts, the sound among them, at once (F6P review:
    /// three runs of three without a sound buffer before, none after) - a
    /// complete segment of the camera's own, not the first keyframe alone. A
    /// first request that comes once the parts are past it waits for the next
    /// segment, within the first playlist's bound.
    pub(crate) fn first_playlist_ready(&self, low_latency: bool, sound_first: bool) -> bool {
        if self.last_segment().is_none() {
            return false;
        }
        if !low_latency {
            return true;
        }
        let held = self.open_media() >= self.part_hold_back();
        if !sound_first {
            return held;
        }
        match self.open.as_ref().and_then(|open| open.parts.first()) {
            None => false,
            // Started in a complete segment: one of the camera's own groups,
            // not the first keyframe alone (`window_first.rs`), after which
            // hls.js loads no part until the next segment is complete (its
            // `shouldLoadParts`: the buffer's end before the first part's
            // end and the open segment's parts) - one picture held a group
            // long (HLS1C, measured).
            Some(first) if first.other.is_empty() => !held && !self.only_first_alone(),
            Some(_) => held,
        }
    }

    /// The media of the complete segments, together.
    pub(crate) fn complete(&self) -> Duration {
        self.done.iter().map(|s| s.duration).sum()
    }

    /// The longest segment yet, at least the target.
    pub(crate) fn longest(&self) -> Duration {
        self.longest.max(self.settings.segment)
    }

    /// The bytes of complete segment `msn`, if it is in the window.
    pub(crate) fn segment(&self, msn: u64) -> Option<Vec<Bytes>> {
        let segment = self.done.iter().find(|s| s.msn == msn)?;
        Some(segment.parts.iter().map(|p| p.bytes.clone()).collect())
    }

    /// The bytes of complete segment `msn`'s lead track alone (`lead`), or of
    /// its other tracks: DASH's segments of one adaptation set.
    pub(crate) fn segment_of_track(&self, msn: u64, lead: bool) -> Option<Vec<Bytes>> {
        let segment = self.done.iter().find(|s| s.msn == msn)?;
        Some(segment.parts.iter().flat_map(|p| p.of(lead)).collect())
    }

    /// The bytes of part `index` of segment `msn`, once complete.
    pub(crate) fn part(&self, msn: u64, index: usize) -> Option<Bytes> {
        let segment = self.done.iter().chain(self.open.iter()).find(|s| s.msn == msn)?;
        segment.parts.get(index).map(|p| p.bytes.clone())
    }

    /// The latest complete segment's number.
    pub(crate) fn last_segment(&self) -> Option<u64> {
        self.done.back().map(|s| s.msn)
    }

    /// The latest complete part: its segment's number and its index.
    pub(crate) fn last_part(&self) -> Option<(u64, usize)> {
        if let Some(open) = &self.open
            && let Some(last) = open.parts.len().checked_sub(1)
        {
            return Some((open.msn, last));
        }
        self.done.back().and_then(|s| s.parts.len().checked_sub(1).map(|p| (s.msn, p)))
    }

    /// The number the next part gets: the one a preload hint names.
    pub(crate) fn next_part(&self) -> Option<(u64, usize)> {
        self.open.as_ref().map(|open| (open.msn, open.parts.len()))
    }

    /// Whether segment `msn` (or its part `part`) is complete.
    pub(crate) fn has(&self, msn: u64, part: Option<usize>) -> bool {
        match part {
            None => self.last_segment().is_some_and(|last| last >= msn),
            Some(index) => {
                self.last_segment().is_some_and(|last| last >= msn)
                    || self.last_part().is_some_and(|last| last >= (msn, index))
            }
        }
    }

    /// The number of the segment (complete or being written) that starts at
    /// `ms` milliseconds from the session's zero: DASH's `$Time$`, as the
    /// manifest's timeline writes it.
    pub(crate) fn at_millis(&self, ms: u64) -> Option<u64> {
        let start = |s: &&Segment| u64::try_from(s.start.as_millis()).ok() == Some(ms);
        self.done.iter().chain(self.open.iter()).find(start).map(|s| s.msn)
    }

    /// The first number in the window.
    pub(crate) fn first(&self) -> Option<u64> {
        self.done.front().or(self.open.as_ref()).map(|s| s.msn)
    }
}
