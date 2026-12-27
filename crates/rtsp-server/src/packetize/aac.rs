//! AAC as RFC 3640 `AAC-hbr`: one access unit a packet, one AU header.

use std::fmt::Write as _;

use bytes::BytesMut;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use super::{Family, Payloader, Rtp, hex};

pub(super) const FAMILY: Family =
    Family { codecs: &[Codec::Aac], payloader: |_| Box::new(Aac), static_type: |_| None, fmtp, publishable: true };

fn fmtp(track: &TrackInfo) -> Option<String> {
    let mut f =
        "streamtype=5;profile-level-id=1;mode=AAC-hbr;sizelength=13;indexlength=3;indexdeltalength=3".to_owned();
    if let CodecParams::Aac { config } = &track.params {
        let _ = write!(f, ";config={}", hex(config));
    }
    Some(f)
}

#[derive(Debug)]
struct Aac;

impl Payloader for Aac {
    fn frame(&mut self, frame: &Frame, _params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        let data = &frame.data;
        // AU-headers-length (16 bits), then one header: 13-bit size, 3-bit index.
        let Ok(size) = u16::try_from(data.len()) else { return 0 };
        if size >= 1 << 13 {
            return 0;
        }
        let header = [0x00, 0x10, (size >> 5) as u8, ((size & 0x1f) << 3) as u8];
        usize::from(rtp.packet(out, ts, true, &[&header, data]))
    }
}
