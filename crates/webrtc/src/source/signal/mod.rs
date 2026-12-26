//! The messages every WebSocket signalling dialect of a pulled source speaks,
//! written once and read without I/O (F29 WS1): each has a bounded decoder
//! that never panics and an encoder.
//!
//! Only go2rtc's own envelope is here so far ([`go2rtc`]); Amazon Kinesis',
//! OpenIPC's and SwitchBot's join it with their steps.

pub mod go2rtc;
