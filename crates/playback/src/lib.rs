//! Playback of recordings: what a request asks, as MediaMTX 1.21.3's playback
//! server reads it, and what answers it.
//!
//! | Part | What |
//! |---|---|
//! | [`query`] | the query of `list` and `get`: the name, the times, the duration, the format, with MediaMTX's words |
//! | [`WallTime`], [`duration`] | RFC 3339 and durations, read as Go reads them |
//! | [`Catalog`], [`NoRecordings`] | the recordings there are, and their media |
//! | [`answer`] | the bodies, byte for byte MediaMTX's |
//! | [`answer_streams`] | the bodies of every stream's recordings (MediaMTX's control API v3, with oxrtc's fields) |
//!
//! No HTTP types, no network and no file: the API serves the routes, and a
//! catalog reads the store.
#![forbid(unsafe_code)]

pub mod answer;
pub mod answer_streams;
mod catalog;
pub mod duration;
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
mod go;
pub mod query;
mod time;

pub use catalog::{Catalog, CatalogError, Chunks, FileSegment, Media, NoRecordings, Span, StreamSummary};
pub use query::{Cut, Format, Page, Params, Range};
pub use time::{WallTime, civil_from_days};
