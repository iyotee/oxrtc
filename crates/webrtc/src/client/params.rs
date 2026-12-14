//! Codec configuration of a pulled video track, read from the stream itself.
//!
//! A WebRTC sender repeats its parameter sets in front of every keyframe (the
//! SDP of a WebRTC offer has no `sprop-parameter-sets` to speak of), so the
//! track's [`CodecParams`] are the sets of the first keyframe that carries
//! them: the stream's tracks are announced at that keyframe (D111).

use bytes::Bytes;
use oxrtc_core::frame::{AnnexBUnits, h264_nal_type, h265_nal_type};
use oxrtc_core::{Codec, CodecParams};

/// Whether `annex_b` (a depacketized access unit, start codes in place of
/// length prefixes) is a picture a decoder can start from: a keyframe, by the
/// NAL types of its codec, with the parameter sets it needs in it or already
/// known.
pub(crate) fn parameter_sets(codec: Codec, annex_b: &[u8]) -> Option<CodecParams> {
    match codec {
        Codec::H264 => {
            let (mut sps, mut pps) = (None, None);
            for nal in AnnexBUnits::new(annex_b) {
                match h264_nal_type(nal) {
                    Some(7) if sps.is_none() => sps = Some(Bytes::copy_from_slice(nal)),
                    Some(8) if pps.is_none() => pps = Some(Bytes::copy_from_slice(nal)),
                    _ => {}
                }
            }
            Some(CodecParams::H264 { sps: sps?, pps: pps? })
        }
        Codec::H265 => {
            let (mut vps, mut sps, mut pps) = (None, None, None);
            for nal in AnnexBUnits::new(annex_b) {
                match h265_nal_type(nal) {
                    Some(32) if vps.is_none() => vps = Some(Bytes::copy_from_slice(nal)),
                    Some(33) if sps.is_none() => sps = Some(Bytes::copy_from_slice(nal)),
                    Some(34) if pps.is_none() => pps = Some(Bytes::copy_from_slice(nal)),
                    _ => {}
                }
            }
            Some(CodecParams::H265 { vps: vps?, sps: sps?, pps: pps? })
        }
        _ => Some(CodecParams::None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: [u8; 4] = [0, 0, 0, 1];

    fn unit(header: &[u8], body: u8) -> Vec<u8> {
        [&START[..], header, &[body]].concat()
    }

    #[test]
    fn an_h264_keyframe_with_its_sets_yields_them_without_start_codes() {
        let data = [unit(&[0x67], 1), unit(&[0x68], 2), unit(&[0x65], 3)].concat();
        let Some(CodecParams::H264 { sps, pps }) = parameter_sets(Codec::H264, &data) else { panic!("no sets") };
        assert_eq!(&sps[..], &[0x67, 1]);
        assert_eq!(&pps[..], &[0x68, 2]);
    }

    #[test]
    fn a_picture_without_its_sets_yields_none() {
        assert!(parameter_sets(Codec::H264, &unit(&[0x65], 3)).is_none());
        let only_sps = [unit(&[0x67], 1), unit(&[0x65], 3)].concat();
        assert!(parameter_sets(Codec::H264, &only_sps).is_none());
        assert!(parameter_sets(Codec::H265, &unit(&[0x26, 1], 3)).is_none());
    }

    #[test]
    fn an_h265_keyframe_yields_its_three_sets() {
        let data = [unit(&[0x40, 1], 1), unit(&[0x42, 1], 2), unit(&[0x44, 1], 3), unit(&[0x26, 1], 4)].concat();
        let Some(CodecParams::H265 { vps, sps, pps }) = parameter_sets(Codec::H265, &data) else { panic!("no sets") };
        assert_eq!((vps[0], sps[0], pps[0]), (0x40, 0x42, 0x44));
    }

    #[test]
    fn sound_needs_no_sets() {
        assert_eq!(parameter_sets(Codec::Opus, &[1, 2, 3]), Some(CodecParams::None));
    }
}
