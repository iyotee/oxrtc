//! MPEG-1 and MPEG-2 video as RFC 2250 section 3.4 (`MPV`, static type 32): a
//! 4-byte video-specific header, then headers and slices. A picture starts a
//! packet; a packet holds whole slices while they fit, a slice too large for one
//! is cut, and nothing else starts in the packet that ends it. The marker is on
//! the picture's last packet. No MPEG-2 header extension (`T` = 0), which
//! FFmpeg and MediaMTX send none of either.

use bytes::BytesMut;
use oxrtc_codec::mpeg12v::{self, Picture, PictureType};
use oxrtc_codec::startcode;
use oxrtc_core::{Codec, CodecParams, Frame};

use super::refused::Refused;
use super::{Family, Payloader, Rtp};

pub(super) const FAMILY: Family = Family {
    codecs: &[Codec::Mpeg12Video],
    payloader: |_| Box::new(Mpeg12v::default()),
    static_type: |_| Some(32),
    fmtp: |_| None,
    publishable: true,
};

/// The video-specific header.
const HEADER: usize = 4;
/// The start codes of slices.
const SLICES: std::ops::RangeInclusive<u8> = 0x01..=0xAF;

#[derive(Debug, Default)]
pub(super) struct Mpeg12v {
    pub(super) refused: Refused,
}

/// A run of the frame that starts at a picture or slice start code (or at the
/// frame's start) and goes to the next one.
#[derive(Debug, Clone, Copy)]
struct Segment {
    end: usize,
    slice: bool,
}

/// The segments of a frame, in order.
fn segments(data: &[u8]) -> Vec<Segment> {
    let mut found: Vec<Segment> = Vec::new();
    let mut slice = false;
    for (at, code) in startcode::all(data) {
        let is_slice = SLICES.contains(&code);
        if !is_slice && code != mpeg12v::PICTURE {
            continue;
        }
        if at > 0 {
            found.push(Segment { end: at, slice });
        }
        slice = is_slice;
    }
    found.push(Segment { end: data.len(), slice });
    found
}

/// Where segment `index` starts.
fn start_of(segments: &[Segment], index: usize) -> usize {
    index.checked_sub(1).and_then(|i| segments.get(i)).map_or(0, |s| s.end)
}

/// Where the packet that starts at `pos` ends, and the index of the first
/// segment not wholly sent by then. `next` is the segment `pos` is in.
fn cut(segments: &[Segment], next: usize, pos: usize, max: usize) -> (usize, usize) {
    let start = start_of(segments, next);
    let limit = pos.saturating_add(max);
    let mut end = pos;
    let mut at = next;
    let mut slices = false;
    while let Some(segment) = segments.get(at).filter(|s| s.end <= limit) {
        end = segment.end;
        slices |= segment.slice;
        at += 1;
        // The end of a slice that was cut: nothing follows it in its packet.
        if pos > start {
            return (end, at);
        }
    }
    let rest = segments.get(at);
    // Nothing whole fits, or only headers did: the next one starts here, cut.
    match rest {
        Some(_) if end == pos || !slices => (limit, at),
        _ => (end, at),
    }
}

/// `FBV BFC FFV FFC`: the motion vector codes of a P or B picture's header
/// (10 bits of temporal reference, 3 of type and 16 of `vbv_delay` come first).
fn vector_codes(data: &[u8], picture: &Picture) -> u8 {
    let mut bytes = [0u8; 8];
    let body = data.get(picture.offset + 4..).unwrap_or_default();
    for (to, from) in bytes.iter_mut().zip(body) {
        *to = *from;
    }
    let bits = u64::from_be_bytes(bytes);
    let field = |skip: u32, width: u32| ((bits << skip) >> (64 - width)) as u8;
    let (forward, backward) = match picture.kind {
        PictureType::P => (field(29, 4), 0),
        PictureType::B => (field(29, 4), field(33, 4)),
        _ => (0, 0),
    };
    (backward << 4) | forward
}

impl Payloader for Mpeg12v {
    fn frame(&mut self, frame: &Frame, _params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        let data: &[u8] = &frame.data;
        let pictures = mpeg12v::scan_pictures(data);
        if !data.starts_with(&[0, 0, 1]) || pictures.is_empty() {
            return self.refused.note("MPEG video");
        }
        let segments = segments(data);
        let sequence = data.starts_with(&[0, 0, 1, mpeg12v::SEQUENCE]);
        let max = rtp.max_payload.saturating_sub(HEADER).max(1);
        let (mut pos, mut next, mut written) = (0, 0, 0);
        while pos < data.len() {
            let (end, after) = cut(&segments, next, pos, max);
            let end = end.min(data.len());
            let Some(piece) = data.get(pos..end).filter(|p| !p.is_empty()) else { break };
            // The picture the packet's bytes belong to: the last one that starts
            // before the packet ends (a second field has its own header).
            let Some(picture) = pictures.iter().rev().find(|p| p.offset < end).or(pictures.first()) else { break };
            // B: a slice starts the payload, or only headers are ahead of one.
            let slice = segments.iter().enumerate().skip(next).find(|(_, s)| s.slice);
            let begins =
                pos == start_of(&segments, next) && slice.is_some_and(|(index, _)| start_of(&segments, index) < end);
            // E: the payload ends where a slice ends.
            let ends = after.checked_sub(1).and_then(|i| segments.get(i)).is_some_and(|s| s.slice && s.end == end);
            let kind = match picture.kind {
                PictureType::I => 1u8,
                PictureType::P => 2,
                PictureType::B => 3,
                PictureType::D => 4,
            };
            let header = [
                ((picture.temporal_reference >> 8) & 0x03) as u8,
                picture.temporal_reference as u8,
                (u8::from(pos == 0 && sequence) << 5) | (u8::from(begins) << 4) | (u8::from(ends) << 3) | kind,
                vector_codes(data, picture),
            ];
            written += usize::from(rtp.packet(out, ts, end == data.len(), &[&header, piece]));
            pos = end;
            next = after;
        }
        written
    }
}
