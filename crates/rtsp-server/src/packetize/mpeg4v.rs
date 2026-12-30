//! MPEG-4 Visual as RFC 3016 (`MP4V-ES`): a VOP, with whatever headers come
//! ahead of it, cut at the payload size, the marker on its last packet. A key
//! frame that carries no Video Object Layer gets the configuration in front of
//! it, so that a reader that joins late can start there.

use std::borrow::Cow;
use std::fmt::Write as _;

use bytes::BytesMut;
use oxrtc_codec::mpeg4v::{self, Config};
use oxrtc_codec::startcode;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use super::refused::Refused;
use super::{Family, Payloader, Rtp, hex};

pub(super) const FAMILY: Family = Family {
    codecs: &[Codec::Mpeg4Video],
    payloader: |_| Box::new(Mpeg4v::default()),
    static_type: |_| None,
    fmtp,
    publishable: true,
};

/// `profile-level-id` (1, RFC 3016's default, when the configuration names
/// none) and `config`, the bytes ahead of the first picture.
fn fmtp(track: &TrackInfo) -> Option<String> {
    let CodecParams::Mpeg4Video { config } = &track.params else { return Some("profile-level-id=1".to_owned()) };
    let level = mpeg4v::parse_config(config).and_then(|c| c.profile_level).unwrap_or(1);
    let mut f = format!("profile-level-id={level}");
    let _ = write!(f, "; config={}", hex(config));
    Some(f)
}

#[derive(Debug, Default)]
pub(super) struct Mpeg4v {
    pub(super) refused: Refused,
}

/// Start code values: the VOP, and the range of the Video Object Layer.
const VOP: u8 = 0xB6;
const LAYERS: std::ops::RangeInclusive<u8> = 0x20..=0x2F;

/// What the frame holds ahead of its first picture: where that picture starts,
/// and whether a layer comes with it. `None` when the frame does not start with
/// a start code, holds no VOP, or its VOP header does not parse under the layer
/// known (the frame's own, or the track's).
fn check(data: &[u8], config: Option<&Config>) -> Option<bool> {
    if !data.starts_with(&[0, 0, 1]) {
        return None;
    }
    let mut layer = false;
    for (at, code) in startcode::all(data) {
        if code == VOP {
            // A VOP has at least its header behind the start code.
            let vop = data.get(at..).filter(|v| v.len() > 4)?;
            let own = if layer { mpeg4v::parse_config(data.get(..at)?) } else { None };
            if let Some(known) = own.as_ref().or(config) {
                mpeg4v::parse_vop(vop, &known.vol)?;
            }
            return Some(layer);
        }
        layer |= LAYERS.contains(&code);
    }
    None
}

/// How many bytes of `rest` the next packet takes: all when they fit, else up
/// to the last start code in the second half of the budget (a video packet or a
/// header starts a packet of its own where it can), else the budget.
fn cut(rest: &[u8], max: usize) -> usize {
    if rest.len() <= max {
        return rest.len();
    }
    let from = (max / 2).max(1);
    let window = rest.get(from..(max + 3).min(rest.len())).unwrap_or_default();
    window.windows(3).rposition(|w| w == [0, 0, 1]).map_or(max, |at| from + at)
}

impl Payloader for Mpeg4v {
    fn frame(&mut self, frame: &Frame, params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        let config = match params {
            CodecParams::Mpeg4Video { config } => mpeg4v::parse_config(config),
            _ => None,
        };
        let Some(layer) = check(&frame.data, config.as_ref()) else { return self.refused.note("MPEG-4 video") };
        let data: Cow<'_, [u8]> = match &config {
            Some(config) if frame.keyframe && !layer => Cow::Owned([&config.bytes[..], &frame.data[..]].concat()),
            _ => Cow::Borrowed(&frame.data[..]),
        };
        let mut rest: &[u8] = &data;
        let mut written = 0;
        while !rest.is_empty() {
            let (piece, tail) = rest.split_at(cut(rest, rtp.max_payload));
            written += usize::from(rtp.packet(out, ts, tail.is_empty(), &[piece]));
            rest = tail;
        }
        written
    }
}
