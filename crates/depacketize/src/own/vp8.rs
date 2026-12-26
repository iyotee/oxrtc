//! VP8 over RTP (RFC 7741) to frames (F30 WEB3).
//!
//! The payload descriptor is `X R N S R PID`, then, with `X`, one byte of
//! `I L T K` flags, a PictureID of 7 or 15 bits (`I`), a `TL0PICIDX` byte
//! (`L`) and a `TID Y KEYIDX` byte (`T` or `K`). A frame is the payloads of the
//! packets up to the marker bit; its first packet has `S=1` and `PID=0`. Nothing
//! of the descriptor decides whether a frame is a key frame: the frame tag does
//! (its first bit is 0), read by [`oxrtc_codec::vp8`], which also refuses a frame
//! whose first partition runs past its end and gives the picture size.

use bytes::Bytes;
use oxrtc_codec::vp8;
use oxrtc_core::{Codec, CodecParams};

use super::run::{Admit, Run};
use super::{Built, FrameRtp, RtpIn};
use crate::{Depacketized, DepacketizerSpec};

/// The depacketizer of one VP8 track.
#[derive(Default)]
pub(super) struct Vp8 {
    run: Run,
    held: Vec<u8>,
    params: Option<CodecParams>,
}

/// The builder of [`super::REGISTRY`]'s row.
pub(super) fn build(spec: &DepacketizerSpec) -> Option<Built> {
    (spec.media.eq_ignore_ascii_case("video") && spec.encoding.eq_ignore_ascii_case("vp8"))
        .then(|| Ok(Box::new(Vp8::default()) as Box<dyn FrameRtp>))
}

/// What the payload descriptor says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Descriptor {
    /// `S`: the first byte of a partition.
    pub start: bool,
    /// `PID`: the partition index.
    pub partition: u8,
    /// Bytes the descriptor takes.
    pub len: usize,
}

/// Reads the payload descriptor at the start of `payload`.
pub(super) fn descriptor(payload: &[u8]) -> Result<Descriptor, String> {
    let &first = payload.first().ok_or("empty VP8 payload")?;
    let mut len = 1usize;
    if first & 0x80 != 0 {
        let &flags = payload.get(1).ok_or("VP8 descriptor cut short")?;
        len = 2;
        if flags & 0x80 != 0 {
            // PictureID: 7 bits, or 15 when its first bit is set.
            let &id = payload.get(len).ok_or("VP8 descriptor cut short")?;
            len += if id & 0x80 != 0 { 2 } else { 1 };
        }
        if flags & 0x40 != 0 {
            len += 1;
        }
        if flags & 0x30 != 0 {
            len += 1;
        }
    }
    if len >= payload.len() {
        return Err("VP8 packet with no payload".to_owned());
    }
    Ok(Descriptor { start: first & 0x10 != 0, partition: first & 0x07, len })
}

impl Vp8 {
    /// A finished frame: validated, and handed on once a key frame has begun.
    fn finish(&mut self, pts: i64, out: &mut Vec<Depacketized>) -> Result<(), String> {
        self.run.end_picture();
        let data = std::mem::take(&mut self.held);
        let frame = vp8::parse_frame(&data).map_err(|e| format!("VP8 frame: {e}"))?;
        let mut new_parameters = false;
        if let Some(key) = frame.key {
            let fresh = key.params().map_err(|e| format!("VP8 parameters: {e}"))?;
            new_parameters = self.params.as_ref() != Some(&fresh);
            self.params = Some(fresh);
        }
        if self.run.deliver(frame.key.is_some()) {
            out.push(Depacketized { pts, keyframe: frame.key.is_some(), data: Bytes::from(data), new_parameters });
        }
        Ok(())
    }
}

impl FrameRtp for Vp8 {
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String> {
        let (opens, discard) = match self.run.admit(&packet)? {
            Admit::Take { opens, discard } => (opens, discard),
            Admit::Skip { discard } => {
                if discard {
                    self.held.clear();
                }
                if packet.marker {
                    self.run.end_picture();
                }
                return Ok(());
            }
        };
        if discard {
            self.held.clear();
        }
        let described = descriptor(packet.payload)?;
        // A picture begins with partition 0; one that does not (the stream was
        // joined mid-picture, or the first packet was lost without a gap showing)
        // is not a picture to hand on.
        let begins = described.start && described.partition == 0;
        if opens != begins {
            if opens {
                self.run.lose_picture();
            } else {
                // A second beginning inside one timestamp: the frame is broken.
                return Err("VP8 frame begins twice".to_owned());
            }
            if packet.marker {
                self.run.end_picture();
            }
            return Ok(());
        }
        self.held.extend_from_slice(packet.payload.get(described.len..).unwrap_or_default());
        if packet.marker {
            return self.finish(packet.elapsed, out);
        }
        Ok(())
    }

    fn params(&self) -> CodecParams {
        self.params.clone().unwrap_or(CodecParams::None)
    }

    fn pending(&self) -> usize {
        self.held.len()
    }

    fn reset(&mut self) {
        self.held.clear();
        self.run.reset();
    }
}

/// The codecs this file builds for.
pub(super) const CODECS: &[Codec] = &[Codec::Vp8];

#[cfg(test)]
#[path = "vp8_tests.rs"]
mod tests;
