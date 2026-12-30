//! AC-3 as RFC 4184 and E-AC-3 as RFC 4598: a 2-byte header, then as many
//! whole syncframes as fit (the header counts them), or a piece of one that does
//! not fit alone (the header counts the pieces). The clock is the sample rate.
//! The marker is on a packet of whole frames and on a frame's last piece.

use bytes::BytesMut;
use oxrtc_codec::ac3::{self, Syncframe};
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use super::refused::Refused;
use super::{Family, Payloader, Rtp};

pub(super) const FAMILY: Family =
    Family { codecs: &[Codec::Ac3, Codec::Eac3], payloader, static_type: |_| None, fmtp: |_| None, publishable: true };

fn payloader(track: &TrackInfo) -> Box<dyn Payloader> {
    Box::new(Dolby { enhanced: track.codec == Codec::Eac3, refused: Refused::default() })
}

/// The payload header of both formats.
const HEADER: usize = 2;
/// Samples of an AC-3 syncframe.
const AC3_SAMPLES: u32 = 1536;

#[derive(Debug)]
pub(super) struct Dolby {
    enhanced: bool,
    pub(super) refused: Refused,
}

/// One syncframe and the samples before it.
struct Part {
    start: usize,
    end: usize,
    ticks: u32,
}

/// The syncframes `data` is made of, each one right after the other. An AC-3
/// track takes AC-3 frames only; an E-AC-3 track also takes the AC-3 core frame
/// a dependent substream extends.
fn parts(data: &[u8], enhanced: bool) -> Vec<Part> {
    let mut found = Vec::new();
    let (mut at, mut next, mut current) = (0usize, 0u32, 0u32);
    while let Some(frame) = data.get(at..).and_then(ac3::parse) {
        let end = at + frame.len();
        if end > data.len() || end <= at {
            break;
        }
        // The frames of one E-AC-3 access unit (the other substreams) are of the
        // same time: only an independent frame of substream 0 moves it on.
        let samples = match frame {
            Syncframe::Ac3(_) => Some(AC3_SAMPLES),
            Syncframe::Eac3(_) if !enhanced => return Vec::new(),
            Syncframe::Eac3(f) => (f.stream_type != 1 && f.substream == 0).then(|| f.samples()),
        };
        if let Some(samples) = samples {
            current = next;
            next = next.wrapping_add(samples);
        }
        found.push(Part { start: at, end, ticks: current });
        at = end;
    }
    found
}

impl Payloader for Dolby {
    fn frame(&mut self, frame: &Frame, _params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize {
        let data: &[u8] = &frame.data;
        let parts = parts(data, self.enhanced);
        if parts.is_empty() {
            return self.refused.note(if self.enhanced { "E-AC-3" } else { "AC-3" });
        }
        let max = rtp.max_payload.saturating_sub(HEADER).max(1);
        let mut written = 0;
        let mut rest = parts.as_slice();
        while let Some(first) = rest.first() {
            let at = ts.wrapping_add(first.ticks);
            let whole = rest.iter().take(255).take_while(|p| p.end - first.start <= max).count();
            if let Some(last) = whole.checked_sub(1).and_then(|i| rest.get(i)) {
                let payload = data.get(first.start..last.end).unwrap_or_default();
                let header = [0, u8::try_from(whole).unwrap_or(u8::MAX)];
                written += usize::from(rtp.packet(out, at, true, &[&header, payload]));
            } else {
                let cut = data.get(first.start..first.end).unwrap_or_default();
                let pieces = cut.len().div_ceil(max);
                let count = u8::try_from(pieces).unwrap_or(u8::MAX);
                for (i, piece) in cut.chunks(max).enumerate() {
                    let kind = match i {
                        // RFC 4598 says only "a fragment"; RFC 4184 says which one, and
                        // whether the first holds the first 5/8 of the frame.
                        _ if self.enhanced => 1,
                        0 if piece.len() * 8 >= cut.len() * 5 => 1,
                        0 => 2,
                        _ => 3,
                    };
                    written += usize::from(rtp.packet(out, at, i + 1 == pieces, &[&[kind, count], piece]));
                }
            }
            rest = rest.get(whole.max(1)..).unwrap_or_default();
        }
        written
    }
}
