//! The log's pure building blocks for oxrtc (F22, `apps/oxrtc/src/logging/`):
//! what builds one bounded line of text and what queues lines to a sink
//! without ever blocking the caller. No oxrtc crate and no tokio in this
//! crate's graph: a line builder here is usable from `apps/oxrtc`, from a
//! future sink crate, and from a fuzz target, without pulling in the
//! runtime or the subscriber.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`line`] | Bounds and the go2rtc-shaped text line (level, module, message, fields) |
//! | [`queue`] | A bounded, lossy queue from a writer thread's caller to the thread itself (one per sink) |
//! | [`sink`] | What a queue writes to: a line, a reopen, a notice of its own |
//! | [`file`] | The file sink: append, mode 0640, share-delete, built-in rotation |
//! | [`rotation`] | The names a rotation moves, as a pure function |
//! | [`time`] | An instant shown as `log.time` says: the clock, RFC 3339, an epoch number |
//! | [`format`] | The four line layouts: `text`, `color`, `json`, `jsonl`, every secret scrubbed |
#![forbid(unsafe_code)]

pub mod file;
pub mod format;
/// The harness of the fuzz target `fuzz/fuzz_targets/log_line.rs` and its
/// property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
pub mod line;
pub mod queue;
pub mod rotation;
pub mod sink;
pub mod time;

pub use tracing_core::Level;
