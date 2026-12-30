//! What a [`Window`](crate::Window) answers: the events of a reload and why a
//! reload cannot be merged.

use std::sync::Arc;

use crate::ll::Part;
use crate::media::{Key, Map, Segment};

/// One part that was not there before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPart {
    /// Its segment's media sequence number.
    pub msn: u64,
    /// Its place in the segment, from 0.
    pub index: u32,
    /// The part.
    pub part: Part,
    /// The `EXT-X-MAP` in force.
    pub map: Option<Arc<Map>>,
    /// The `EXT-X-KEY`s in force.
    pub keys: Arc<[Key]>,
    /// The discontinuity sequence number of its segment.
    pub discontinuity_sequence: u64,
}

/// One segment that is now whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSegment {
    /// Its media sequence number.
    pub msn: u64,
    /// Its discontinuity sequence number.
    pub discontinuity_sequence: u64,
    /// How many of its parts were given as [`Event::Part`].
    pub parts_given: u32,
    /// The parts given make up the whole segment: there is nothing left to
    /// fetch. Otherwise the segment itself is what to read.
    pub complete_in_parts: bool,
    /// The segment, with the map and keys in force at it.
    pub segment: Segment,
}

/// What a reload brought, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The origin started over: every number seen before is void.
    Reset,
    /// This many segments left the window before they were seen.
    Missed(u64),
    /// The media that follows does not continue the media before it.
    Discontinuity {
        /// The first segment after the break.
        msn: u64,
        /// Its discontinuity sequence number.
        sequence: u64,
    },
    /// A part.
    Part(NewPart),
    /// A whole segment.
    Segment(NewSegment),
    /// `EXT-X-ENDLIST` appeared.
    Ended,
}

/// The answer of one reload.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Delta {
    /// What is new, in order.
    pub events: Vec<Event>,
    /// The playlist differs from the one before (the stall clock restarts).
    pub changed: bool,
    /// The playlist was older than one already seen and was ignored.
    pub stale: bool,
}

/// A reload that cannot be merged. The window is left as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WindowError {
    /// A delta update skips segments that are not held: reload in full.
    #[error("a delta update skips {missing} segments that are not held, from segment {first_msn}: reload in full")]
    CannotCover {
        /// The first segment the delta skips.
        first_msn: u64,
        /// How many of the skipped segments are not held.
        missing: u64,
    },
    /// A delta update leaves a byte range's offset to a skipped segment.
    #[error("a delta update leaves a byte range's offset to a segment it skips: reload in full")]
    DeltaRange,
    /// More segments than a window holds.
    #[error("more than {limit} segments in the window")]
    TooLarge {
        /// The limit that was hit.
        limit: usize,
    },
    /// A media sequence number that cannot be counted from.
    #[error("a media sequence number that is too large")]
    Sequence,
}
