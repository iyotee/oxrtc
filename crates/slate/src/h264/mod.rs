//! The H.264 slate (F24 G2): a picture of the slate's text coded as H.264
//! without an encoder.
//!
//! - [`sps`]: reads the fields a slate needs from a camera's SPS (hostile
//!   input, read with a bounded reader).
//! - [`params`]: writes the slate's own SPS and PPS at the camera's profile,
//!   level and size.
//! - [`cavlc`]: the few CAVLC codes a flat macroblock needs.
//! - [`picture`]: the IDR picture (Intra16x16 background, `I_PCM` text) and the
//!   skipped P picture.
//! - [`update`]: the P picture that changes the text (`I_PCM` macroblocks for
//!   the ones that differ, skipped for the rest).
//! - [`run`]: the generator ([`oxrtc_core::GapRun`]).

pub mod bitwriter;
pub mod cavlc;
pub mod dc;
pub mod params;
pub mod picture;
pub mod run;
pub mod sps;
pub mod update;

pub use params::Params;
pub use run::H264Slate;
pub use sps::{SpsError, SpsInfo};
