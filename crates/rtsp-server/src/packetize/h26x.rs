//! H.264 (RFC 6184) and H.265 (RFC 7798): single NAL units and fragmentation
//! units, the parameter sets in band ahead of a keyframe.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::BytesMut;
use oxrtc_core::frame::{h264_nal_type, h265_nal_type};
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use super::{Family, Payloader, Rtp, hex};

pub(super) const FU_A: u8 = 28;
pub(super) const H265_FU: u8 = 49;
const START: u8 = 0x80;
const END: u8 = 0x40;

pub(super) const FAMILY: Family = Family {
    codecs: &[Codec::H264, Codec::H265],
    payloader: |track| Box::new(H26x { codec: track.codec }),
    static_type: |_| None,
    fmtp,
    publishable: true,
};

/// The `a=fmtp` of an H.264 or H.265 track: the parameter sets, when known.
fn fmtp(track: &TrackInfo) -> Option<String> {
    match (track.codec, &track.params) {
        (Codec::H264, CodecParams::H264 { sps, pps }) => {
            let mut f =
                format!("packetization-mode=1;sprop-parameter-sets={},{}", STANDARD.encode(sps), STANDARD.encode(pps));
            if let Some(profile) = sps.get(1..4) {
                let _ = write!(f, ";profile-level-id={}", hex(profile));
            }
            Some(f)
        }
        (Codec::H264, _) => Some("packetization-mode=1".to_owned()),
        (Codec::H265, CodecParams::H265 { vps, sps, pps }) => Some(format!(
            "sprop-vps={};sprop-sps={};sprop-pps={}",
            STANDARD.encode(vps),
            STANDARD.encode(sps),
            STANDARD.encode(pps)
        )),
        _ => None,
    }
}

#[derive(Debug)]
struct H26x {
    codec: Codec,
}

impl Payloader for H26x {
    fn frame(&mut self, frame: &Frame, params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        let mut nals: Vec<&[u8]> = Vec::new();
        if frame.keyframe {
            self.parameter_sets(frame, params, &mut nals);
        }
        nals.extend(frame.nal_units());
        let count = nals.len();
        let mut written = 0;
        for (index, nal) in nals.into_iter().enumerate() {
            written += self.nal(rtp, nal, ts, index + 1 == count, out);
        }
        written
    }
}

impl H26x {
    /// The parameter sets `params` holds and the frame does not carry.
    fn parameter_sets<'a>(&self, frame: &Frame, params: &'a CodecParams, nals: &mut Vec<&'a [u8]>) {
        let carried = |is: &dyn Fn(&[u8]) -> bool| frame.nal_units().any(is);
        match (self.codec, params) {
            (Codec::H264, CodecParams::H264 { sps, pps }) => {
                if !carried(&|n| h264_nal_type(n) == Some(7)) {
                    nals.push(sps);
                }
                if !carried(&|n| h264_nal_type(n) == Some(8)) {
                    nals.push(pps);
                }
            }
            (Codec::H265, CodecParams::H265 { vps, sps, pps }) => {
                for (set, kind) in [(vps, 32), (sps, 33), (pps, 34)] {
                    if !carried(&|n| h265_nal_type(n) == Some(kind)) {
                        nals.push(set);
                    }
                }
            }
            _ => {}
        }
        nals.retain(|n| !n.is_empty());
    }

    fn nal(&mut self, rtp: &mut Rtp, nal: &[u8], ts: u32, last: bool, out: &mut BytesMut) -> usize {
        if nal.len() <= rtp.max_payload {
            return usize::from(rtp.packet(out, ts, last, &[nal]));
        }
        // Fragmentation: the NAL header is replaced by the FU indicator/header.
        let (prefix, body): (Vec<u8>, &[u8]) = match self.codec {
            Codec::H264 => match nal.split_first() {
                Some((&hdr, body)) => (vec![(hdr & 0xe0) | FU_A, hdr & 0x1f], body),
                None => return 0,
            },
            _ => match nal.split_first_chunk::<2>() {
                Some((&[h0, h1], body)) => (vec![(h0 & 0x81) | (H265_FU << 1), h1, (h0 >> 1) & 0x3f], body),
                None => return 0,
            },
        };
        let Some((&fu_type, indicator)) = prefix.split_last() else { return 0 };
        let chunk = rtp.max_payload.saturating_sub(prefix.len()).max(1);
        let pieces = body.len().div_ceil(chunk);
        let mut written = 0;
        for (index, piece) in body.chunks(chunk).enumerate() {
            let mut fu = fu_type;
            if index == 0 {
                fu |= START;
            }
            let end = index + 1 == pieces;
            if end {
                fu |= END;
            }
            written += usize::from(rtp.packet(out, ts, last && end, &[indicator, &[fu], piece]));
        }
        written
    }
}
