//! The sound side of two-way audio (F12A2, D66): what a browser's microphone,
//! a file or a synthesized voice sends is turned into what a camera's speaker
//! takes, in process, with no FFmpeg for the formats the audio crate has.
//!
//! - [`codec`]: the formats a line reads (A-law, mu-law, L16, Opus, G.722,
//!   G.726) and writes (the same, one channel), and their coders.
//! - [`jitter`]: a reorder buffer of at most five frames or 100 ms.
//! - [`feeder`]: the chain of one line: reorder, loss concealment, decode,
//!   volume, levels, resample, cut to the speaker's `ptime`, encode.
//! - [`pace`]: a frame never goes more than `max_lead` ahead of real time.
//! - [`levels`]: peak and RMS per 100 ms.
//! - [`converter`]: [`AudioAdapter`], which the binary hands to the hub.
//!
//! Like `oxrtc-mp4` and `oxrtc-depacketize` this is a helper crate: it
//! depends on the core and on the audio crate, performs no network I/O, and
//! the protocol crates reach it only through the hub's adapter, so that
//! protocol crates still depend on nothing but the core.
//!
//! go2rtc 1.9.15 does no sound conversion for talk (the browser sends the
//! camera's own codec, README.md:444: its `RepackG711` only changes the packet
//! size); MediaMTX 1.21.3 has no two-way audio. Here any input goes to any
//! speaker format.
#![forbid(unsafe_code)]

pub mod codec;
pub mod converter;
pub mod feeder;
pub mod jitter;
pub mod levels;
pub mod pace;

pub use converter::{AudioAdapter, LineConverter};
pub use feeder::{Feeder, FeederStats, Settings};

/// The harness of the fuzz target (`fuzz/`) and its stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
