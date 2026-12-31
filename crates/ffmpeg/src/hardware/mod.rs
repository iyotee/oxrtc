//! Hardware video encoders (F16-FFSRC, stream ffhw).
//!
//! - [`engine`]: the engines, the codecs and go2rtc's probe lines per platform.
//! - [`probe`]: [`HardwareProbe`], which tries each engine with one real
//!   second of encoding and remembers the answer.
//!
//! - [`transform`]: what an engine changes in a source's arguments, go2rtc's
//!   `MakeHardware` (`#hardware`, FFHW3), and [`Request`], what the source asks.

pub(crate) mod access;
mod engine;
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) mod fuzz;
mod probe;
mod request;
pub(crate) mod run;
pub(crate) mod transform;

pub use engine::{Codec, Engine, Platform, Probe};
pub use probe::{HardwareProbe, LIMIT, PARALLEL, ProbeRow, RETRY, TTL, WHY_BYTES};
pub use request::Request;

/// The FFmpeg of `OXRTC_FFMPEG` or this PC's default, `None` (the test skips)
/// when it is not there.
#[cfg(test)]
pub(crate) fn real_ffmpeg() -> Option<std::path::PathBuf> {
    let default = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";
    let bin = std::path::PathBuf::from(std::env::var("OXRTC_FFMPEG").unwrap_or_else(|_| default.to_owned()));
    if bin.is_file() || std::env::var_os("OXRTC_FFMPEG").is_some() {
        Some(bin)
    } else {
        crate::skip(&format!("{} not found (set OXRTC_FFMPEG)", bin.display()));
        None
    }
}
