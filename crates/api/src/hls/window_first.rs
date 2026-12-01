//! A session's first keyframe as a segment of its own (D47, the owner's
//! option (c)): complete as soon as that keyframe is, so that a player
//! which waits for a complete segment (hls.js, FFmpeg) has a picture to
//! load at once - where the first segment otherwise runs to the camera's
//! next keyframe, 6.4 s on a camera with long groups of pictures. The
//! segment being written starts at that same keyframe again, so that every
//! segment still starts with a keyframe and holds the media from it; the
//! first picture is in two segments, and a player reading both decodes it
//! twice (MSE replaces the overlap).

use std::time::{Duration, SystemTime};

use bytes::{Bytes, BytesMut};

use super::super::part::{OpenPart, segment_of};
use super::{Segment, Window};

/// Where the first segment of its own stands.
#[derive(Debug)]
pub(crate) enum Alone {
    /// It is made from the first keyframe.
    Armed,
    /// Made, and waiting for a frame of another track before it is listed
    /// ([`Window::set_sound_first`]).
    Pending(Segment),
    /// Made, given up or not wanted.
    Spent,
}

impl Window {
    /// What the segments are: MPEG-TS (`ts`), whose first segment of its
    /// own has its packets' continuity counters moved back so that the
    /// segment after it, which starts with the same packets, runs on from
    /// them (FFmpeg read the same counters twice as lost packets, "Packet
    /// corrupt"); with sound (`sound`), whose first segment of its own waits
    /// for a frame of it: hls.js builds its buffers from the first segment it
    /// reads and a TS segment names no track it holds no frame of, so that a
    /// picture alone left the sound with no buffer.
    pub(crate) fn set_form(&mut self, ts: bool, sound: bool) {
        self.ts = ts;
        self.sound_first = ts && sound;
    }

    /// The first segment's keyframe (`chunks`, `size` bytes, at `span.0`
    /// and ending at `span.1` when the container says it, else one step
    /// later) as a segment of its own, before the segment being written
    /// opens at it: complete at once, or once a frame of another track came
    /// ([`Window::sound_into_first`]). Only the session's first segment,
    /// only at a keyframe of the video.
    pub(super) fn first_alone(
        &mut self,
        key: bool,
        span: (Duration, Option<Duration>),
        start: Duration,
        wall: SystemTime,
        chunks: &[(bool, Bytes)],
        size: usize,
    ) {
        if !matches!(self.alone, Alone::Armed) {
            return;
        }
        self.alone = Alone::Spent;
        let (at, end) = span;
        if !(self.video && key && self.done.is_empty()) {
            return;
        }
        // Its own length: the container's, else the step between frames
        // (1/25 s before a second frame: the playlist's `EXTINF` only).
        let own = end.filter(|end| *end > at).map_or_else(|| self.steps.step(), |end| end - at);
        let mut segment = Segment {
            msn: self.next_msn,
            start,
            duration: own,
            wall,
            init: self.init,
            discontinuity: false,
            independent: true,
            parts: Vec::with_capacity(1),
            size,
        };
        self.next_msn += 1;
        let part = OpenPart {
            start,
            end: start + own,
            lead_at: Some(at),
            lead_end: end,
            exact: end.is_some(),
            independent: true,
            chunks: chunks.to_vec(),
            size,
        };
        segment_of(&mut segment, part, start + own);
        if self.ts
            && let Some(part) = segment.parts.first_mut()
        {
            part.bytes = Bytes::from(oxrtc_mpegts::rewound(&part.bytes));
        }
        // Counted from now on, listed or waiting: the session's memory share
        // (D45) holds the copy while it waits for a sound frame too.
        self.size += segment.size;
        if self.sound_first {
            self.alone = Alone::Pending(segment);
        } else {
            self.list_first(segment);
        }
    }

    /// A frame of a track other than the lead: into the first segment of
    /// its own while it waits for one, which is then listed - moved there,
    /// not copied (FFmpeg reading both segments got that sound twice, "non
    /// monotonically increasing dts"); whether it was taken.
    pub(super) fn sound_into_first(&mut self, chunks: &[(bool, Bytes)]) -> bool {
        if !matches!(self.alone, Alone::Pending(_)) {
            return false;
        }
        let Alone::Pending(mut segment) = std::mem::replace(&mut self.alone, Alone::Spent) else { return false };
        if let Some(part) = segment.parts.first_mut() {
            let mut bytes = BytesMut::from(part.bytes.as_ref());
            for (_, chunk) in chunks {
                let at = bytes.len();
                bytes.extend_from_slice(chunk);
                part.other.push(at..bytes.len());
                segment.size += chunk.len();
                self.size += chunk.len();
            }
            part.bytes = bytes.freeze();
        }
        self.list_first(segment);
        true
    }

    /// The first segment of its own still waiting when the segment after it
    /// is complete: given up (that one is a player's first complete segment,
    /// as without it).
    pub(super) fn drop_pending_first(&mut self) {
        if let Alone::Pending(segment) = &self.alone {
            self.size = self.size.saturating_sub(segment.size);
            self.alone = Alone::Spent;
        }
    }

    /// Whether the newest complete segment is the first keyframe alone.
    pub(crate) fn only_first_alone(&self) -> bool {
        self.first_alone.is_some() && self.last_segment() == self.first_alone
    }

    fn list_first(&mut self, segment: Segment) {
        self.first_alone = Some(segment.msn);
        // Not the longest segment's measure, nor the part target's: both are
        // read from the segments of the camera's own groups of pictures.
        self.done.push_back(segment);
    }
}

#[cfg(test)]
#[path = "window_first_tests.rs"]
mod tests;
