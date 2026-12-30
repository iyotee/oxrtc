//! What the FFmpeg tests of the H.264 slate share: the framing and the decoder.

use std::path::Path;
use std::time::Duration;

use oxrtc_slate::canvas::Canvas;

use super::tools;

/// How long one FFmpeg run may take.
pub const TIMEOUT: Duration = Duration::from_secs(120);

pub fn annexb(nals: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in nals {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
    }
    out
}

/// The NAL units of one length-prefixed access unit.
pub fn avcc_nals(data: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 4 <= data.len() {
        let len = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        out.push(data[at + 4..at + 4 + len].to_vec());
        at += 4 + len;
    }
    out
}

/// Decodes `file` (Annex B) to raw 4:2:0 pictures, failing on any message.
pub async fn decode(dir: &Path, file: &Path) -> Vec<u8> {
    let ffmpeg = tools::ffmpeg().unwrap();
    let out = dir.join("decoded.yuv");
    let (input, output) = (file.to_str().unwrap().to_owned(), out.to_str().unwrap().to_owned());
    let args = [
        "-v",
        "error",
        "-xerror",
        "-i",
        &input,
        "-fps_mode",
        "passthrough",
        "-pix_fmt",
        "yuv420p",
        "-f",
        "rawvideo",
        "-y",
        &output,
    ];
    let (ok, _, err) = tools::run(&ffmpeg, &args, TIMEOUT).await;
    assert!(ok && err.trim().is_empty(), "ffmpeg decode: {err}");
    std::fs::read(&out).unwrap()
}

/// The visible part of `canvas` as one raw 4:2:0 picture.
pub fn visible(canvas: &Canvas) -> Vec<u8> {
    let (w, h, stride) = (canvas.width(), canvas.height(), canvas.coded_width());
    let mut out = Vec::new();
    for y in 0..h {
        out.extend_from_slice(&canvas.luma()[y * stride..y * stride + w]);
    }
    for plane in [canvas.cb(), canvas.cr()] {
        for y in 0..h / 2 {
            out.extend_from_slice(&plane[y * stride / 2..y * stride / 2 + w / 2]);
        }
    }
    out
}
