//! H.264 in Annex B behind an access unit delimiter, with the track's parameter sets.

use bytes::Bytes;
use oxrtc_core::frame::h264_nal_type;
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use super::annex_b::annex_b;
use super::{Elementary, Es, Family};
use crate::TsError;

/// H.264's access unit delimiter, any picture type.
const AUD: [u8; 2] = [0x09, 0xF0];

pub(super) const FAMILY: Family = Family { codecs: &[Codec::H264], build };

/// H.264, the parameter sets the track description gives.
#[derive(Debug)]
pub(super) struct H264 {
    pub(super) sets: Vec<Bytes>,
}

fn build(track: &TrackInfo) -> Result<Es, TsError> {
    let sets = match &track.params {
        CodecParams::H264 { sps, pps } => vec![sps.clone(), pps.clone()],
        _ => Vec::new(),
    };
    Ok(Es::new(H264 { sets }))
}

impl Elementary for H264 {
    fn stream_type(&self, _channels: u16) -> (u8, Vec<u8>) {
        (0x1B, Vec::new())
    }

    fn video(&self) -> bool {
        true
    }

    fn write(&self, data: &[u8], keyframe: bool) -> Result<Vec<u8>, TsError> {
        annex_b(data, keyframe, &self.sets, &AUD, h264_nal_type, 9, &[7])
    }
}
