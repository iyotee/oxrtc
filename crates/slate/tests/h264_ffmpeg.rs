//! The H.264 slate read by real FFmpeg (the real path): the SPS of a real x264
//! encode (Baseline, Main, High, cropped and not) becomes a slate at the same
//! profile, level and size, and FFmpeg decodes IDR and skipped pictures to
//! exactly the canvas the writer drew, with `-xerror`. Skipped when FFmpeg is
//! absent; where `OXRTC_NO_SKIP` is set (CI) a skip is a failure.
#![allow(missing_docs, dead_code, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use oxrtc_core::{Codec, CodecParams, GapCause, GapConfig, GapRequest, GapRun, TrackInfo};
use oxrtc_slate::canvas::{Canvas, Rgb};
use oxrtc_slate::h264::picture::{encode_idr, encode_skip};
use oxrtc_slate::h264::{H264Slate, Params, SpsInfo};

const TIMEOUT: Duration = Duration::from_secs(120);

/// The NAL units of an Annex B stream (header byte included).
fn split_annexb(data: &[u8]) -> Vec<Vec<u8>> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |next| next - 3);
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        out.push(data[start..end].to_vec());
    }
    out
}

fn annexb(nals: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in nals {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
    }
    out
}

/// The NAL units of one length-prefixed access unit.
fn avcc_nals(data: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 4 <= data.len() {
        let len = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        out.push(data[at + 4..at + 4 + len].to_vec());
        at += 4 + len;
    }
    out
}

/// One x264 picture at `width` x `height`: its SPS and the file it came from.
async fn camera(dir: &Path, width: u32, height: u32, profile: &str, extra: &str) -> (Vec<u8>, PathBuf) {
    let ffmpeg = tools::ffmpeg().unwrap();
    let out = dir.join(format!("cam-{width}x{height}-{profile}.h264"));
    let size = format!("{width}x{height}");
    let source = format!("testsrc=size={size}:rate=10");
    let mut args = vec![
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        &source,
        "-frames:v",
        "1",
        "-c:v",
        "libx264",
        "-profile:v",
        profile,
        "-pix_fmt",
        "yuv420p",
    ];
    if !extra.is_empty() {
        args.extend_from_slice(&["-x264-params", extra]);
    }
    let out_text = out.to_str().unwrap().to_owned();
    args.extend_from_slice(&["-f", "h264", "-y", &out_text]);
    let (ok, _, err) = tools::run(&ffmpeg, &args, TIMEOUT).await;
    assert!(ok, "x264 {size} {profile}: {err}");
    let nals = split_annexb(&std::fs::read(&out).unwrap());
    let sps = nals.into_iter().find(|n| n[0] & 0x1f == 7).expect("an SPS");
    (sps, out)
}

/// What ffprobe says of a stream: profile, level, width, height.
async fn probe(file: &Path) -> String {
    let ffprobe = tools::ffprobe().unwrap();
    let file = file.to_str().unwrap().to_owned();
    let args = [
        "-v",
        "error",
        "-show_entries",
        "stream=profile,level,width,height,pix_fmt,color_space,color_range",
        "-of",
        "default=nw=1",
        &file,
    ];
    let (ok, out, err) = tools::run(&ffprobe, &args, TIMEOUT).await;
    assert!(ok, "ffprobe: {err}");
    let mut lines: Vec<&str> = out.lines().collect();
    lines.sort_unstable();
    lines.join(" ")
}

/// Decodes `file` (Annex B) to raw 4:2:0 pictures, failing on any message.
async fn decode(dir: &Path, file: &Path) -> Vec<u8> {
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
fn visible(canvas: &Canvas) -> Vec<u8> {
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

/// A canvas with a coloured background, text, and rectangles that start and
/// end off macroblock boundaries (so that flat macroblocks have neighbours
/// whose edges are not background).
fn drawn(width: usize, height: usize, variant: usize) -> Canvas {
    let backgrounds = [
        Rgb(0x20, 0x20, 0x20),
        Rgb(0, 0, 0),
        Rgb(255, 255, 255),
        Rgb(0x10, 0x30, 0xA0),
        Rgb(0xC0, 0x20, 0x20),
        Rgb(0x80, 0x80, 0x80),
    ];
    let mut canvas = Canvas::new(width, height, backgrounds[variant % backgrounds.len()]).unwrap();
    canvas.fill_rect(0, 0, 128, 20, Rgb(0x30, 0x90, 0x30));
    canvas.fill_rect(13, 7, width / 3, height / 4, Rgb(0xE0, 0x80, 0x10));
    // Its right edge is a macroblock boundary: the macroblock beyond predicts from ink.
    canvas.fill_rect(10, height / 2 + 1, 118, 40, Rgb(0x20, 0xA0, 0xE0));
    canvas.fill_rect(width / 2 + 3, height / 2 + 5, width / 5, height / 6, Rgb(0x10, 0xE0, 0x60));
    canvas.fill_rect(width.saturating_sub(9), 0, 9, height, Rgb(0xFF, 0x00, 0xFF));
    canvas.draw_text("CAMERA 1\nIS OFFLINE", Rgb(0xF0, 0xF0, 0xF0));
    canvas
}

#[tokio::test]
async fn thirty_shapes_decode_to_the_canvas_the_writer_drew() {
    if tools::ffmpeg().is_none() || tools::ffprobe().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // (width, height, x264 profile, x264 params): the camera's SPS.
    let mut shapes: Vec<(u32, u32, &str, &str)> = vec![
        (16, 16, "baseline", ""),
        (32, 16, "main", ""),
        (64, 48, "high", ""),
        (176, 144, "baseline", ""),
        (320, 240, "main", ""),
        (320, 240, "high", "bframes=0"),
        (640, 360, "high", ""),
        (640, 480, "baseline", ""),
        (854, 480, "main", ""),
        (1280, 720, "baseline", ""),
        (1280, 720, "main", ""),
        (1280, 720, "high", ""),
        (1920, 1080, "baseline", ""),
        (1920, 1080, "main", ""),
        (1920, 1080, "high", ""),
        (1920, 1088, "high", ""),
        (2560, 1440, "high", ""),
        (3840, 2160, "high", ""),
        (330, 202, "main", ""),
        (98, 66, "baseline", ""),
    ];
    // Ten more with no camera at all: the default SPS at each size.
    let defaults = [
        (16, 16),
        (176, 144),
        (640, 360),
        (1280, 720),
        (1920, 1080),
        (3840, 2160),
        (322, 98),
        (48, 1080),
        (16, 32),
        (1920, 1088),
    ];
    let mut done = 0usize;
    for (n, (width, height, profile, extra)) in shapes.drain(..).enumerate() {
        let (sps, file) = camera(dir.path(), width, height, profile, extra).await;
        let info = SpsInfo::parse(&sps).unwrap();
        assert_eq!((info.width, info.height), (width, height), "{width}x{height} {profile}: size read");
        assert!(info.usable(), "{width}x{height} {profile}");
        let params = Params::after_camera(Some(&sps), (1280, 720));
        assert_eq!((params.width, params.height), (width, height));
        assert_eq!((params.profile, params.level), (info.profile, info.level), "{width}x{height} {profile}");
        verify(dir.path(), &params, n, Some(&file)).await;
        done += 1;
    }
    for (n, (width, height)) in defaults.into_iter().enumerate() {
        let params = Params::after_camera(None, (width, height));
        verify(dir.path(), &params, n + 20, None).await;
        done += 1;
    }
    assert_eq!(done, 30);
}

/// Writes one IDR and three skips for `params`, decodes them, and compares.
async fn verify(dir: &Path, params: &Params, variant: usize, camera: Option<&Path>) {
    let canvas = drawn(params.width as usize, params.height as usize, variant);
    let (sps, pps) = (params.sps_nal(), params.pps_nal());
    let idr = encode_idr(params, &canvas, 0, usize::MAX).expect("an IDR");
    let skips: Vec<Vec<u8>> = (1..=3).map(|n| encode_skip(params, n)).collect();
    let mut units: Vec<&[u8]> = vec![&sps, &pps, &idr];
    units.extend(skips.iter().map(Vec::as_slice));
    let file = dir.join("slate.h264");
    std::fs::write(&file, annexb(&units)).unwrap();
    let decoded = decode(dir, &file).await;
    let expected = visible(&canvas);
    let label = format!("{}x{} profile {} level {}", params.width, params.height, params.profile, params.level);
    assert_eq!(decoded.len(), expected.len() * 4, "{label}: four pictures");
    for (n, picture) in decoded.chunks(expected.len()).enumerate() {
        if picture != expected.as_slice() {
            let first = picture.iter().zip(&expected).position(|(a, b)| a != b).unwrap();
            panic!("{label}: picture {n} differs from the canvas, first at byte {first}");
        }
    }
    if let Some(camera) = camera {
        let (theirs, ours) = (probe(camera).await, probe(&file).await);
        let keep = |s: &str| {
            s.split(' ')
                .filter(|f| ["profile=", "level=", "width=", "height="].iter().any(|key| f.starts_with(key)))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(keep(&ours), keep(&theirs), "{label}: ffprobe reports the camera's profile, level and size");
    }
}

fn request(sps: Option<&[u8]>, width: u32, height: u32) -> GapRequest {
    let mut config = GapConfig::default();
    (config.width, config.height) = (width, height);
    // These pictures are the same all through: no clock (the next test makes it tick).
    config.clock = false;
    let mut track = TrackInfo::video(Codec::H264);
    if let Some(sps) = sps {
        track = track.with_params(CodecParams::H264 { sps: sps.to_vec().into(), pps: bytes::Bytes::new() });
    }
    GapRequest {
        stream: "porch".to_owned(),
        cause: GapCause::Away,
        shape: vec![track],
        since: SystemTime::now(),
        config: Arc::new(config),
    }
}

#[tokio::test]
async fn the_generator_makes_a_decodable_stream_with_a_keyframe_every_two_seconds() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (sps, _) = camera(dir.path(), 640, 360, "high", "").await;
    for sps in [Some(sps.as_slice()), None] {
        let mut slate = H264Slate::open(&request(sps, 1280, 720)).unwrap();
        let mut frames = Vec::new();
        let mut at = Duration::ZERO;
        while at <= Duration::from_secs(5) {
            slate.poll(at, &mut frames);
            at += Duration::from_millis(40);
        }
        assert_eq!(frames.len(), 51, "ten pictures a second for five seconds, the first at once");
        let keys: Vec<usize> = frames.iter().enumerate().filter(|(_, f)| f.keyframe).map(|(i, _)| i).collect();
        assert_eq!(keys, vec![0, 20, 40]);
        for (n, frame) in frames.iter().enumerate() {
            assert_eq!(frame.pts, n as i64 * 9000);
        }
        let mut stream = Vec::new();
        for frame in &frames {
            let nals = avcc_nals(&frame.data);
            let refs: Vec<&[u8]> = nals.iter().map(Vec::as_slice).collect();
            stream.extend(annexb(&refs));
        }
        let file = dir.path().join("run.h264");
        std::fs::write(&file, &stream).unwrap();
        if let Some(keep) = std::env::var_os("OXRTC_SLATE_DUMP").filter(|_| sps.is_some()) {
            // The stream a browser proof (WebCodecs in headless Edge) reads.
            std::fs::copy(&file, keep).unwrap();
        }
        let decoded = decode(dir.path(), &file).await;
        let (w, h) = slate.size();
        let size = (w * h * 3 / 2) as usize;
        assert_eq!(decoded.len(), size * 51);
        let first = &decoded[..size];
        assert!(decoded.chunks(size).all(|picture| picture == first), "every picture is the first");
    }
}

/// The annex B stream of `frames`.
fn stream_of(frames: &[oxrtc_core::GapFrame]) -> Vec<u8> {
    let mut stream = Vec::new();
    for frame in frames {
        let nals = avcc_nals(&frame.data);
        let refs: Vec<&[u8]> = nals.iter().map(Vec::as_slice).collect();
        stream.extend(annexb(&refs));
    }
    stream
}

#[tokio::test]
async fn every_decoded_picture_is_the_canvas_drawn_for_it_across_clock_ticks_and_causes() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (sps, _) = camera(dir.path(), 1920, 1080, "high", "").await;
    // Away since 59 min 55 s: the clock rolls to the hour (a longer line, a different shape) at 5 s.
    for (sps, width, height, seconds) in [(None, 640, 360, 14u64), (Some(sps.as_slice()), 1280, 720, 14)] {
        let mut req = request(sps, width, height);
        req.config = Arc::new({
            let mut config = (*req.config).clone();
            config.clock = true;
            config.text.failed = Some("%name\nFAILED".to_owned());
            config
        });
        req.since = SystemTime::now() - Duration::from_secs(3595);
        let mut slate = H264Slate::open(&req).unwrap();
        let (mut frames, mut expected) = (Vec::new(), Vec::new());
        for n in 0..seconds * 10 {
            if n == 30 {
                slate.update(GapCause::Failed, SystemTime::now());
            }
            if n == 90 {
                slate.update(GapCause::Away, SystemTime::now());
            }
            let before = frames.len();
            slate.poll(Duration::from_millis(n * 100), &mut frames);
            assert_eq!(frames.len(), before + 1);
            expected.push(visible(slate.canvas()));
        }
        let small = frames.iter().filter(|f| !f.keyframe && f.data.len() > 24).count();
        assert!(small >= 6, "the clock and the causes made {small} P pictures with text");
        let file = dir.path().join("ticks.h264");
        std::fs::write(&file, stream_of(&frames)).unwrap();
        let decoded = decode(dir.path(), &file).await;
        let (w, h) = slate.size();
        let size = (w * h * 3 / 2) as usize;
        assert_eq!(decoded.len(), size * frames.len());
        for (n, (got, want)) in decoded.chunks(size).zip(&expected).enumerate() {
            assert!(got == want.as_slice(), "picture {n} of {width}x{height} is not the canvas drawn for its text");
        }
        let texts: std::collections::BTreeSet<Vec<u8>> = expected.iter().cloned().collect();
        assert!(texts.len() >= 7, "{} distinct pictures", texts.len());
    }
}
