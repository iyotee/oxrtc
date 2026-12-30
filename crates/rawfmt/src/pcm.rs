//! Sound with no header: G.711 and linear 16-bit PCM named by a hint
//! (`#format=pcmu`, `l16/16000/2`; an HTTP source that maps a Content-Type such
//! as `audio/basic`, mu-law, 8 kHz, mono, to a hint is RAWNET6's), and
//! the 20 ms framing the WAV reader shares.
//!
//! go2rtc's `pkg/pcm/producer.go` cuts packets of 1024 bytes and dates them with
//! the clock of their arrival; here every frame is 20 ms of samples (160 bytes of
//! 8 kHz G.711), dated by the samples before it, so a burst read from a socket
//! keeps its own spacing and a pump that paces plays a file at its own speed.

use std::sync::Arc;

use bytes::Bytes;
use oxrtc_core::{Codec, Frame, TrackInfo};

use crate::format::{Format, PcmKind};
use crate::reader::{Dating, RawError, RawReader, Unit};
use crate::registry::Factory;

/// The picture of sound a frame holds: a fiftieth of a second.
const FRAMES_PER_SECOND: u32 = 50;

/// Cuts a sample stream into frames of 20 ms, dated by the samples they follow.
#[derive(Debug)]
pub(crate) struct Chunker {
    /// Bytes of one sample of every channel.
    block: usize,
    /// Samples in a full frame.
    samples: usize,
    /// Swap each byte pair: little-endian 16-bit samples to the core's big-endian L16.
    swap: bool,
    held: Vec<u8>,
    pts: i64,
}

impl Chunker {
    pub(crate) fn new(rate: u32, block: usize, swap: bool) -> Self {
        let samples = usize::try_from(rate / FRAMES_PER_SECOND).unwrap_or(1).max(1);
        Self { block: block.max(1), samples, swap, held: Vec::new(), pts: 0 }
    }

    /// Bytes held: less than one frame.
    pub(crate) fn held(&self) -> usize {
        self.held.len()
    }

    /// Takes samples (whole or not) and appends the frames they complete.
    pub(crate) fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) {
        let size = self.samples * self.block;
        self.held.extend_from_slice(data);
        let mut at = 0;
        while let Some(piece) = self.held.get(at..at + size) {
            let piece = piece.to_vec();
            self.emit(piece, self.samples, out);
            at += size;
        }
        self.held.drain(..at);
    }

    /// The stream ended: the whole samples that are left make a shorter frame.
    pub(crate) fn finish(&mut self, out: &mut Vec<Unit>) {
        let whole = self.held.len() - self.held.len() % self.block;
        if whole > 0 {
            let mut rest = std::mem::take(&mut self.held);
            rest.truncate(whole);
            let samples = whole / self.block;
            self.emit(rest, samples, out);
        }
        self.held.clear();
    }

    fn emit(&mut self, mut bytes: Vec<u8>, samples: usize, out: &mut Vec<Unit>) {
        if self.swap {
            for pair in bytes.as_chunks_mut::<2>().0 {
                pair.swap(0, 1);
            }
        }
        out.push(Unit::Frame(Frame::new(0, self.pts, true, Bytes::from(bytes))));
        self.pts = self.pts.saturating_add(i64::try_from(samples).unwrap_or(0));
    }
}

/// The track of a PCM stream.
pub(crate) fn track(kind: PcmKind, rate: u32, channels: u8) -> TrackInfo {
    let codec = match kind {
        PcmKind::Alaw => Codec::Pcma,
        PcmKind::Mulaw => Codec::Pcmu,
        PcmKind::L16 => Codec::L16,
    };
    TrackInfo::audio(codec, rate, u16::from(channels))
}

/// The factory of the `pcm` family.
pub(crate) fn factory() -> Factory {
    Arc::new(|format, _options| match *format {
        Format::RawPcm { kind, rate, channels } => {
            Ok(Box::new(PcmReader::new(kind, rate, channels)) as Box<dyn RawReader>)
        }
        other => Err(RawError::Unsupported(crate::unsupported_text(&other))),
    })
}

/// A reader of headerless sound.
#[derive(Debug)]
pub(crate) struct PcmReader {
    track: Option<TrackInfo>,
    chunker: Chunker,
}

impl PcmReader {
    pub(crate) fn new(kind: PcmKind, rate: u32, channels: u8) -> Self {
        let width = if kind == PcmKind::L16 { 2 } else { 1 };
        Self {
            track: Some(track(kind, rate, channels)),
            chunker: Chunker::new(rate, width * usize::from(channels), false),
        }
    }
}

impl RawReader for PcmReader {
    fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) -> Result<(), RawError> {
        if !data.is_empty()
            && let Some(track) = self.track.take()
        {
            out.push(Unit::Tracks(vec![track]));
        }
        self.chunker.push(data, out);
        Ok(())
    }

    fn finish(&mut self, out: &mut Vec<Unit>) {
        self.chunker.finish(out);
    }

    fn held(&self) -> usize {
        self.chunker.held()
    }

    fn dating(&self) -> Dating {
        Dating::Stream
    }

    fn paced(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "pcm_tests.rs"]
mod tests;
