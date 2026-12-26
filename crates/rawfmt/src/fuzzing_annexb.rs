//! The harness of the `annexb_stream` fuzz target (`fuzz/`) and its property
//! tests: any bytes into the H.264 and H.265 reader, whole and cut. It returns
//! an error naming the invariant that broke; a panic is a defect by itself.

use oxrtc_core::Codec;
use oxrtc_core::frame::validate_avcc;

use crate::bitstream::Bitstream;
use crate::reader::{RawError, RawReader, ReaderOptions, Unit};

/// The most input a case reads.
const MAX_INPUT: usize = 96 * 1024;

/// What a reader gave for some bytes.
struct Given {
    /// (pts, keyframe, data) of each frame.
    frames: Vec<(i64, bool, Vec<u8>)>,
    tracks: usize,
}

fn run(codec: Codec, options: &ReaderOptions, data: &[u8], step: usize) -> Result<Given, String> {
    let mut reader = Bitstream::new(codec, options).map_err(|e| e.to_string())?;
    let mut units = Vec::new();
    let mut fed = 0;
    let mut failed: Option<RawError> = None;
    for piece in data.chunks(step) {
        fed += piece.len();
        if let Err(error) = reader.push(piece, &mut units) {
            failed = Some(error);
            break;
        }
        if reader.held() > fed * 2 + 16 {
            return Err(format!("{} bytes held after {fed} fed", reader.held()));
        }
    }
    if failed.is_none() {
        reader.finish(&mut units);
    }
    if let Some(error) = failed {
        return Err(format!("refused: {error}"));
    }
    let mut given = Given { frames: Vec::new(), tracks: 0 };
    for unit in units {
        match unit {
            Unit::Frame(frame) => given.frames.push((frame.pts, frame.keyframe, frame.data.to_vec())),
            Unit::Tracks(_) => given.tracks += 1,
            Unit::Discontinuity | Unit::Note(_) => {}
        }
    }
    Ok(given)
}

/// Any bytes, read at once and cut every `n` bytes (`n` from the first byte),
/// as H.264 or H.265, with the rate given or not and with a small bound on a
/// frame or not. Every frame is valid length-prefixed units and no longer than
/// the input, the times go forward, the first frame is a keyframe after the
/// track, nothing is held that was not fed; and where no bound is small, the
/// cut gives the same frames, tracks and refusal as the whole.
pub fn annexb_stream(input: &[u8]) -> Result<(), String> {
    let Some((&mode, rest)) = input.split_first() else { return Ok(()) };
    let codec = if mode & 1 == 0 { Codec::H264 } else { Codec::H265 };
    let step = usize::from(mode >> 1) % 97 + 1;
    let fixed = mode % 3 == 0;
    let small = mode % 5 == 0;
    let options = ReaderOptions {
        fps: fixed.then_some((25, 1)),
        max_frame_bytes: if small { 64 + usize::from(mode) } else { 0 },
        ..ReaderOptions::default()
    };
    let data = rest.get(..rest.len().min(MAX_INPUT)).unwrap_or_default();
    let cut = run(codec, &options, data, step);
    let whole = run(codec, &options, data, data.len().max(1));
    for given in [&cut, &whole].into_iter().flatten() {
        check(given, data.len(), small)?;
    }
    if !small {
        match (&whole, &cut) {
            (Ok(a), Ok(b)) => {
                let strip = |g: &Given| -> Vec<(Option<i64>, bool, Vec<u8>)> {
                    g.frames.iter().map(|(pts, key, d)| (fixed.then_some(*pts), *key, d.clone())).collect()
                };
                if strip(a) != strip(b) || a.tracks != b.tracks {
                    return Err(format!(
                        "cut every {step} bytes: {} frames, whole: {}",
                        b.frames.len(),
                        a.frames.len()
                    ));
                }
            }
            (Err(_), Err(_)) => {}
            (a, b) => {
                return Err(format!("the whole was {}, the cut {}", verdict(a), verdict(b)));
            }
        }
    }
    Ok(())
}

fn verdict(result: &Result<Given, String>) -> &'static str {
    if result.is_ok() { "read" } else { "refused" }
}

fn check(given: &Given, input: usize, small: bool) -> Result<(), String> {
    let mut last: Option<i64> = None;
    let mut bytes = 0usize;
    for (pts, _, data) in &given.frames {
        validate_avcc(data).map_err(|e| format!("a frame is not length-prefixed units: {e}"))?;
        if last.is_some_and(|before| *pts <= before) {
            return Err(format!("time went from {last:?} to {pts}"));
        }
        last = Some(*pts);
        bytes += data.len();
        if small && data.len() > 64 + 255 {
            return Err(format!("a frame of {} bytes under a bound of at most 319", data.len()));
        }
    }
    if let Some((_, key, _)) = given.frames.first()
        && !*key
    {
        return Err("the first frame is not a keyframe".to_owned());
    }
    if !given.frames.is_empty() && given.tracks == 0 {
        return Err("frames without a track".to_owned());
    }
    // A unit of n bytes is n + 4 in a frame, and each is at least a byte and a prefix.
    if bytes > input.saturating_mul(5) {
        return Err(format!("{bytes} bytes of frames from {input} bytes of input"));
    }
    Ok(())
}
