//! The Opus decoder: libopus 1.6 through the `opus` crate, for the sound a
//! browser's microphone sends to a camera's speaker (F12A2).
//!
//! One channel out whatever the packet carries (libopus mixes a stereo packet
//! down itself), at the rate the caller asks for (libopus decodes straight to
//! 8, 12, 16, 24 or 48 kHz, so a speaker that takes G.711 needs no resampler
//! after it). A packet states its own duration in its TOC byte, 2.5 ms to
//! 120 ms; what a packet claims is checked against [`MAX_FRAME_MS`] before
//! libopus is asked for that many samples, and a packet lost on the way is
//! made up by libopus' packet-loss concealment ([`Decoder::conceal`]).
//! DTX packets (one or two bytes, RFC 7587 section 3.1.3) are concealed
//! for the span their TOC states, which libopus fades to comfort silence.

use super::opus::{OpusError, RATES};

/// The longest span one Opus packet or one concealment holds: 120 ms, the
/// longest frame the format allows.
pub const MAX_FRAME_MS: usize = 120;

fn error(e: ::opus::Error) -> OpusError {
    OpusError(e.to_string())
}

/// What a decoder has counted, for the line's listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecoderStats {
    /// Packets decoded.
    pub packets: u64,
    /// DTX packets among them (one or two bytes).
    pub dtx: u64,
    /// Samples made up by concealment.
    pub concealed_samples: u64,
    /// Packets libopus refused.
    pub refused: u64,
}

/// One channel of Opus out, at the rate asked.
pub struct Decoder {
    inner: ::opus::Decoder,
    rate: u32,
    scratch: Vec<i16>,
    stats: DecoderStats,
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoder").field("rate", &self.rate).field("stats", &self.stats).finish_non_exhaustive()
    }
}

impl Decoder {
    /// A decoder giving sound at `rate`, one of [`RATES`].
    ///
    /// # Errors
    ///
    /// libopus refused the rate.
    pub fn new(rate: u32) -> Result<Self, OpusError> {
        if !RATES.contains(&rate) {
            return Err(OpusError(format!("no decoding at {rate} Hz")));
        }
        let inner = ::opus::Decoder::new(rate, ::opus::Channels::Mono).map_err(error)?;
        let longest = Self::max_samples(rate);
        Ok(Self { inner, rate, scratch: vec![0; longest], stats: DecoderStats::default() })
    }

    /// The rate of the sound it gives.
    #[must_use]
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// What it has counted.
    #[must_use]
    pub fn stats(&self) -> DecoderStats {
        self.stats
    }

    /// Samples in [`MAX_FRAME_MS`] at `rate`.
    #[must_use]
    pub fn max_samples(rate: u32) -> usize {
        rate as usize / 1000 * MAX_FRAME_MS
    }

    /// Samples in 2.5 ms: what a concealed span is a multiple of.
    #[must_use]
    pub fn quantum(&self) -> usize {
        self.rate as usize / 400
    }

    /// Whether `packet` is a DTX packet: one or two bytes, a TOC and at most a
    /// byte of data, which libopus' encoder writes for a silence it does not
    /// code.
    #[must_use]
    pub fn is_dtx(packet: &[u8]) -> bool {
        matches!(packet.len(), 1 | 2)
    }

    /// The samples `packet` holds at the decoder's rate, read from its TOC
    /// without decoding.
    ///
    /// # Errors
    ///
    /// The packet is empty or malformed, or claims more than
    /// [`MAX_FRAME_MS`].
    pub fn packet_samples(&self, packet: &[u8]) -> Result<usize, OpusError> {
        let samples = ::opus::packet::get_nb_samples(packet, self.rate).map_err(error)?;
        if samples == 0 || samples > Self::max_samples(self.rate) {
            return Err(OpusError(format!("a packet of {samples} samples")));
        }
        Ok(samples)
    }

    /// Decodes one packet, appending its samples to `out`: how many.
    ///
    /// # Errors
    ///
    /// The packet is malformed or longer than [`MAX_FRAME_MS`]: nothing is
    /// appended and the decoder keeps its state.
    pub fn decode(&mut self, packet: &[u8], out: &mut Vec<i16>) -> Result<usize, OpusError> {
        let samples = match self.packet_samples(packet) {
            Ok(samples) => samples,
            Err(e) => {
                self.stats.refused += 1;
                return Err(e);
            }
        };
        let window = self.scratch.get_mut(..samples).ok_or_else(|| OpusError("scratch".into()))?;
        let written = match self.inner.decode(packet, window, false) {
            Ok(written) => written,
            Err(e) => {
                self.stats.refused += 1;
                return Err(error(e));
            }
        };
        self.stats.packets += 1;
        if Self::is_dtx(packet) {
            self.stats.dtx += 1;
        }
        out.extend_from_slice(self.scratch.get(..written).unwrap_or_default());
        Ok(written)
    }

    /// Makes up `samples` of sound for a packet that did not arrive, appending
    /// them to `out` (libopus' concealment: the last voiced sound carried on,
    /// faded to silence over about 100 ms). `samples` is rounded down to a
    /// multiple of 2.5 ms and cut into spans of at most [`MAX_FRAME_MS`];
    /// how many were written.
    ///
    /// # Errors
    ///
    /// libopus failed.
    pub fn conceal(&mut self, samples: usize, out: &mut Vec<i16>) -> Result<usize, OpusError> {
        let quantum = self.quantum().max(1);
        let mut left = samples / quantum * quantum;
        let mut total = 0;
        while left > 0 {
            let span = left.min(Self::max_samples(self.rate) / quantum * quantum);
            let window = self.scratch.get_mut(..span).ok_or_else(|| OpusError("scratch".into()))?;
            let written = self.inner.decode(&[], window, false).map_err(error)?;
            out.extend_from_slice(self.scratch.get(..written).unwrap_or_default());
            self.stats.concealed_samples += written as u64;
            total += written;
            left -= span;
        }
        Ok(total)
    }

    /// Forgets the sound before: the next packet starts a new talkspurt.
    pub fn reset(&mut self) {
        let _ = self.inner.reset_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opus::Encoder;

    fn tone(samples: usize, rate: u32) -> Vec<i16> {
        (0..samples)
            .map(|i| ((i as f64 / f64::from(rate) * 1000.0 * std::f64::consts::TAU).sin() * 8000.0) as i16)
            .collect()
    }

    fn packets(rate: u32, count: usize) -> Vec<Vec<u8>> {
        let mut encoder = Encoder::new(rate).unwrap();
        let signal = tone(encoder.frame_samples() * count, rate);
        signal.chunks(encoder.frame_samples()).map(|frame| encoder.encode(frame).unwrap()).collect()
    }

    #[test]
    fn a_packet_decodes_to_its_toc_duration_at_every_rate() {
        for rate in RATES {
            let mut decoder = Decoder::new(rate).unwrap();
            let mut out = Vec::new();
            for packet in packets(rate, 5) {
                assert_eq!(decoder.packet_samples(&packet).unwrap(), rate as usize / 50);
                assert_eq!(decoder.decode(&packet, &mut out).unwrap(), rate as usize / 50);
            }
            assert_eq!(out.len(), rate as usize / 50 * 5, "{rate}");
            assert_eq!(decoder.stats().packets, 5);
        }
        assert!(Decoder::new(44_100).is_err());
    }

    #[test]
    fn decoding_at_another_rate_keeps_the_tone() {
        // Encoded at 48 kHz, decoded at 16 kHz: libopus resamples, the tone stays.
        let mut decoder = Decoder::new(16_000).unwrap();
        let mut out = Vec::new();
        for packet in packets(48_000, 30) {
            decoder.decode(&packet, &mut out).unwrap();
        }
        assert_eq!(out.len(), 320 * 30);
        let tail = out.get(out.len() - 1600..).unwrap();
        let peak = tail.iter().map(|s| i32::from(*s).abs()).max().unwrap();
        assert!((6000..10_000).contains(&peak), "peak {peak}");
    }

    #[test]
    fn a_lost_packet_is_concealed_in_its_place() {
        let mut decoder = Decoder::new(16_000).unwrap();
        let mut out = Vec::new();
        let all = packets(16_000, 20);
        for (i, packet) in all.iter().enumerate() {
            if i == 10 {
                assert_eq!(decoder.conceal(320, &mut out).unwrap(), 320);
            } else {
                decoder.decode(packet, &mut out).unwrap();
            }
        }
        assert_eq!(out.len(), 320 * 20);
        assert_eq!(decoder.stats().concealed_samples, 320);
        // The concealed span carries the tone on rather than a hole.
        let span = out.get(320 * 10..320 * 11).unwrap();
        assert!(span.iter().any(|s| s.abs() > 1000));
    }

    #[test]
    fn concealment_is_cut_into_spans_and_rounded_to_a_quantum() {
        let mut decoder = Decoder::new(8000).unwrap();
        let mut out = Vec::new();
        // 300 ms and 3 samples: two spans of 120 ms, one of 60 ms, the 3 dropped.
        assert_eq!(decoder.conceal(2400 + 3, &mut out).unwrap(), 2400);
        assert_eq!(decoder.conceal(19, &mut out).unwrap(), 0);
        assert_eq!(out.len(), 2400);
    }

    #[test]
    fn dtx_packets_and_garbage_are_handled() {
        let mut decoder = Decoder::new(16_000).unwrap();
        let mut out = Vec::new();
        for packet in packets(16_000, 3) {
            decoder.decode(&packet, &mut out).unwrap();
        }
        // A TOC alone: CELT wideband 20 ms code 0, nothing coded.
        let before = out.len();
        assert_eq!(decoder.decode(&[0x98], &mut out).unwrap(), 320);
        assert_eq!(out.len(), before + 320);
        assert_eq!(decoder.stats().dtx, 1);
        assert!(decoder.decode(&[], &mut out).is_err());
        // Code 3 with 63 frames of 60 ms: 3.78 s, past the bound.
        assert!(decoder.decode(&[0x1B, 0x3F], &mut out).is_err());
        assert_eq!(out.len(), before + 320);
        assert_eq!(decoder.stats().refused, 2);
    }
}
