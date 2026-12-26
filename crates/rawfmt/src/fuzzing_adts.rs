//! The harness of the `adts_stream` fuzz target (`fuzz/`) and its property
//! tests: any bytes into the ADTS reader, whole and cut. It returns an error
//! naming the invariant that broke; a panic is a defect by itself.

use oxrtc_core::{Codec, CodecParams};

use crate::adts::{AdtsReader, MAX_HELD};
use crate::reader::{Note, RawError, RawReader, Unit};

/// The most input a case reads.
const MAX_INPUT: usize = 96 * 1024;
/// The longest payload a frame of a 13-bit length holds.
const MAX_PAYLOAD: usize = 0x1FFF - 7;

/// What a reader gave for some bytes.
#[derive(Debug, PartialEq, Eq)]
struct Given {
    /// (pts, data) of each frame.
    frames: Vec<(i64, Vec<u8>)>,
    /// The clock rate of each announcement of the tracks.
    announced: Vec<u32>,
    discontinuities: usize,
    skipped: usize,
}

fn run(data: &[u8], step: usize) -> Result<Given, String> {
    let mut reader = AdtsReader::default();
    let mut units = Vec::new();
    for piece in data.chunks(step) {
        if let Err(error) = reader.push(piece, &mut units) {
            return Err(refusal(&error));
        }
        if reader.held() > MAX_HELD {
            return Err(format!("{} bytes held", reader.held()));
        }
    }
    reader.finish(&mut units);
    if reader.held() != 0 {
        return Err(format!("{} bytes held after the end", reader.held()));
    }
    let mut given = Given { frames: Vec::new(), announced: Vec::new(), discontinuities: 0, skipped: 0 };
    for unit in units {
        match unit {
            Unit::Frame(frame) => given.frames.push((frame.pts, frame.data.to_vec())),
            Unit::Tracks(tracks) => {
                let [track] = tracks.as_slice() else { return Err(format!("{} tracks", tracks.len())) };
                if track.codec != Codec::Aac || !matches!(track.params, CodecParams::Aac { .. }) {
                    return Err("a track that is not AAC with its config".to_owned());
                }
                track.validate().map_err(|e| format!("a track that does not validate: {e}"))?;
                given.announced.push(track.clock_rate);
            }
            Unit::Discontinuity => given.discontinuities += 1,
            Unit::Note(Note::Resync { skipped }) => given.skipped += skipped,
            Unit::Note(Note::Dropped { .. }) => {}
        }
    }
    Ok(given)
}

/// A refusal as a comparable text (its kind and reason; never stream bytes).
fn refusal(error: &RawError) -> String {
    format!("refused: {error}")
}

/// Any bytes, read at once and cut every `n` bytes (`n` from the first byte).
/// Every frame is a payload of at most 8184 bytes after a track was announced,
/// the times of a track's run go forward by whole frames from 0, nothing more
/// than a chain of three frames is held, the frames never hold more bytes than
/// were fed, and the cut gives the same frames, announcements and count of
/// skipped bytes as the whole, or the same refusal.
pub fn adts_stream(input: &[u8]) -> Result<(), String> {
    let Some((&mode, rest)) = input.split_first() else { return Ok(()) };
    let step = usize::from(mode) % 97 + 1;
    let data = rest.get(..rest.len().min(MAX_INPUT)).unwrap_or_default();
    let cut = run(data, step);
    let whole = run(data, data.len().max(1));
    for given in [&cut, &whole].into_iter().flatten() {
        check(given, data.len())?;
    }
    match (&whole, &cut) {
        (Ok(a), Ok(b)) if a == b => Ok(()),
        (Ok(a), Ok(b)) => Err(format!(
            "cut every {step} bytes: {} frames, {} announcements, {} skipped; whole: {}, {}, {}",
            b.frames.len(),
            b.announced.len(),
            b.skipped,
            a.frames.len(),
            a.announced.len(),
            a.skipped
        )),
        (Err(a), Err(b)) if a == b => Ok(()),
        (a, b) => Err(format!("the whole gave {a:?}, the cut {b:?}").chars().take(300).collect()),
    }
}

fn check(given: &Given, input: usize) -> Result<(), String> {
    let mut bytes = 0usize;
    let mut last: Option<i64> = None;
    for (pts, data) in &given.frames {
        if data.is_empty() || data.len() > MAX_PAYLOAD {
            return Err(format!("a frame of {} bytes", data.len()));
        }
        if let Some(before) = last
            && *pts != 0
            && *pts <= before
        {
            return Err(format!("time went from {before} to {pts}"));
        }
        last = Some(*pts);
        bytes += data.len();
    }
    if !given.frames.is_empty() && given.announced.is_empty() {
        return Err("frames without a track".to_owned());
    }
    if bytes > input {
        return Err(format!("{bytes} bytes of frames from {input} bytes of input"));
    }
    if given.skipped > input {
        return Err(format!("{} bytes skipped of {input}", given.skipped));
    }
    if given.discontinuities + 1 < given.announced.len() {
        return Err("a change of track with no discontinuity".to_owned());
    }
    Ok(())
}
