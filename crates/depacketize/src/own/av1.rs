//! AV1 over RTP (the AOMedia "RTP Payload Format For AV1", version 1.0) to
//! temporal units (F30 WEB3).
//!
//! A packet is an aggregation header, `Z Y W W N . . .`, then OBU elements:
//! `Z` says the first element continues the last one of the packet before, `Y`
//! that the last one continues in the next, `W` how many elements the packet has
//! (0: every one is preceded by its `leb128` length; 1 to 3: all but the last
//! are), `N` that the packet opens a new coded video sequence.
//!
//! # The unit this hands on
//!
//! The one form of an AV1 temporal unit in the whole gateway, which the MP4
//! writer, str0m's packetizer and the RTSP egress read from (WEB4 to WEB6):
//!
//! - every OBU has `obu_has_size_field = 1` (the low-overhead format: an RTP
//!   payload strips the field, [`oxrtc_codec::av1::Obu::sized`] writes it back);
//! - the temporal delimiter is removed (an MP4 sample has none, and each RTP
//!   unit is delimited by its marker), and so are padding OBUs and tile lists;
//! - on every key frame the sequence header is in the unit, in front of the
//!   frames: the one the unit carries, or, when the sender repeated it only at
//!   the start of the stream, the last one seen.
//!
//! A unit is a key frame when it holds a shown `KEY_FRAME` header; the `N` bit
//! is a hint the headers decide against.

use bytes::Bytes;
use oxrtc_codec::av1::{self, obu};
use oxrtc_core::{Codec, CodecParams};

use super::run::{Admit, Run};
use super::{Built, FrameRtp, RtpIn};
use crate::{Depacketized, DepacketizerSpec};

/// The depacketizer of one AV1 track.
#[derive(Default)]
pub(super) struct Av1 {
    run: Run,
    /// OBUs of the unit in progress, each with its size field.
    held: Vec<u8>,
    /// How many OBUs `held` has.
    obus: usize,
    /// The element that continues in the next packet.
    fragment: Option<Vec<u8>>,
    /// The sequence header in force, as an OBU with its size field.
    sequence: Option<(av1::SequenceHeader, Vec<u8>)>,
    params: Option<CodecParams>,
}

/// The builder of [`super::REGISTRY`]'s row.
pub(super) fn build(spec: &DepacketizerSpec) -> Option<Built> {
    (spec.media.eq_ignore_ascii_case("video") && spec.encoding.eq_ignore_ascii_case("av1"))
        .then(|| Ok(Box::new(Av1::default()) as Box<dyn FrameRtp>))
}

/// The aggregation header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Aggregation {
    /// `Z`.
    continues: bool,
    /// `Y`.
    continued: bool,
    /// `W`.
    elements: usize,
}

fn aggregation(first: u8) -> Result<Aggregation, String> {
    if first & 0x07 != 0 {
        return Err("AV1 aggregation header with reserved bits set".to_owned());
    }
    Ok(Aggregation {
        continues: first & 0x80 != 0,
        continued: first & 0x40 != 0,
        elements: usize::from((first >> 4) & 0x03),
    })
}

/// The OBU elements of a packet's payload (after its aggregation header).
fn elements(mut rest: &[u8], count: usize) -> Result<Vec<&[u8]>, String> {
    let mut out = Vec::new();
    loop {
        // With W=0 every element has a length; otherwise the last one has not.
        let last = count != 0 && out.len() + 1 == count;
        let element = if last {
            std::mem::take(&mut rest)
        } else {
            if rest.is_empty() {
                break;
            }
            let (length, used) = obu::read_leb128(rest).map_err(|e| format!("AV1 element length: {e}"))?;
            let body = rest.get(used..).unwrap_or_default();
            let length = usize::try_from(length).map_err(|_| "AV1 element length".to_owned())?;
            let (element, after) = body.split_at_checked(length).ok_or("AV1 element runs past the packet")?;
            rest = after;
            element
        };
        if element.is_empty() {
            return Err("AV1 empty OBU element".to_owned());
        }
        out.push(element);
        if out.len() > obu::MAX_OBUS {
            return Err("AV1 packet of more than 256 OBU elements".to_owned());
        }
        if last {
            break;
        }
    }
    if count != 0 && out.len() != count {
        return Err("AV1 packet with fewer elements than its header says".to_owned());
    }
    Ok(out)
}

impl Av1 {
    fn clear(&mut self) {
        self.held.clear();
        self.obus = 0;
        self.fragment = None;
    }

    /// One whole OBU element joins the unit, in the form this hands on.
    fn add(&mut self, element: &[u8]) -> Result<(), String> {
        let parsed = obu::read_obu(element, 0).map_err(|e| format!("AV1 OBU: {e}"))?;
        if parsed.raw.len() != element.len() {
            return Err("AV1 OBU element with bytes after its size".to_owned());
        }
        if matches!(parsed.kind, obu::TEMPORAL_DELIMITER | obu::PADDING | obu::TILE_LIST) {
            return Ok(());
        }
        self.obus += 1;
        if self.obus > obu::MAX_OBUS {
            return Err("AV1 unit of more than 256 OBUs".to_owned());
        }
        self.held.extend_from_slice(&parsed.sized());
        Ok(())
    }

    /// A finished unit: validated, completed with its sequence header and
    /// handed on once a key frame has begun.
    fn finish(&mut self, pts: i64, out: &mut Vec<Depacketized>) -> Result<(), String> {
        self.run.end_picture();
        if self.fragment.is_some() {
            self.clear();
            return Err("AV1 unit ends inside an OBU".to_owned());
        }
        let mut unit = std::mem::take(&mut self.held);
        self.obus = 0;
        if unit.is_empty() {
            return Ok(());
        }
        let known = self.sequence.as_ref().map(|(header, _)| *header);
        let info = av1::analyze(&unit, known.as_ref()).map_err(|e| format!("AV1 unit: {e}"))?;
        let keyframe = info.is_key_frame();
        let mut new_parameters = false;
        if let Some((header, sized)) = info.sequence {
            new_parameters = self.sequence.as_ref().map(|(_, held)| held) != Some(&sized);
            self.params = Some(av1::params(&sized).map_err(|e| format!("AV1 parameters: {e}"))?);
            self.sequence = Some((header, sized));
        } else if keyframe {
            // A key frame that leaves its sequence header to the stream's start.
            let Some((_, sized)) = &self.sequence else {
                // No decoder can start on it.
                return Ok(());
            };
            unit.splice(0..0, sized.iter().copied());
        }
        if self.run.deliver(keyframe) {
            out.push(Depacketized { pts, keyframe, data: Bytes::from(unit), new_parameters });
        }
        Ok(())
    }
}

impl FrameRtp for Av1 {
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String> {
        let (opens, discard) = match self.run.admit(&packet)? {
            Admit::Take { opens, discard } => (opens, discard),
            Admit::Skip { discard } => {
                if discard {
                    self.clear();
                }
                if packet.marker {
                    self.run.end_picture();
                }
                return Ok(());
            }
        };
        if discard {
            self.clear();
        }
        let (&first, body) = packet.payload.split_first().ok_or("empty AV1 payload")?;
        let header = aggregation(first)?;
        // A unit begins with an element that begins; one that continues
        // another (the stream was joined mid-unit) is not a unit to hand on.
        if (opens && header.continues) || header.continues != self.fragment.is_some() {
            if opens {
                self.run.lose_picture();
                if packet.marker {
                    self.run.end_picture();
                }
                return Ok(());
            }
            return Err("AV1 element continues out of order".to_owned());
        }
        let pieces = elements(body, header.elements)?;
        let count = pieces.len();
        for (index, piece) in pieces.into_iter().enumerate() {
            let mut element = if index == 0 { self.fragment.take().unwrap_or_default() } else { Vec::new() };
            element.extend_from_slice(piece);
            if header.continued && index + 1 == count {
                self.fragment = Some(element);
            } else {
                self.add(&element)?;
            }
        }
        if packet.marker {
            return self.finish(packet.elapsed, out);
        }
        Ok(())
    }

    fn params(&self) -> CodecParams {
        self.params.clone().unwrap_or(CodecParams::None)
    }

    fn pending(&self) -> usize {
        self.held.len() + self.fragment.as_ref().map_or(0, Vec::len)
    }

    fn reset(&mut self) {
        self.clear();
        self.run.reset();
    }
}

/// The codecs this file builds for.
pub(super) const CODECS: &[Codec] = &[Codec::Av1];

#[cfg(test)]
#[path = "av1_tests.rs"]
mod tests;
