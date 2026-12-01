//! AAC as the ADTS stream a file or a socket carries it (ISO/IEC 14496-3,
//! 1.A.2): each access unit behind a seven-byte header that names its profile,
//! sampling rate, channel layout and length. The same header MPEG-TS writes
//! ([`crate::es`]); `GET /api/stream.aac` writes it alone.

use oxrtc_core::{Codec, TrackInfo};

use crate::TsError;
use crate::es::Es;

/// The ADTS header of one AAC track.
#[derive(Debug, Clone)]
pub struct Adts(Es);

impl Adts {
    /// The headers of `track`, or why ADTS does not carry it: it is not AAC,
    /// or its `AudioSpecificConfig` is missing or names what ADTS cannot (an
    /// object type past 4, a rate or a channel layout with no index).
    pub fn of(track: &TrackInfo) -> Result<Self, TsError> {
        if track.codec != Codec::Aac {
            return Err(TsError::Unsupported("ADTS carries AAC alone"));
        }
        Es::of(track).map(Self)
    }

    /// One access unit with its header; an empty one, or one past what the
    /// header's 13-bit length counts, is refused.
    pub fn frame(&self, access_unit: &[u8]) -> Result<Vec<u8>, TsError> {
        self.0.write(access_unit, true)
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use oxrtc_core::CodecParams;

    use super::*;

    fn aac(config: &'static [u8], rate: u32, channels: u16) -> TrackInfo {
        TrackInfo::audio(Codec::Aac, rate, channels)
            .with_params(CodecParams::Aac { config: Bytes::from_static(config) })
    }

    /// The fields of an ADTS header, and the length it says.
    fn header(frame: &[u8]) -> (u8, u8, u8, usize) {
        assert_eq!(&frame[..2], &[0xFF, 0xF1], "sync, MPEG-4, layer 0, no CRC");
        let length = (usize::from(frame[3] & 3) << 11) | (usize::from(frame[4]) << 3) | usize::from(frame[5] >> 5);
        ((frame[2] >> 6) + 1, (frame[2] >> 2) & 0xF, ((frame[2] & 1) << 2) | (frame[3] >> 6), length)
    }

    #[test]
    fn a_frame_carries_its_own_header() {
        // AAC-LC, 48 kHz (index 3), stereo.
        let adts = Adts::of(&aac(&[0x11, 0x90], 48_000, 2)).unwrap();
        let frame = adts.frame(&[7u8; 100]).unwrap();
        assert_eq!(frame.len(), 107);
        assert_eq!(header(&frame), (2, 3, 2, 107), "(object type, rate index, channels, length)");
        assert_eq!(&frame[7..], &[7u8; 100][..]);
        // AAC-LC, 16 kHz (index 8), mono: the header follows the config.
        let mono = Adts::of(&aac(&[0x14, 0x08], 16_000, 1)).unwrap();
        assert_eq!(header(&mono.frame(&[1; 10]).unwrap()), (2, 8, 1, 17));
    }

    #[test]
    fn what_adts_cannot_carry_is_refused_not_cut() {
        assert!(Adts::of(&TrackInfo::audio(Codec::Opus, 48_000, 2)).is_err());
        assert!(Adts::of(&TrackInfo::video(Codec::H264)).is_err());
        assert!(Adts::of(&TrackInfo::audio(Codec::Aac, 48_000, 2)).is_err(), "no AudioSpecificConfig");
        let adts = Adts::of(&aac(&[0x11, 0x90], 48_000, 2)).unwrap();
        assert!(adts.frame(&[]).is_err());
        assert_eq!(header(&adts.frame(&vec![0u8; 0x1FFF - 7]).unwrap()).3, 0x1FFF, "the longest a header counts");
        assert!(adts.frame(&vec![0u8; 0x1FFF - 6]).is_err());
    }
}
