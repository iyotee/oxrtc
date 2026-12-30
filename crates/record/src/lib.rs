//! Recording for oxrtc: which streams record, how each is cut into parts and
//! segments, and where they go.
//!
//! A [`Manager`] keeps one recorder for each stream `record:` selects
//! ([`Selector`]). A recorder is a consumer of its stream of the recorder
//! class, so it appears in the stream's listing, holds an on-demand source
//! open and loses frames instead of costing memory when it falls behind. What
//! it reads becomes an init segment and `moof`/`mdat` parts (`oxrtc-mp4`),
//! cut into segments, handed to a [`SegmentSink`].
//!
//! A feature crate like `oxrtc-mp4`: it reads the core's streams as any
//! consumer does and writes through `oxrtc-mp4` and the on-disk contract of
//! `oxrtc-recstore`; it knows no protocol and no
//! network.
#![forbid(unsafe_code)]

pub mod events;
pub mod file;
mod interleave;
pub mod manager;
#[cfg(any(test, feature = "testing"))]
pub mod memory;
mod muxer;
mod recorder;
pub mod section;
mod segmenter;
pub mod select;
pub mod sink;
mod splice;
pub mod status;

pub use events::{EVENTS_PENDING, Events, RecordEvent};
pub use file::{FileSink, FileSinks, check_path, io_threads, path_warning};
pub use manager::{Manager, RECONCILE_EVERY};
pub use recorder::CONSUMER_KIND;
pub use section::{
    DEFAULT_MAX_STREAMS, DEFAULT_MIN_FREE_MIB, DEFAULT_PART, DEFAULT_PATH, DEFAULT_SEGMENT, Format, Fsync,
    MAX_DELETE_AFTER_SECONDS, MAX_MAX_STREAMS, MAX_MIN_FREE_MIB, MAX_PART_MIB, MAX_PATH_BYTES, MAX_STORE_MIB,
    PART_RANGE_MS, RecordOverrides, RecordSection, RecordSettings, SEGMENT_RANGE_SECONDS,
};
pub use select::{By, SelectError, Selector};
pub use sink::{EndReason, NoDisk, Part, SegmentEnd, SegmentSink, SegmentStart, SinkError, SinkFactory};
pub use status::{SegmentSummary, State, Stats, Status};
