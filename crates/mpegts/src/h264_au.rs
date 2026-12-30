//! What is H.264 in [`crate::h26x_au`]: which NAL units are what, where a new
//! picture begins (ITU-T H.264, 7.4.1.2.3 and 7.4.1.2.4) and the parameter
//! sets the track is made from.

use bytes::Bytes;
use oxrtc_core::sei::has_recovery_point;
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use crate::h26x_au::{AuState, Kind, Syntax};
use crate::h264_slice::{Headers, SliceKey};

/// The last slice read: the key that says whether the next one is of the same
/// picture, and its `first_mb_in_slice`.
#[derive(Debug, Clone, Copy)]
struct Last {
    key: Option<SliceKey>,
}

/// H.264's syntax.
#[derive(Debug, Default)]
pub(crate) struct H264 {
    headers: Headers,
    sps: Option<Bytes>,
    pps: Option<Bytes>,
    last: Option<Last>,
}

fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |b| b & 0x1F)
}

impl Syntax for H264 {
    fn kind(&self, nal: &[u8]) -> Kind {
        match nal_type(nal) {
            1..=5 => Kind::Vcl,
            7 => Kind::Sps,
            8 => Kind::Pps,
            9 => Kind::Aud,
            12 => Kind::Filler,
            _ => Kind::Other,
        }
    }

    fn begins_au(&mut self, nal: &[u8], au: &AuState) -> bool {
        match nal_type(nal) {
            1..=5 => {
                let key = self.headers.key(nal);
                // Without the parameter sets the header cannot be read: a slice
                // that starts at the first macroblock starts a picture.
                let new = au.has_vcl
                    && match self.last.and_then(|last| last.key).zip(key) {
                        Some((before, now)) => before != now,
                        None => Headers::first_mb(nal) == Some(0),
                    };
                self.last = Some(Last { key });
                new
            }
            6..=9 | 14..=18 => au.has_vcl,
            _ => false,
        }
    }

    fn note(&mut self, nal: &[u8], kind: Kind) -> bool {
        match kind {
            Kind::Sps if self.headers.sps(nal) => self.sps = Some(Bytes::copy_from_slice(nal)),
            Kind::Pps if self.headers.pps(nal) => self.pps = Some(Bytes::copy_from_slice(nal)),
            _ => return false,
        }
        true
    }

    fn keyframe(&self, nal: &[u8]) -> bool {
        nal_type(nal) == 5
    }

    fn recovery_point(&self, nal: &[u8]) -> bool {
        nal_type(nal) == 6 && has_recovery_point(nal.get(1..).unwrap_or_default())
    }

    fn track(&self) -> Option<TrackInfo> {
        let params = CodecParams::H264 { sps: self.sps.clone()?, pps: self.pps.clone()? };
        params.validate().ok()?;
        Some(TrackInfo::video(Codec::H264).with_params(params))
    }

    fn missing(&self, au: &AuState) -> Vec<Bytes> {
        let mut sets = Vec::new();
        if !au.has_sps {
            sets.extend(self.sps.clone());
        }
        if !au.has_pps {
            sets.extend(self.pps.clone());
        }
        sets
    }
}
