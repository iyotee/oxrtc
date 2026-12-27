//! H.265 in Annex B behind an access unit delimiter, with the track's parameter sets.

use bytes::Bytes;
use oxrtc_core::frame::h265_nal_type;
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use super::annex_b::annex_b;
use super::{Elementary, Es, Family};
use crate::TsError;

/// H.265's access unit delimiter (type 35, layer 0, temporal id 1), any picture type.
const AUD: [u8; 3] = [0x46, 0x01, 0x50];

pub(super) const FAMILY: Family = Family { codecs: &[Codec::H265], build };

/// H.265, likewise.
#[derive(Debug)]
pub(super) struct H265 {
    pub(super) sets: Vec<Bytes>,
}

fn build(track: &TrackInfo) -> Result<Es, TsError> {
    let sets = match &track.params {
        CodecParams::H265 { vps, sps, pps } => vec![vps.clone(), sps.clone(), pps.clone()],
        _ => Vec::new(),
    };
    Ok(Es::new(H265 { sets }))
}

impl Elementary for H265 {
    fn stream_type(&self, _channels: u16) -> (u8, Vec<u8>) {
        (0x24, Vec::new())
    }

    fn video(&self) -> bool {
        true
    }

    fn write(&self, data: &[u8], keyframe: bool) -> Result<Vec<u8>, TsError> {
        annex_b(data, keyframe, &self.sets, &AUD, h265_nal_type, 35, &[32, 33])
    }
}
