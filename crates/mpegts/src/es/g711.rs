//! G.711 behind go2rtc's stream types (`0x90` A-law, `0x91` mu-law), for the
//! streaming writer, when asked, and for no other writer: no browser decodes
//! it in an HLS segment, and FFmpeg 8.0.1 reads neither type (measured:
//! `0x90`, `0x91` and the private `0x06` give an unknown codec or a data
//! stream). This crate's demuxer reads them: one byte per sample, no header.

use oxrtc_core::{Codec, TrackInfo};

use super::{Elementary, Es};
use crate::TsError;

/// The codecs of this file: [`Es::of_stream`] takes them, [`Es::of`] does not.
pub(super) const CODECS: &[Codec] = &[Codec::Pcma, Codec::Pcmu];

/// G.711 as it is: the stream type tells the law.
#[derive(Debug)]
pub(super) struct G711 {
    a_law: bool,
}

pub(super) fn build(track: &TrackInfo) -> Result<Es, TsError> {
    if track.clock_rate != 8_000 || track.channels != 1 {
        return Err(TsError::Unsupported("G.711 that is not 8 kHz mono"));
    }
    Ok(Es::new(G711 { a_law: track.codec == Codec::Pcma }))
}

impl Elementary for G711 {
    fn stream_type(&self, _channels: u16) -> (u8, Vec<u8>) {
        (if self.a_law { 0x90 } else { 0x91 }, Vec::new())
    }

    fn video(&self) -> bool {
        false
    }

    fn write(&self, data: &[u8], _keyframe: bool) -> Result<Vec<u8>, TsError> {
        if data.is_empty() {
            return Err(TsError::BadFrame("an empty G.711 frame"));
        }
        Ok(data.to_vec())
    }
}
