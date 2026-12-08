//! Recording for oxrtc: which streams record and how they are cut.
//!
//! A feature crate like `oxrtc-mp4`: it reads the core's streams as any
//! consumer does and writes through `oxrtc-mp4`; it knows no protocol and no
//! network.
#![forbid(unsafe_code)]

pub mod section;
pub mod select;

pub use section::{Format, Fsync, RecordOverrides, RecordSection, RecordSettings};
pub use select::{By, SelectError, Selector};
