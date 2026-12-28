//! What an engine changes around the encoder, go2rtc's `MakeHardware`
//! (`internal/ffmpeg/hardware/hardware.go`) on the typed [`FilterChain`]
//! (F16 FFHW3).
//!
//! [`apply`] returns the flags that go in front of the input and rewrites the
//! filters; the caller puts the engine's template in place of the software
//! encoder's. Where go2rtc's line is known to fail, oxrtc takes the path that
//! decodes to system memory instead (every such place is marked `oxrtc:`).

use super::{Codec, Engine};
use crate::filters::chain::FilterChain;

/// go2rtc's `-hwaccel` lines, word for word.
const VAAPI: &str = "-hwaccel vaapi -hwaccel_output_format vaapi -hwaccel_flags allow_profile_mismatch";
const VAAPI_SOFTWARE_PIXELS: &str = "-hwaccel vaapi -hwaccel_output_format nv12 -hwaccel_flags allow_profile_mismatch";
const CUDA: &str = "-hwaccel cuda -hwaccel_output_format cuda";
const CUDA_SOFTWARE_PIXELS: &str = "-hwaccel cuda -hwaccel_output_format nv12";
const DXVA2: &str = "-hwaccel dxva2 -hwaccel_output_format dxva2_vld";
const VIDEOTOOLBOX: &str = "-hwaccel videotoolbox -hwaccel_output_format videotoolbox_vld";
const RKMPP: &str = "-hwaccel rkmpp -hwaccel_output_format drm_prime -afbc rga";
const RKMPP_SOFTWARE_PIXELS: &str = "-hwaccel rkmpp -hwaccel_output_format nv12 -afbc rga";

/// `fixPixelFormat`'s suffix: "good h264 pixel: yuv420p (tv, bt709)", where a
/// camera's `yuvj420p` (full range) or a webcam's `yuvj422p` is not.
const FIX_PIXEL_FORMAT: &str = "out_color_matrix=bt709:out_range=tv:format=nv12";

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_owned).collect()
}

/// The flags `engine` puts in front of the input for a transcode to `codec`,
/// after it has rewritten `filters` for the pictures it keeps on the device.
pub(crate) fn apply(engine: Engine, codec: Codec, filters: &mut FilterChain) -> Vec<String> {
    match engine {
        Engine::Vaapi => vaapi(codec, filters),
        Engine::Cuda => cuda(filters),
        Engine::Dxva2 => dxva2(filters),
        Engine::VideoToolbox => videotoolbox(filters),
        Engine::Rkmpp => rkmpp(filters),
        // Only the encoder: the pictures are decoded and filtered in system
        // memory and the encoder takes them (v4l2m2m, as go2rtc; amf and mf
        // too). QSV is opened as the probe opens it.
        Engine::Qsv => words("-init_hw_device qsv=hw"),
        Engine::V4l2m2m | Engine::Amf | Engine::Mf | Engine::Software => Vec::new(),
    }
}

fn vaapi(codec: Codec, filters: &mut FilterChain) -> Vec<String> {
    // oxrtc: a software-only filter (an inline `-vf`) takes the path of
    // `drawtext`, as every other engine below.
    if filters.has_prefix(&["drawtext="]) || filters.has_software() {
        // Software pixels for drawtext, scale and transpose.
        filters.add("hwupload");
        return words(VAAPI_SOFTWARE_PIXELS);
    }
    if codec == Codec::H264 {
        fix_pixel_format(filters);
    }
    filters.rename("scale=", |f| format!("scale_vaapi={}", tail(f, "scale=")));
    filters.rename("transpose=", |f| {
        if f == "transpose=1,transpose=1" {
            "transpose_vaapi=4".to_owned()
        } else {
            format!("transpose_vaapi={}", tail(f, "transpose="))
        }
    });
    // Does nothing when the input already comes as VA-API pictures; when it
    // does not, it uploads them in front of the hardware scale and transpose.
    filters.insert_first("format=vaapi|nv12,hwupload");
    words(VAAPI)
}

fn cuda(filters: &mut FilterChain) -> Vec<String> {
    // CUDA has no hardware transpose (go2rtc issue 389).
    if filters.has_prefix(&["drawtext=", "transpose="]) || filters.has_software() {
        // oxrtc: go2rtc ends the chain with `hwupload`, which FFmpeg 8.0.1
        // refuses here ("A hardware device reference is required to upload
        // frames to"), and NVENC reads the system-memory pictures itself, so
        // the chain stops where the filters stop (measured, FFHW3).
        return words(CUDA_SOFTWARE_PIXELS);
    }
    filters.rename("scale=", |f| format!("scale_cuda={}", tail(f, "scale=")));
    words(CUDA)
}

fn dxva2(filters: &mut FilterChain) -> Vec<String> {
    // oxrtc: go2rtc maps every picture to QSV and runs `transpose` and
    // `drawtext` on that, which FFmpeg refuses (its own test of the engine is
    // switched off). Those take software pictures, which the QSV encoder reads.
    if filters.has_prefix(&["drawtext=", "transpose="]) || filters.has_software() {
        return words("-hwaccel dxva2");
    }
    filters.rename("scale=", |f| format!("scale_qsv={}", tail(f, "scale=")));
    filters.insert_first("hwmap=derive_device=qsv,format=qsv");
    words(DXVA2)
}

fn videotoolbox(filters: &FilterChain) -> Vec<String> {
    // oxrtc: go2rtc leaves `scale=` and `transpose=` to run on VideoToolbox's
    // pictures (its test of the engine is switched off); a chain gets
    // software pictures, which the encoder reads.
    if filters.is_empty() { words(VIDEOTOOLBOX) } else { words("-hwaccel videotoolbox") }
}

fn rkmpp(filters: &mut FilterChain) -> Vec<String> {
    if filters.has_prefix(&["drawtext="]) || filters.has_software() {
        filters.add("hwupload");
        return words(RKMPP_SOFTWARE_PIXELS);
    }
    filters.rename("scale=", |f| format!("scale_rkrga={}:force_original_aspect_ratio=0", tail(f, "scale=")));
    filters.rename("transpose=", |f| {
        if f == "transpose=1,transpose=1" {
            "vpp_rkrga=transpose=4".to_owned()
        } else {
            format!("vpp_rkrga=transpose={}", tail(f, "transpose="))
        }
    });
    if !filters.is_empty() {
        filters.insert_first("format=drm_prime|nv12,hwupload");
    }
    words(RKMPP)
}

/// `fixPixelFormat`: the first `scale=` gets the colour fix, or one is added.
fn fix_pixel_format(filters: &mut FilterChain) {
    if !filters.rename_first("scale=", |f| format!("{f}:{FIX_PIXEL_FORMAT}")) {
        filters.add(format!("scale={FIX_PIXEL_FORMAT}"));
    }
}

/// What follows `prefix` in `filter`.
fn tail<'a>(filter: &'a str, prefix: &str) -> &'a str {
    filter.strip_prefix(prefix).unwrap_or(filter)
}

#[cfg(test)]
#[path = "transform_tests.rs"]
mod tests;
