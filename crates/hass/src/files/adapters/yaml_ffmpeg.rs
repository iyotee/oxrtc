//! The `ffmpeg` camera platform of `configuration.yaml`: an FFmpeg input.
//!
//! Verified against Home Assistant 2026.11.3, `components/ffmpeg/camera.py`:
//! `FFmpegCamera.stream_source` returns `self._input.split(" ")[-1]`, the last
//! word of `input` as split on single spaces (`-rtsp_transport tcp -i
//! rtsp://cam/x` is `rtsp://cam/x`). `extra_arguments` only shapes the picture
//! Home Assistant takes itself, not the stream, and is not read. go2rtc
//! reads no YAML at all.

use oxrtc_core::spec::SourceSpec;
use serde_json::{Map, Value};

use super::Built;
use crate::files::Shape;

/// The name Home Assistant gives the camera when the YAML has none
/// (`DEFAULT_NAME`, line 29).
pub(super) const DEFAULT_NAME: &str = "FFmpeg";

pub(super) fn build(config: &Map<String, Value>) -> Built {
    let Some(input) = config.get("input").and_then(Value::as_str) else {
        return Built::Unsupported("the camera has no input".to_owned());
    };
    // Python's `split(" ")`: single spaces, the last piece. A newline or a tab
    // a block scalar leaves at the end is not part of an address.
    let last = input.trim().rsplit(' ').next().unwrap_or_default().trim();
    let Some((scheme, _)) = last.split_once("://") else {
        return Built::Unsupported("the last word of input is not an address (a device or a file)".to_owned());
    };
    if scheme.len() < 2 {
        return Built::Unsupported("the last word of input is not an address".to_owned());
    }
    match SourceSpec::parse(last) {
        Ok(spec) => Built::Static { spec, shape: Shape::Stream },
        Err(error) => Built::Unsupported(format!("the last word of input is not a usable source ({error})")),
    }
}
