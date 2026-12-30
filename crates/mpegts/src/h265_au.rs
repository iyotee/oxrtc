//! What is H.265 in [`crate::h26x_au`]: which NAL units are what, where a new
//! picture begins (ITU-T H.265, 7.4.2.4.4) and the parameter sets the track is
//! made from.

use bytes::Bytes;
use oxrtc_core::h265::sps_profile_tier_level;
use oxrtc_core::sei::has_recovery_point;
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use crate::h26x_au::{AuState, Kind, Syntax};

/// H.265's syntax.
#[derive(Debug, Default)]
pub(crate) struct H265 {
    vps: Option<Bytes>,
    sps: Option<Bytes>,
    pps: Option<Bytes>,
}

fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |b| (b >> 1) & 0x3F)
}

/// `nuh_layer_id`: the units of a layer above the base are not read.
fn layer(nal: &[u8]) -> u8 {
    let (first, second) = (nal.first().copied().unwrap_or(0), nal.get(1).copied().unwrap_or(0));
    ((first & 1) << 5) | (second >> 3)
}

impl Syntax for H265 {
    fn kind(&self, nal: &[u8]) -> Kind {
        if layer(nal) != 0 {
            return Kind::Filler;
        }
        match nal_type(nal) {
            0..=31 => Kind::Vcl,
            32 => Kind::Vps,
            33 => Kind::Sps,
            34 => Kind::Pps,
            35 => Kind::Aud,
            38 => Kind::Filler,
            _ => Kind::Other,
        }
    }

    fn begins_au(&mut self, nal: &[u8], au: &AuState) -> bool {
        if layer(nal) != 0 {
            return false;
        }
        match nal_type(nal) {
            // first_slice_segment_in_pic_flag, the first bit after the header.
            0..=31 => au.has_vcl && nal.get(2).is_some_and(|b| b & 0x80 != 0),
            32..=35 | 39 | 41..=44 | 48..=55 => au.has_vcl,
            _ => false,
        }
    }

    fn note(&mut self, nal: &[u8], kind: Kind) -> bool {
        let slot = match kind {
            Kind::Vps => &mut self.vps,
            Kind::Sps if sps_profile_tier_level(nal).is_some() => &mut self.sps,
            Kind::Pps => &mut self.pps,
            _ => return false,
        };
        *slot = Some(Bytes::copy_from_slice(nal));
        true
    }

    fn keyframe(&self, nal: &[u8]) -> bool {
        matches!(nal_type(nal), 16..=21)
    }

    fn recovery_point(&self, nal: &[u8]) -> bool {
        nal_type(nal) == 39 && has_recovery_point(nal.get(2..).unwrap_or_default())
    }

    fn track(&self) -> Option<TrackInfo> {
        let params = CodecParams::H265 { vps: self.vps.clone()?, sps: self.sps.clone()?, pps: self.pps.clone()? };
        params.validate().ok()?;
        Some(TrackInfo::video(Codec::H265).with_params(params))
    }

    fn missing(&self, au: &AuState) -> Vec<Bytes> {
        let mut sets = Vec::new();
        if !au.has_vps {
            sets.extend(self.vps.clone());
        }
        if !au.has_sps {
            sets.extend(self.sps.clone());
        }
        if !au.has_pps {
            sets.extend(self.pps.clone());
        }
        sets
    }
}
