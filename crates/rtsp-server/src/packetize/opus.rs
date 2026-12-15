//! Opus (RFC 7587): one packet per frame.

use bytes::BytesMut;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use super::{Family, Payloader, Rtp};

pub(super) const FAMILY: Family =
    Family { codecs: &[Codec::Opus], payloader: |_| Box::new(Opus), static_type: |_| None, fmtp, publishable: true };

fn fmtp(track: &TrackInfo) -> Option<String> {
    (track.channels == 2).then(|| "sprop-stereo=1".to_owned())
}

#[derive(Debug)]
struct Opus;

impl Payloader for Opus {
    fn frame(&mut self, frame: &Frame, _params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        usize::from(rtp.packet(out, ts, true, &[&frame.data]))
    }
}
