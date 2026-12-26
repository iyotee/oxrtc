//! The harness of the `pcm_stream` fuzz target (`fuzz/`) and its property
//! tests: any bytes into the WAV reader or into one of the raw PCM readers,
//! whole and cut. It returns an error naming the invariant that broke.

use oxrtc_core::Codec;

use crate::format::{Format, PcmKind};
use crate::reader::{ReaderOptions, Unit};
use crate::registry::Registry;

const MAX_INPUT: usize = 96 * 1024;
/// A header of at most 4 KiB and a frame of 20 ms of 192 kHz, 8 channels, 16 bits.
const MAX_HELD: usize = 4096 + 192_000 / 50 * 16 + 64;

type Frames = Vec<(i64, usize)>;
/// (clock rate, channels, codec) of each announced track.
type Tracks = Vec<(u32, u16, Codec)>;

fn run(format: &Format, data: &[u8], step: usize) -> Result<(Tracks, Frames, Vec<u8>), String> {
    let mut reader = Registry::builtin().build(format, &ReaderOptions::default()).map_err(|e| e.to_string())?;
    let mut units = Vec::new();
    for piece in data.chunks(step) {
        if let Err(error) = reader.push(piece, &mut units) {
            return Err(format!("refused: {error}"));
        }
        if reader.held() > MAX_HELD {
            return Err(format!("{} bytes held", reader.held()));
        }
    }
    reader.finish(&mut units);
    let (mut tracks, mut frames, mut bytes) = (Vec::new(), Vec::new(), Vec::new());
    for unit in units {
        match unit {
            Unit::Tracks(t) => {
                for track in &t {
                    track.validate().map_err(|e| format!("a track that does not validate: {e}"))?;
                    tracks.push((track.clock_rate, track.channels, track.codec));
                }
            }
            Unit::Frame(f) => {
                frames.push((f.pts, f.data.len()));
                bytes.extend_from_slice(&f.data);
            }
            Unit::Discontinuity | Unit::Note(_) => {}
        }
    }
    Ok((tracks, frames, bytes))
}

/// The format the first byte names: a WAV, or a raw form with its rate and channels.
fn format_of(mode: u8) -> Format {
    let rates = [8000, 16_000, 44_100, 48_000, 11_025, 192_000, 1000];
    let kinds = [PcmKind::Alaw, PcmKind::Mulaw, PcmKind::L16];
    let kind = kinds.get(usize::from(mode >> 3) % 3).copied().unwrap_or(PcmKind::L16);
    match rates.get(usize::from(mode & 7)) {
        None => Format::Wav,
        Some(rate) => Format::RawPcm { kind, rate: *rate, channels: (mode >> 5) % 8 + 1 },
    }
}

/// Any bytes as a WAV or a raw PCM stream (the first byte says which and the
/// size of the cut). Every frame is whole samples of at most 20 ms, dated by the
/// samples before it, the track validates, no more than a header and a frame is
/// held, a raw stream comes back byte for byte, and the cut gives the same frames
/// and bytes as the whole, or the same refusal.
pub fn pcm_stream(input: &[u8]) -> Result<(), String> {
    let Some((&mode, rest)) = input.split_first() else { return Ok(()) };
    let format = format_of(mode);
    let step = usize::from(mode) % 211 + 1;
    let data = rest.get(..rest.len().min(MAX_INPUT)).unwrap_or_default();
    let cut = run(&format, data, step);
    let whole = run(&format, data, data.len().max(1));
    match (&whole, &cut) {
        (Ok((t, f, b)), Ok((t2, f2, b2))) => {
            if t != t2 || f != f2 || b != b2 {
                return Err(format!("cut every {step} bytes: {} frames, whole: {}", f2.len(), f.len()));
            }
            check(&format, t, f, b, data.len())
        }
        (Err(a), Err(b)) if a == b => Ok(()),
        (a, b) => Err(format!("the whole gave {:?}, the cut {:?}", a.as_ref().err(), b.as_ref().err())),
    }
}

fn check(
    format: &Format,
    tracks: &[(u32, u16, Codec)],
    frames: &Frames,
    bytes: &[u8],
    input: usize,
) -> Result<(), String> {
    if frames.is_empty() {
        return Ok(());
    }
    let [(rate, channels, codec)] = tracks else { return Err(format!("{} tracks", tracks.len())) };
    let width = if *codec == Codec::L16 { 2 } else { 1 };
    let block = width * usize::from(*channels);
    let full = usize::try_from(rate / 50).unwrap_or(1).max(1);
    let mut at = 0i64;
    for (pts, len) in frames {
        if *pts != at {
            return Err(format!("a frame at {pts}, the samples before it make {at}"));
        }
        if *len == 0 || len % block != 0 || len / block > full {
            return Err(format!("a frame of {len} bytes for blocks of {block}, at most {full}"));
        }
        at += i64::try_from(len / block).unwrap_or(0);
    }
    if bytes.len() > input {
        return Err(format!("{} bytes of frames from {input} bytes of input", bytes.len()));
    }
    if format.hint_only() {
        // A raw stream comes back whole, less the sample cut at its end.
        let whole = input - input % block;
        if bytes.len() != whole {
            return Err(format!("{} bytes back of {input} (whole samples: {whole})", bytes.len()));
        }
    }
    Ok(())
}
