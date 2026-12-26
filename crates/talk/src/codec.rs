//! What the feeder reads and writes: the sound formats of a line, and the
//! decoder and the encoder of each.
//!
//! In: A-law, mu-law, L16 (one or two channels), Opus (any packet, 2.5 ms to
//! 120 ms, mono or stereo), G.722 and G.726. Out: A-law, mu-law, L16, G.722,
//! G.726 and Opus, one channel. Everything else is for FFmpeg to do
//! (F12C4: AAC-LC) and is refused here by name, never guessed at.

use oxrtc_audio::opus::{Decoder as OpusDecoder, Encoder as OpusEncoder, RATES as OPUS_RATES};
use oxrtc_audio::{g711, g722, g726, pcm};
use oxrtc_core::talk::{TalkError, TalkFormat};
use oxrtc_core::{Codec, CodecParams, G726Packing};

/// The rate Opus is encoded at for a speaker: wideband, what a doorbell's
/// speaker has no use to exceed.
pub const OPUS_SPEAKER_RATE: u32 = 16_000;
/// The G.722 sample rate (its RTP clock is 8000: RFC 3551's historical error).
pub const G722_RATE: u32 = 16_000;
/// The most channels a PCM input may carry; it is mixed down to one.
pub const MAX_CHANNELS: u16 = 2;

/// An input's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InKind {
    /// A-law.
    Alaw,
    /// mu-law.
    Ulaw,
    /// L16, big-endian.
    L16,
    /// Opus.
    Opus,
    /// G.722.
    G722,
    /// G.726 at a rate and in a packing.
    G726(g726::Rate, g726::Packing),
}

/// What an input is: its kind, the RTP clock of its timestamps, the rate of
/// the sound it decodes to, and its channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InSpec {
    /// The kind.
    pub kind: InKind,
    /// RTP clock: the unit of the frames' `pts`.
    pub clock: u32,
    /// Samples a second of the decoded sound.
    pub rate: u32,
    /// Channels of the PCM kinds; one for the others.
    pub channels: u16,
}

/// An output's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutKind {
    /// A-law.
    Alaw,
    /// mu-law.
    Ulaw,
    /// L16, big-endian.
    L16,
    /// Opus, mono packets, 20 ms.
    Opus,
    /// G.722.
    G722,
    /// G.726 at a rate and in a packing.
    G726(g726::Rate, g726::Packing),
}

/// What an output is: its kind, the RTP clock of its timestamps, and the rate
/// the sound is encoded at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutSpec {
    /// The kind.
    pub kind: OutKind,
    /// RTP clock of the frames' `pts`.
    pub clock: u32,
    /// Samples a second the encoder takes.
    pub rate: u32,
}

fn packing(of: G726Packing) -> g726::Packing {
    match of {
        G726Packing::Rfc3551 => g726::Packing::Le,
        G726Packing::Aal2 => g726::Packing::Be,
    }
}

fn g726_of(format: &TalkFormat) -> Option<(g726::Rate, g726::Packing)> {
    match &format.params {
        CodecParams::G726 { bits, packing: of } => Some((g726::Rate::from_bits(*bits)?, packing(*of))),
        _ => Some((g726::Rate::K32, g726::Packing::Le)),
    }
}

/// How `format` is read as an input, or `None` for what this crate does not
/// decode.
#[must_use]
pub fn input_spec(format: &TalkFormat) -> Option<InSpec> {
    let clock = format.clock_rate;
    let pcm = |kind| {
        (format.channels >= 1 && format.channels <= MAX_CHANNELS).then_some(InSpec {
            kind,
            clock,
            rate: clock,
            channels: format.channels,
        })
    };
    let mono = |kind, rate| (format.channels == 1).then_some(InSpec { kind, clock, rate, channels: 1 });
    match format.codec {
        Codec::Pcma => pcm(InKind::Alaw),
        Codec::Pcmu => pcm(InKind::Ulaw),
        Codec::L16 => pcm(InKind::L16),
        // Opus is always 48000 on the wire and declared with two channels; a
        // packet of either is read as one.
        Codec::Opus if clock == 48_000 && format.channels >= 1 && format.channels <= 2 => {
            Some(InSpec { kind: InKind::Opus, clock, rate: 48_000, channels: 1 })
        }
        Codec::G722 if clock == 8000 => mono(InKind::G722, G722_RATE),
        Codec::G726 if clock == 8000 => {
            let (rate, packing) = g726_of(format)?;
            mono(InKind::G726(rate, packing), 8000)
        }
        _ => None,
    }
}

/// How `format` is written as a speaker's, or `None` for what this crate does
/// not encode.
#[must_use]
pub fn output_spec(format: &TalkFormat) -> Option<OutSpec> {
    let clock = format.clock_rate;
    if format.channels != 1 && !(format.codec == Codec::Opus && format.channels == 2) {
        return None;
    }
    let plain = |kind| (1000..=192_000).contains(&clock).then_some(OutSpec { kind, clock, rate: clock });
    match format.codec {
        Codec::Pcma => plain(OutKind::Alaw),
        Codec::Pcmu => plain(OutKind::Ulaw),
        Codec::L16 => plain(OutKind::L16),
        Codec::Opus if clock == 48_000 => Some(OutSpec { kind: OutKind::Opus, clock, rate: OPUS_SPEAKER_RATE }),
        Codec::G722 if clock == 8000 => Some(OutSpec { kind: OutKind::G722, clock, rate: G722_RATE }),
        Codec::G726 if clock == 8000 => {
            let (rate, packing) = g726_of(format)?;
            Some(OutSpec { kind: OutKind::G726(rate, packing), clock, rate: 8000 })
        }
        _ => None,
    }
}

/// The decoder of an input.
pub enum Decoder {
    /// A-law.
    Alaw,
    /// mu-law.
    Ulaw,
    /// L16.
    L16,
    /// Opus.
    Opus(Box<OpusDecoder>),
    /// G.722.
    G722(Box<g722::Decoder>),
    /// G.726.
    G726(Box<g726::Decoder>, g726::Rate),
}

/// Why a payload was not decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not a whole number of samples, or empty.
    Malformed,
}

impl Decoder {
    /// The decoder of `spec`. An Opus input decodes straight to `rate`
    /// (libopus resamples), so that a speaker that takes G.711 needs no
    /// resampler after it.
    ///
    /// # Errors
    ///
    /// libopus refused the rate.
    pub fn new(spec: &InSpec) -> Result<Self, TalkError> {
        Ok(match spec.kind {
            InKind::Alaw => Self::Alaw,
            InKind::Ulaw => Self::Ulaw,
            InKind::L16 => Self::L16,
            InKind::Opus => {
                Self::Opus(Box::new(OpusDecoder::new(spec.rate).map_err(|e| TalkError::Unsupported(e.to_string()))?))
            }
            InKind::G722 => Self::G722(Box::default()),
            InKind::G726(rate, packing) => Self::G726(Box::new(g726::Decoder::new(rate, packing)), rate),
        })
    }

    /// The samples `payload` holds, at the decoder's rate: `None` for a
    /// payload that is not a whole number of them.
    #[must_use]
    pub fn samples(&self, spec: &InSpec, payload: &[u8]) -> Option<usize> {
        let samples = match self {
            Self::Alaw | Self::Ulaw => payload.len() / usize::from(spec.channels),
            Self::L16 => payload.len() / 2 / usize::from(spec.channels),
            Self::Opus(decoder) => decoder.packet_samples(payload).ok()?,
            Self::G722(_) => payload.len() * 2,
            Self::G726(_, rate) => payload.len() * 8 / usize::from(rate.bits()),
        };
        (samples > 0).then_some(samples)
    }

    /// Decodes `payload` to one channel, appending to `out`.
    ///
    /// # Errors
    ///
    /// [`Refused::Malformed`].
    pub fn decode(&mut self, spec: &InSpec, payload: &[u8], out: &mut Vec<i16>) -> Result<(), Refused> {
        let start = out.len();
        match self {
            Self::Alaw => out.extend(payload.iter().map(|&c| g711::decode_alaw(c))),
            Self::Ulaw => out.extend(payload.iter().map(|&c| g711::decode_ulaw(c))),
            Self::L16 => pcm::decode_be(payload, out),
            Self::Opus(decoder) => {
                decoder.decode(payload, out).map_err(|_| Refused::Malformed)?;
            }
            Self::G722(decoder) => decoder.decode(payload, out),
            Self::G726(decoder, _) => decoder.decode(payload, out),
        }
        if spec.channels > 1 {
            let mut mixed = out.split_off(start);
            pcm::mix_down(&mut mixed, spec.channels);
            out.extend(mixed);
        }
        Ok(())
    }

    /// Makes up `samples` for a packet that did not arrive: libopus'
    /// concealment for Opus, silence for the codecs that have none.
    pub fn conceal(&mut self, samples: usize, out: &mut Vec<i16>) {
        match self {
            Self::Opus(decoder) => {
                let before = out.len();
                let made = decoder.conceal(samples, out).unwrap_or(0);
                debug_assert_eq!(out.len() - before, made);
                // What libopus' 2.5 ms quantum left over, and a refused call.
                let missing = samples.saturating_sub(out.len() - before);
                out.resize(out.len() + missing, 0);
            }
            _ => out.resize(out.len() + samples, 0),
        }
    }

    /// The next sound is a new talkspurt: forget the filter state.
    pub fn reset(&mut self, spec: &InSpec) {
        match self {
            Self::Opus(decoder) => decoder.reset(),
            Self::G722(decoder) => **decoder = g722::Decoder::new(),
            Self::G726(decoder, rate) => {
                if let InKind::G726(_, packing) = spec.kind {
                    **decoder = g726::Decoder::new(*rate, packing);
                }
            }
            _ => {}
        }
    }
}

/// The encoder of an output.
pub enum Encoder {
    /// A-law.
    Alaw,
    /// mu-law.
    Ulaw,
    /// L16.
    L16,
    /// Opus.
    Opus(Box<OpusEncoder>),
    /// G.722.
    G722(Box<g722::Encoder>),
    /// G.726.
    G726(Box<g726::Encoder>),
}

impl Encoder {
    /// The encoder of `spec`.
    ///
    /// # Errors
    ///
    /// libopus refused the rate.
    pub fn new(spec: &OutSpec) -> Result<Self, TalkError> {
        Ok(match spec.kind {
            OutKind::Alaw => Self::Alaw,
            OutKind::Ulaw => Self::Ulaw,
            OutKind::L16 => Self::L16,
            OutKind::Opus => {
                debug_assert!(OPUS_RATES.contains(&spec.rate));
                Self::Opus(Box::new(OpusEncoder::new(spec.rate).map_err(|e| TalkError::Unsupported(e.to_string()))?))
            }
            OutKind::G722 => Self::G722(Box::default()),
            OutKind::G726(rate, packing) => Self::G726(Box::new(g726::Encoder::new(rate, packing))),
        })
    }

    /// Whether a frame of `samples` is one this encoder takes: Opus only 20
    /// ms, G.722 an even number, G.726 a multiple of 8 (whole bytes).
    #[must_use]
    pub fn takes(spec: &OutSpec, samples: usize) -> bool {
        match spec.kind {
            OutKind::Opus => samples == spec.rate as usize / 50,
            OutKind::G722 => samples.is_multiple_of(2),
            OutKind::G726(..) => samples.is_multiple_of(8),
            _ => true,
        }
    }

    /// One frame's payload.
    ///
    /// # Errors
    ///
    /// libopus failed.
    pub fn encode(&mut self, samples: &[i16]) -> Result<Vec<u8>, TalkError> {
        Ok(match self {
            Self::Alaw => samples.iter().map(|&s| g711::encode_alaw(s)).collect(),
            Self::Ulaw => samples.iter().map(|&s| g711::encode_ulaw(s)).collect(),
            Self::L16 => {
                let mut out = Vec::with_capacity(samples.len() * 2);
                pcm::encode_be(samples, &mut out);
                out
            }
            Self::Opus(encoder) => encoder.encode(samples).map_err(|e| TalkError::Unsupported(e.to_string()))?,
            Self::G722(encoder) => {
                let mut out = Vec::with_capacity(samples.len() / 2);
                encoder.encode(samples, &mut out);
                out
            }
            Self::G726(encoder) => {
                let mut out = Vec::with_capacity(samples.len());
                encoder.encode(samples, &mut out);
                out
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(codec: Codec, clock: u32, channels: u16) -> TalkFormat {
        TalkFormat::new(codec, clock, channels)
    }

    #[test]
    fn the_formats_a_line_reads_and_writes() {
        for (codec, clock, channels) in [
            (Codec::Pcma, 8000, 1),
            (Codec::Pcmu, 8000, 1),
            (Codec::L16, 16_000, 1),
            (Codec::Opus, 48_000, 2),
            (Codec::G722, 8000, 1),
            (Codec::G726, 8000, 1),
        ] {
            let f = format(codec, clock, channels);
            assert!(input_spec(&f).is_some(), "{f}");
            assert!(output_spec(&f).is_some(), "{f}");
        }
        assert!(input_spec(&format(Codec::Aac, 16_000, 1)).is_none());
        assert!(output_spec(&format(Codec::Aac, 16_000, 1)).is_none());
        assert!(input_spec(&format(Codec::Opus, 16_000, 1)).is_none(), "RTP Opus is 48000");
        assert!(input_spec(&format(Codec::Pcma, 8000, 3)).is_none());
        assert!(output_spec(&format(Codec::Pcma, 8000, 2)).is_none(), "a speaker is mono");
        assert_eq!(output_spec(&format(Codec::G722, 8000, 1)).map(|s| (s.clock, s.rate)), Some((8000, 16_000)));
    }

    #[test]
    fn samples_are_counted_from_the_payload() {
        let spec = input_spec(&format(Codec::Pcma, 8000, 1)).unwrap();
        let decoder = Decoder::new(&spec).unwrap();
        assert_eq!(decoder.samples(&spec, &[0; 160]), Some(160));
        assert_eq!(decoder.samples(&spec, &[]), None);
        let spec = input_spec(&format(Codec::G722, 8000, 1)).unwrap();
        assert_eq!(Decoder::new(&spec).unwrap().samples(&spec, &[0; 160]), Some(320));
        let spec = input_spec(&format(Codec::L16, 16_000, 2)).unwrap();
        assert_eq!(Decoder::new(&spec).unwrap().samples(&spec, &[0; 640]), Some(160));
    }

    #[test]
    fn stereo_is_mixed_to_one_channel() {
        let spec = input_spec(&format(Codec::L16, 16_000, 2)).unwrap();
        let mut decoder = Decoder::new(&spec).unwrap();
        let mut out = vec![7];
        decoder.decode(&spec, &[0, 100, 0, 200, 0, 50, 0, 150], &mut out).unwrap();
        assert_eq!(out, vec![7, 150, 100]);
    }
}
