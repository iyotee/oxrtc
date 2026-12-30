//! WAV (`ffmpeg -f wav`, a file, an HTTP body, a pipe whose size is 0xFFFFFFFF)
//! as a source: the existing bounded reader of `oxrtc-audio` parses the header
//! and hands the samples, this reader makes them frames.
//!
//! go2rtc's `pkg/wav` takes the coding and rate from the header too, but cuts
//! packets of 320 bytes and moves its clock by 320 whatever they are, so 16-bit
//! and 48 kHz sound is dated too slow (measured, D209); here the header's coding
//! and rate are the track's: 16-bit PCM is byte-swapped to the core's L16, A-law
//! and mu-law go through as Pcma and Pcmu, stereo is kept, 20 ms a frame. A
//! coding the core cannot carry (8-bit, 24-bit, float, ADPCM, over 8 channels)
//! is refused with the reason the reader gives.

use std::sync::Arc;

use oxrtc_audio::wav::{Encoding, Reader, WavError};
use oxrtc_core::TrackInfo;

use crate::format::{Format, PcmKind};
use crate::pcm::{Chunker, track};
use crate::reader::{Dating, RawError, RawReader, Unit};
use crate::registry::Factory;

/// The factory of the `wav` family.
pub(crate) fn factory() -> Factory {
    Arc::new(|format, _options| match format {
        Format::Wav => Ok(Box::new(WavSource::default()) as Box<dyn RawReader>),
        other => Err(RawError::Unsupported(crate::unsupported_text(other))),
    })
}

/// A reader of one WAV stream.
#[derive(Debug, Default)]
pub(crate) struct WavSource {
    reader: Reader,
    chunker: Option<Chunker>,
    samples: Vec<u8>,
}

fn refused(error: WavError) -> RawError {
    match error {
        WavError::Unsupported(_) => RawError::Unsupported(error.to_string()),
        other => RawError::Protocol(other.to_string()),
    }
}

impl WavSource {
    fn tracks(&mut self) -> Option<TrackInfo> {
        let format = self.reader.format()?;
        if self.chunker.is_some() {
            return None;
        }
        let (kind, width, swap) = match format.encoding {
            Encoding::Pcm16 => (PcmKind::L16, 2, true),
            Encoding::Alaw => (PcmKind::Alaw, 1, false),
            Encoding::Ulaw => (PcmKind::Mulaw, 1, false),
        };
        let channels = u8::try_from(format.channels).unwrap_or(u8::MAX);
        self.chunker = Some(Chunker::new(format.rate, width * usize::from(channels), swap));
        Some(track(kind, format.rate, channels))
    }
}

impl RawReader for WavSource {
    fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) -> Result<(), RawError> {
        self.samples.clear();
        self.reader.push(data, &mut self.samples).map_err(refused)?;
        if let Some(track) = self.tracks() {
            out.push(Unit::Tracks(vec![track]));
        }
        if let Some(chunker) = &mut self.chunker {
            chunker.push(&self.samples, out);
        }
        Ok(())
    }

    fn finish(&mut self, out: &mut Vec<Unit>) {
        if let Some(chunker) = &mut self.chunker {
            chunker.finish(out);
        }
    }

    fn held(&self) -> usize {
        self.reader.held() + self.chunker.as_ref().map_or(0, Chunker::held)
    }

    fn dating(&self) -> Dating {
        Dating::Stream
    }

    fn paced(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "wav_source_tests.rs"]
mod tests;
