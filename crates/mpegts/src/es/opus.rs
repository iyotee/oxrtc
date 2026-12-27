//! Opus behind its control header.

use oxrtc_core::{Codec, TrackInfo};

use super::{Elementary, Es, Family};
use crate::TsError;

pub(super) const FAMILY: Family = Family { codecs: &[Codec::Opus], build };

/// Opus.
#[derive(Debug)]
pub(super) struct Opus;

fn build(track: &TrackInfo) -> Result<Es, TsError> {
    if track.clock_rate != 48_000 {
        return Err(TsError::Unsupported("Opus at a clock other than 48 kHz"));
    }
    if !(1..=2).contains(&track.channels) {
        return Err(TsError::Unsupported("Opus beyond two channels"));
    }
    Ok(Es::new(Opus))
}

impl Elementary for Opus {
    // registration_descriptor 'Opus', then the DVB extension
    // descriptor of Opus (tag 0x80) with its channel configuration.
    fn stream_type(&self, channels: u16) -> (u8, Vec<u8>) {
        (0x06, vec![0x05, 4, b'O', b'p', b'u', b's', 0x7F, 2, 0x80, channels.min(2) as u8])
    }

    fn video(&self) -> bool {
        false
    }

    fn private_stream(&self) -> bool {
        true
    }

    fn write(&self, data: &[u8], _keyframe: bool) -> Result<Vec<u8>, TsError> {
        if data.is_empty() {
            return Err(TsError::BadFrame("an empty Opus packet"));
        }
        // control_header_prefix 0x3FF, no trim, no extension.
        let mut out = vec![0x7F, 0xE0];
        out.resize(2 + data.len() / 255, 0xFF);
        out.push((data.len() % 255) as u8);
        out.extend_from_slice(data);
        Ok(out)
    }
}
