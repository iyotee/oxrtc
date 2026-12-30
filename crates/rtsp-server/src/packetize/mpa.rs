//! MPEG audio as RFC 2250 section 3.5 (`MPA`, static type 14): a 4-byte header
//! whose last two bytes are the fragmentation offset, then as many whole frames
//! of the access unit as fit, or a piece of one that does not fit alone.

use bytes::BytesMut;
use oxrtc_codec::mpa::{self, Header};
use oxrtc_core::{Codec, CodecParams, Frame};

use super::refused::Refused;
use super::{Family, Payloader, Rtp};

pub(super) const FAMILY: Family = Family {
    codecs: &[Codec::MpegAudio],
    payloader: |_| Box::new(Mpa::default()),
    static_type: |_| Some(14),
    fmtp: |_| None,
    publishable: true,
};

/// The MPEG audio header of RFC 2250.
const HEADER: usize = 4;
/// Ticks a second of the RTP clock of MPEG audio.
const CLOCK: u64 = 90_000;

#[derive(Debug, Default)]
pub(super) struct Mpa {
    pub(super) refused: Refused,
}

/// One MPEG audio frame of the access unit and the ticks before it.
struct Part {
    start: usize,
    end: usize,
    ticks: u32,
}

/// The whole frames `data` is made of, from its start (an ID3v2 tag skipped),
/// each one right after the other.
fn parts(data: &[u8]) -> Vec<Part> {
    let mut found = Vec::new();
    let mut at = mpa::id3v2_len(data).unwrap_or(0);
    let mut samples = 0u64;
    while let Some(header) = data.get(at..).and_then(mpa::parse_header) {
        let end = at + header.frame_len();
        if end > data.len() || end <= at {
            break;
        }
        found.push(Part { start: at, end, ticks: ticks(samples, &header) });
        samples += u64::from(header.samples());
        at = end;
    }
    found
}

/// `samples` of this stream in ticks of the RTP clock.
fn ticks(samples: u64, header: &Header) -> u32 {
    // RTP time is modulo 2^32: truncation is the intent.
    (samples * CLOCK / u64::from(header.sample_rate.max(1))) as u32
}

impl Payloader for Mpa {
    fn frame(&mut self, frame: &Frame, _params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        let data: &[u8] = &frame.data;
        let parts = parts(data);
        if parts.is_empty() {
            return self.refused.note("MPEG audio");
        }
        let max = rtp.max_payload.saturating_sub(HEADER).max(1);
        let mut written = 0;
        let mut rest = parts.as_slice();
        while let Some(first) = rest.first() {
            let at = ts.wrapping_add(first.ticks);
            let whole = rest.iter().take_while(|p| p.end - first.start <= max).count();
            if let Some(last) = whole.checked_sub(1).and_then(|i| rest.get(i)) {
                let payload = data.get(first.start..last.end).unwrap_or_default();
                written += usize::from(rtp.packet(out, at, false, &[&[0; HEADER], payload]));
            } else {
                let cut = data.get(first.start..first.end).unwrap_or_default();
                for (i, piece) in cut.chunks(max).enumerate() {
                    // A frame is under 3 KB: its offsets fit the 16 bits.
                    let offset = ((i * max) as u16).to_be_bytes();
                    let header = [0, 0, offset[0], offset[1]];
                    written += usize::from(rtp.packet(out, at, false, &[&header, piece]));
                }
            }
            rest = rest.get(whole.max(1)..).unwrap_or_default();
        }
        written
    }
}
