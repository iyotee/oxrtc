//! The model of the Low-Latency HLS tags (RFC 8216bis): parts, preload hints,
//! rendition reports, server control and delta updates. Plain data.

use std::sync::Arc;

use crate::media::{ByteRange, Key, Map};

/// `EXT-X-PART`: a piece of a segment, published before the segment is whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The URI as written.
    pub uri: String,
    /// `DURATION`, in whole microseconds.
    pub duration_us: u64,
    /// `INDEPENDENT=YES`: it starts with a keyframe.
    pub independent: bool,
    /// `BYTERANGE`, with the offset resolved (an omitted offset follows the
    /// previous range of the same resource).
    pub byte_range: Option<ByteRange>,
    /// `GAP=YES`: there is no media here.
    pub gap: bool,
}

/// The segment being built at the end of a Low-Latency playlist: its parts are
/// listed, its `EXTINF` and URI are not yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSegment {
    /// The parts published so far.
    pub parts: Vec<Part>,
    /// The `EXT-X-MAP` in force.
    pub map: Option<Arc<Map>>,
    /// The `EXT-X-KEY`s in force.
    pub keys: Arc<[Key]>,
    /// `EXT-X-DISCONTINUITY` before it.
    pub discontinuity: bool,
    /// `EXT-X-PROGRAM-DATE-TIME`, as microseconds since the Unix epoch.
    pub program_date_time_us: Option<i64>,
    /// `EXT-X-BITRATE` in force.
    pub bitrate_kbps: Option<u64>,
    /// `EXT-X-GAP`.
    pub gap: bool,
}

/// What `EXT-X-PRELOAD-HINT` announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintKind {
    /// The next part.
    Part,
    /// The next initialisation section.
    Map,
}

/// `EXT-X-PRELOAD-HINT`: a resource the origin will serve, which may be asked
/// for before it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreloadHint {
    /// `TYPE`.
    pub kind: HintKind,
    /// The URI as written.
    pub uri: String,
    /// `BYTERANGE-START`, 0 when a length is given with no start.
    pub start: Option<u64>,
    /// `BYTERANGE-LENGTH`; absent: to the end of the resource.
    pub length: Option<u64>,
}

/// `EXT-X-RENDITION-REPORT`: how far another rendition's playlist has got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenditionReport {
    /// The other playlist, as written.
    pub uri: String,
    /// `LAST-MSN`.
    pub last_msn: u64,
    /// `LAST-PART`.
    pub last_part: Option<u64>,
}

/// `EXT-X-SERVER-CONTROL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ServerControl {
    /// `CAN-BLOCK-RELOAD=YES`: a reload may name the segment (and part) it
    /// waits for.
    pub can_block_reload: bool,
    /// `CAN-SKIP-UNTIL`: a delta update may skip segments older than this far
    /// from the end.
    pub can_skip_until_us: Option<u64>,
    /// `CAN-SKIP-DATERANGES=YES`.
    pub can_skip_dateranges: bool,
    /// `HOLD-BACK`.
    pub hold_back_us: Option<u64>,
    /// `PART-HOLD-BACK`.
    pub part_hold_back_us: Option<u64>,
}

/// `EXT-X-SKIP`: this playlist is a delta update, its first segments are the
/// ones the client already holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Skip {
    /// `SKIPPED-SEGMENTS`.
    pub segments: u64,
    /// `RECENTLY-REMOVED-DATERANGES`: ids removed since the client's copy.
    pub recently_removed: Vec<String>,
}
