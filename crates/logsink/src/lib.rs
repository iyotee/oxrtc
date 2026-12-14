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
//! | [`queue`] | A bounded, lossy queue from a writer thread's caller to the thread itself |
#![forbid(unsafe_code)]

pub mod line;
pub mod queue;

pub use tracing_core::Level;
