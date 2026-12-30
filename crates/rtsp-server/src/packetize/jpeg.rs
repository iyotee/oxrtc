//! Motion JPEG as RFC 2435 (`crate::jpeg` reads the file's markers). Static
//! payload type 26. A publisher may send it too (`ANNOUNCE`, F13P3): the
//! depacketizer is the one of the RTSP cameras that send Motion JPEG.

use bytes::BytesMut;
use oxrtc_core::{Codec, CodecParams, Frame};

use super::{Family, Payloader, Rtp};
use crate::jpeg;

pub(super) const FAMILY: Family = Family {
    codecs: &[Codec::Jpeg],
    payloader: |_| Box::new(Jpeg { refusal_logged: false }),
    static_type: |_| Some(26),
    fmtp: |_| None,
    publishable: true,
};

#[derive(Debug)]
struct Jpeg {
    /// A JPEG that RTP/JPEG cannot carry was refused and said so (once).
    refusal_logged: bool,
}

impl Payloader for Jpeg {
    /// One JPEG as RFC 2435 packets. One this format cannot carry (progressive,
    /// 4:4:4, a side above 2040 pixels...) is dropped, and said once: the
    /// reader sees a gap, not a corrupt picture. Huffman tables of the
    /// picture's own are not a reason: `jpeg.rs` codes the scan again.
    fn frame(&mut self, frame: &Frame, _params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        let jpeg = match jpeg::parse(&frame.data) {
            Ok(jpeg) => jpeg,
            Err(error) => {
                if !std::mem::replace(&mut self.refusal_logged, true) {
                    tracing::warn!(%error, "rtsp: a JPEG frame is not sent (RTP/JPEG carries baseline 4:2:0 and 4:2:2 only)");
                }
                return 0;
            }
        };
        let mut written = 0;
        for fragment in jpeg.fragments(rtp.max_payload) {
            written += usize::from(rtp.packet(out, ts, fragment.last, &[fragment.header(), fragment.data]));
        }
        written
    }
}
