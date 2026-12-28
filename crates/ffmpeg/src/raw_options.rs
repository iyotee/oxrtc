//! A `stream.y4m` request as FFmpeg's arguments (F16 FFRAW3): the `-vf` chain
//! and the `-pix_fmt` of what [`RawOptions`] asks.

use oxrtc_core::raw_video::{PixelFormat, RawOptions};

use crate::stills::shape_filters;

/// FFmpeg's name of a pixel format.
#[must_use]
pub(crate) fn pix_fmt(format: PixelFormat) -> &'static str {
    match format {
        PixelFormat::Gray8 => "gray",
        PixelFormat::Yuv420p => "yuv420p",
        PixelFormat::Yuv422p => "yuv422p",
        PixelFormat::Yuv444p => "yuv444p",
    }
}

/// The `-vf` chain: the rate first (less to scale), then the shape, then the
/// scale down to `max_pixels` where a picture is over it, to even sides,
/// aspect kept. FFmpeg's expression is quoted, so its commas are not the
/// chain's.
#[must_use]
pub(crate) fn filters(options: &RawOptions) -> Vec<String> {
    let mut chain = vec![format!("fps={}", options.fps.max(1))];
    chain.extend(shape_filters(options.shape));
    let max = options.max_pixels.max(4);
    let side = |own: &str| format!("if(gt(iw*ih,{max}),max(2,trunc({own}*sqrt({max}/(iw*ih))/2)*2),{own})");
    chain.push(format!("scale=w='{}':h='{}'", side("iw"), side("ih")));
    chain
}

#[cfg(test)]
#[path = "raw_options_tests.rs"]
mod tests;
