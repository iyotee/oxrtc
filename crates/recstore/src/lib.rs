//! The on-disk contract of oxrtc's recordings, which is MediaMTX's: each reads
//! the other's tree.
//!
//! | Part | What |
//! |---|---|
//! | [`PathTemplate`] | `record.path`: a segment's path made of a stream and a time, and read back |
//! | [`Platform`], [`case_clash`] | a stream name as a part of a file name |
//! | [`Mtxi`] | the box that tells a segment is the next of the same run |
//! | [`walk()`], [`case_twin`] | a recording tree looked through within bounds, no link followed |
//! | [`Store`], [`Probe`] | the segments on disk, their headers read once, their weight |
//! | [`concatenate`], [`clamp`] | the spans a list answers, MediaMTX's rules |
//!
//! No network, no clock and no dependency on the core; nothing here writes.
#![forbid(unsafe_code)]

mod cache;
mod codec;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
mod header;
mod ledger;
mod mtxi;
mod name;
mod spans;
mod store;
mod template;
mod walk;

pub use codec::SegmentName;
pub use header::{Header, Probe, Run};
/// The time zone a template's local times are in.
pub use jiff::tz::TimeZone;
pub use ledger::Usage;
pub use mtxi::{MAX_INIT_BYTES, MTXI_LEN, Mtxi};
pub use name::{MAX_COMPONENT_LEN, MAX_NAME_LEN, Platform, case_clash, is_device_name, is_stream_name};
pub use spans::{LEGACY_GAP, Moment, Span, clamp, concatenate};
pub use store::{INDEX_ENTRIES, READERS, Segment, Store, StoreLimits, StoreStats, StreamUsage};
pub use template::{Container, MAX_TEMPLATE_BYTES, MAX_VARIABLES, PathTemplate, TemplateError};
pub use walk::{Found, MAX_DEPTH, MAX_ENTRIES, WalkLimits, WalkStats, case_twin, walk};
