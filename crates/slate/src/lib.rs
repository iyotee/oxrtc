//! The generators of oxrtc's always-available streams (F24): what a stream
//! shows and plays while its source is away.
//!
//! - [`template`]: the slate's text, with placeholders (`%name`, `%elapsed`...)
//!   expanded into bounded, printable text.
//! - [`font`]: an original 7 x 9 bitmap font, drawn for this project.
//! - [`canvas`]: a bounded 4:2:0 picture (limited-range BT.709) the text is
//!   laid out on, centred, up to 4 lines.
//! - [`h264`]: the H.264 slate: a reader of the camera's SPS, a writer of
//!   parameter sets and of IDR and skipped pictures, and the generator.
//! - [`text`]: what a slate says for each cause.
//! - [`audio`]: silence of every sound codec a slate carries, one frame at a
//!   time at the codec's own cadence.
//!
//! No network and no FFmpeg: a generator is arithmetic on bytes. Every input
//! (a template, a stream's name, a size) comes from the configuration file,
//! the API or a camera's own declaration, so every one is bounded and nothing
//! panics on it.
#![forbid(unsafe_code)]

pub mod audio;
mod audio_mpeg;
pub mod canvas;
pub mod font;
pub mod h264;
pub mod layout;
pub mod template;
pub mod text;

/// The harness of the fuzz target (`fuzz/`) and its stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
