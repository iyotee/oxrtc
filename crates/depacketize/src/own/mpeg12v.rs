//! MPEG-1 and MPEG-2 video in RTP (MPV, RFC 2250 section 3.4): a 4-byte
//! video-specific header (8 with the MPEG-2 extension), then a slice of the
//! elementary stream. The packets of a timestamp, up to the marker, are one
//! picture, which begins at the packet whose payload starts with a sequence,
//! group or picture start code.
//!
//! Decoding can start at an intra picture that has a sequence header ahead of
//! it. The header is learned from the stream; an intra picture that comes
//! without one gets the last one put in front of it, and one that comes before
//! any has been seen does not start the stream.

use bytes::Bytes;
use oxrtc_codec::mpeg12v::{self, PictureType, Sequence};
use oxrtc_core::{Codec, CodecParams};

use super::picture::{Assembler, Gate, Unit};
use super::{Built, Entry, FrameRtp, RtpIn};
use crate::{Depacketized, DepacketizerSpec};

/// The registry row.
pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::Mpeg12Video], build };

fn build(spec: &DepacketizerSpec) -> Option<Built> {
    (spec.encoding == "mpv").then(|| Ok(Box::new(Mpeg12Es::default()) as Box<dyn FrameRtp>))
}

/// RFC 2250 section 3.4: the header is 4 bytes, and 4 more follow when `T` is set.
fn header_len(payload: &[u8]) -> Option<usize> {
    let first = *payload.first()?;
    let len = if first & 0x04 != 0 { 8 } else { 4 };
    (payload.len() >= len).then_some(len)
}

/// Whether `data` begins where a picture can: a sequence, group or picture start code.
fn starts_picture(data: &[u8]) -> bool {
    data.starts_with(&[0, 0, 1]) && matches!(data.get(3), Some(&(mpeg12v::SEQUENCE | mpeg12v::GOP | mpeg12v::PICTURE)))
}

#[derive(Default)]
struct Mpeg12Es {
    assembler: Assembler,
    gate: Gate,
    sequence: Option<Sequence>,
    announce: bool,
    /// The `P` field of the first packet of the picture in progress.
    header_type: Option<PictureType>,
}

/// The `P` field of the header's third byte.
fn header_picture_type(payload: &[u8]) -> Option<PictureType> {
    match payload.get(2)? & 7 {
        1 => Some(PictureType::I),
        2 => Some(PictureType::P),
        3 => Some(PictureType::B),
        4 => Some(PictureType::D),
        _ => None,
    }
}

impl Mpeg12Es {
    fn emit(&mut self, unit: Unit, header_type: Option<PictureType>, out: &mut Vec<Depacketized>) {
        let found = mpeg12v::parse_sequence(&unit.bytes);
        let in_band = found.is_some();
        if let Some(found) = found
            && self.sequence.as_ref().map(|s| &s.bytes) != Some(&found.bytes)
        {
            self.sequence = Some(found);
            self.announce = true;
        }
        let kind = mpeg12v::scan_pictures(&unit.bytes).first().map(|p| p.kind).or(header_type);
        let key = kind == Some(PictureType::I) && self.sequence.is_some();
        if !self.gate.admit(unit.after_loss, key) {
            return;
        }
        let data = match (&self.sequence, key && !in_band) {
            (Some(sequence), true) => {
                let mut joined = Vec::with_capacity(sequence.bytes.len() + unit.bytes.len());
                joined.extend_from_slice(&sequence.bytes);
                joined.extend_from_slice(&unit.bytes);
                Bytes::from(joined)
            }
            _ => Bytes::from(unit.bytes),
        };
        out.push(Depacketized {
            pts: unit.pts,
            keyframe: key,
            data,
            new_parameters: std::mem::take(&mut self.announce),
        });
    }
}

impl FrameRtp for Mpeg12Es {
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String> {
        let len = header_len(packet.payload).ok_or("MPV payload shorter than its header")?;
        let data = packet.payload.get(len..).unwrap_or_default();
        if self.assembler.pending() == 0 {
            self.header_type = header_picture_type(packet.payload);
        }
        let header_type = self.header_type;
        let mut units = Vec::new();
        self.assembler.push(&packet, data, starts_picture(data), &mut units);
        for unit in units {
            self.emit(unit, header_type, out);
        }
        Ok(())
    }

    fn params(&self) -> CodecParams {
        self.sequence.as_ref().and_then(|s| s.params().ok()).unwrap_or_default()
    }

    fn pending(&self) -> usize {
        self.assembler.pending()
    }

    fn reset(&mut self) {
        self.assembler.reset();
        self.gate.reset();
    }
}
