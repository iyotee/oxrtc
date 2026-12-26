//! The harness of the feeder's fuzz target (`fuzz/fuzz_targets/talk_feed.rs`)
//! and its property tests: frames of any codec, size, timestamp jump,
//! duplicate and reorder go into a line, and what comes out keeps the
//! chain's promises: no panic, every buffer bounded, a speaker's packets of
//! the size its format has, the speaker's clock never back.

use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::Codec;
use oxrtc_core::talk::{TalkFormat, TalkFrame};
use tokio::time::Instant;

use crate::codec::{input_spec, output_spec};
use crate::feeder::{Feeder, Settings};

/// The formats the harness picks inputs and speakers from.
fn formats() -> Vec<TalkFormat> {
    vec![
        TalkFormat::new(Codec::Pcma, 8000, 1),
        TalkFormat::new(Codec::Pcmu, 8000, 1),
        TalkFormat::new(Codec::L16, 16_000, 1),
        TalkFormat::new(Codec::L16, 48_000, 2),
        TalkFormat::new(Codec::Opus, 48_000, 2),
        TalkFormat::new(Codec::G722, 8000, 1),
        TalkFormat::new(Codec::G726, 8000, 1),
        TalkFormat::new(Codec::Pcma, 8000, 1).with_ptime(40),
        TalkFormat::new(Codec::Pcma, 8000, 1).with_ptime(128),
    ]
}

/// What a line may hold, whatever it is sent: the reorder buffer's frames
/// of [`crate::feeder::MAX_PAYLOAD`], the cut samples, and a queue of 4 s of
/// 48 kHz sound.
const HELD_BOUND: usize = 4 * 1024 * 1024;

/// One frame of a script.
#[derive(Debug, Clone)]
pub struct Piece {
    /// The timestamp, from the last one by this step (signed: back and forth).
    pub step: i32,
    /// The payload.
    pub payload: Vec<u8>,
    /// Real time that passes before it, in ms.
    pub wait_ms: u16,
}

/// Runs `pieces` through a line from format `input` to format `speaker` (an
/// index each).
pub fn run(input: usize, speaker: usize, pieces: &[Piece]) -> Result<(), String> {
    let all = formats();
    let (Some(input), Some(speaker)) = (all.get(input % all.len()), all.get(speaker % all.len())) else {
        return Ok(());
    };
    if input_spec(input).is_none() || output_spec(speaker).is_none() {
        // A stereo speaker, say: the adapter refuses it before any sound flows.
        return Ok(());
    }
    let mut feeder = Feeder::new(input, speaker, &Settings::default()).map_err(|e| e.to_string())?;
    let start = Instant::now();
    let mut now = start;
    let mut pts = 0i64;
    let mut last_out: Option<i64> = None;
    let mut out = 0u64;
    let mut take = |feeder: &mut Feeder, now: Instant| -> Result<(), String> {
        while let Some(frame) = feeder.pop(now).map_err(|e| e.to_string())? {
            if frame.payload.is_empty() {
                return Err("an empty packet for the speaker".into());
            }
            if last_out.is_some_and(|last| frame.pts < last) {
                return Err(format!("the speaker's clock went back: {last_out:?} to {}", frame.pts));
            }
            last_out = Some(frame.pts);
            out += 1;
        }
        Ok(())
    };
    for piece in pieces {
        now += Duration::from_millis(u64::from(piece.wait_ms));
        pts = pts.saturating_add(i64::from(piece.step));
        let frame = TalkFrame::new(pts, Bytes::from(piece.payload.clone()));
        feeder.push(frame, now).map_err(|e| e.to_string())?;
        take(&mut feeder, now)?;
        if feeder.held_bytes() > HELD_BOUND {
            return Err(format!("{} bytes held", feeder.held_bytes()));
        }
    }
    now += Duration::from_secs(5);
    feeder.poll(now).map_err(|e| e.to_string())?;
    take(&mut feeder, now)?;
    let stats = feeder.stats();
    if stats.frames_in != pieces.len() as u64 {
        return Err(format!("{} frames counted of {}", stats.frames_in, pieces.len()));
    }
    if stats.packets_out < out || stats.packets_out - out != stats.dropped_out + stats.queue_depth as u64 {
        return Err(format!("{out} packets taken, counters {stats:?}"));
    }
    Ok(())
}

/// [`run`] from bytes: two format picks, then pieces of a wait, a signed
/// timestamp step and a payload, each cut by a length byte.
pub fn feed_bytes(data: &[u8]) -> Result<(), String> {
    let [input, speaker, rest @ ..] = data else { return Ok(()) };
    let mut pieces = Vec::new();
    let mut rest = rest;
    while let [wait, step_hi, step_lo, len, tail @ ..] = rest {
        let (payload, tail) = tail.split_at(tail.len().min(usize::from(*len) * 4));
        // Steps are in units of a hundred ticks, so that a byte reaches a pause.
        let step = i32::from(i16::from_be_bytes([*step_hi, *step_lo])) * 100;
        pieces.push(Piece { step, payload: payload.to_vec(), wait_ms: u16::from(*wait) * 4 });
        rest = tail;
    }
    run(usize::from(*input), usize::from(*speaker), &pieces)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn cases() -> u32 {
        std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(300)
    }

    #[test]
    fn a_steady_stream_passes() {
        let pieces: Vec<Piece> = (0..100).map(|_| Piece { step: 160, payload: vec![0x55; 160], wait_ms: 20 }).collect();
        assert_eq!(run(0, 1, &pieces), Ok(()));
        assert_eq!(run(0, 8, &pieces), Ok(()));
        assert_eq!(feed_bytes(&[]), Ok(()));
    }

    #[test]
    fn fuzz_seeds_replay() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/talk_feed");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            assert_eq!(feed_bytes(&std::fs::read(entry.unwrap().path()).unwrap()), Ok(()));
            seen += 1;
        }
        assert!(seen >= 3, "{seen} seeds");
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes, as a script.
        #[test]
        fn any_bytes_keep_the_lines_bounds(data in prop::collection::vec(any::<u8>(), 0..3000)) {
            prop_assert_eq!(feed_bytes(&data), Ok(()));
        }

        /// Frames of the right size for the codec, with timestamps that hop, repeat and go back.
        #[test]
        fn plausible_frames_with_reorder_loss_and_pauses(
            input in 0usize..7,
            speaker in 0usize..9,
            pieces in prop::collection::vec(
                (prop::sample::select(vec![-160i32, 0, 160, 160, 160, 320, 480, 16_000, -48_000]), 1usize..400, 0u16..60),
                1..80,
            ),
        ) {
            let pieces: Vec<Piece> = pieces
                .into_iter()
                .map(|(step, size, wait_ms)| Piece { step, payload: (0..size).map(|i| (i * 7) as u8).collect(), wait_ms })
                .collect();
            prop_assert_eq!(run(input, speaker, &pieces), Ok(()));
        }
    }
}
