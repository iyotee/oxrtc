//! G.711 (A-law, mu-law) and 16-bit linear PCM: a frame is cut on sample
//! bounds when it exceeds the payload size. G.711 at 8 kHz mono has its
//! static payload types (0 and 8).

use bytes::BytesMut;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use super::{Family, MAX_PAYLOAD, Payloader, Rtp};

pub(super) const FAMILY: Family = Family {
    codecs: &[Codec::Pcma, Codec::Pcmu, Codec::L16],
    payloader: |track| {
        let channels = usize::from(track.channels.max(1));
        let sample_bytes = if track.codec == Codec::L16 { 2 * channels } else { channels };
        Box::new(Samples { sample_bytes })
    },
    static_type,
    fmtp: |_| None,
    publishable: true,
};

fn static_type(track: &TrackInfo) -> Option<u8> {
    match (track.codec, track.clock_rate, track.channels) {
        (Codec::Pcmu, 8000, 1) => Some(0),
        (Codec::Pcma, 8000, 1) => Some(8),
        _ => None,
    }
}

#[derive(Debug)]
struct Samples {
    sample_bytes: usize,
}

impl Payloader for Samples {
    fn frame(&mut self, frame: &Frame, _params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        let chunk = (MAX_PAYLOAD / self.sample_bytes).max(1) * self.sample_bytes;
        let mut written = 0;
        let mut offset = 0u32;
        for piece in frame.data.chunks(chunk) {
            written += usize::from(rtp.packet(out, ts.wrapping_add(offset), false, &[piece]));
            offset = offset.wrapping_add(u32::try_from(piece.len() / self.sample_bytes).unwrap_or(0));
        }
        written
    }
}
