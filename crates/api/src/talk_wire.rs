//! The codecs a played sound is made in without a converter (F12C2): a
//! camera's speaker that takes G.711 A-law, mu-law or linear 16-bit is given
//! the player's PCM encoded here, in the speaker's own format, so that the
//! line needs no [`oxrtc_core::talk::TalkAdapter`]. A speaker that takes
//! anything else (AAC, Opus, G.722, G.726) is reached through the adapter
//! with L16 at 16 kHz as the input, or not at all (`codecs not matched`).

use bytes::Bytes;
use oxrtc_core::Codec;
use oxrtc_core::talk::TalkFormat;

/// The rate of the L16 input offered to a converter (a speaker whose own
/// codec is not one of [`Wire`]'s).
pub(crate) const ADAPTER_RATE: u32 = 16_000;

/// A codec this module encodes S16LE PCM into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wire {
    /// G.711 A-law (`PCMA`).
    Alaw,
    /// G.711 mu-law (`PCMU`).
    Ulaw,
    /// Linear 16-bit, big endian (RTP's `L16`).
    L16,
}

impl Wire {
    /// How `format` is encoded here: mono G.711 or L16 at 8 to 48 kHz.
    pub(crate) fn of(format: &TalkFormat) -> Option<Self> {
        if format.channels != 1 || !(8_000..=48_000).contains(&format.clock_rate) {
            return None;
        }
        match format.codec {
            Codec::Pcma => Some(Self::Alaw),
            Codec::Pcmu => Some(Self::Ulaw),
            Codec::L16 => Some(Self::L16),
            _ => None,
        }
    }

    /// The payload of `pcm` (S16LE, mono; an odd last byte is dropped).
    pub(crate) fn encode(self, pcm: &[u8]) -> Bytes {
        let samples = pcm.as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair));
        match self {
            Self::Alaw => samples.map(oxrtc_audio::g711::encode_alaw).collect::<Vec<u8>>().into(),
            Self::Ulaw => samples.map(oxrtc_audio::g711::encode_ulaw).collect::<Vec<u8>>().into(),
            Self::L16 => samples.flat_map(i16::to_be_bytes).collect::<Vec<u8>>().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn only_mono_g711_and_l16_are_encoded_here() {
        let f = |codec, rate, channels| TalkFormat::new(codec, rate, channels);
        assert_eq!(Wire::of(&f(Codec::Pcma, 8000, 1)), Some(Wire::Alaw));
        assert_eq!(Wire::of(&f(Codec::Pcmu, 8000, 1)), Some(Wire::Ulaw));
        assert_eq!(Wire::of(&f(Codec::L16, 16_000, 1)), Some(Wire::L16));
        assert_eq!(Wire::of(&f(Codec::Pcma, 8000, 2)), None);
        assert_eq!(Wire::of(&f(Codec::Pcma, 4000, 1)), None);
        assert_eq!(Wire::of(&f(Codec::Opus, 48_000, 1)), None);
    }

    #[test]
    fn each_codec_matches_the_audio_crates_tables_and_l16_is_big_endian() {
        let samples = [0_i16, 1000, -1000, 32767, -32768, 12];
        let bytes = pcm(&samples);
        let alaw: Vec<u8> = samples.iter().map(|s| oxrtc_audio::g711::encode_alaw(*s)).collect();
        let ulaw: Vec<u8> = samples.iter().map(|s| oxrtc_audio::g711::encode_ulaw(*s)).collect();
        assert_eq!(Wire::Alaw.encode(&bytes).as_ref(), alaw.as_slice());
        assert_eq!(Wire::Ulaw.encode(&bytes).as_ref(), ulaw.as_slice());
        assert_eq!(&Wire::L16.encode(&bytes)[2..4], &1000_i16.to_be_bytes());
        assert_eq!(Wire::L16.encode(&bytes).len(), bytes.len());
    }

    #[test]
    fn an_odd_byte_is_dropped_and_nothing_gives_nothing() {
        assert_eq!(Wire::Alaw.encode(&[1, 0, 9]).len(), 1);
        assert!(Wire::L16.encode(&[]).is_empty());
    }
}
