//! VP9 over RTP (RFC 9628) to pictures (F30 WEB3).
//!
//! The payload descriptor is `I P L F B E V Z`, then the PictureID of 7 or 15
//! bits (`I`), the layer indices `TID U SID D` (`L`) with, in the non-flexible
//! mode, `TL0PICIDX`, the reference differences of the flexible mode (`F` and
//! `P`, at most three) and the scalability structure (`V`: spatial layers with
//! their sizes, and the picture groups, at most 255).
//!
//! `B` and `E` mark the first and the last packet of a layer frame, the marker
//! bit the last packet of the picture. The unit handed on is the whole picture:
//! one layer frame as it came, or, for spatial layers, the layer frames in one
//! superframe with its index. Whether it is a key frame is the frame header's
//! word (read by [`oxrtc_codec::vp9`]), not the descriptor's `P` bit: FFmpeg's
//! payloader never sets that bit.

use bytes::Bytes;
use oxrtc_codec::vp9::{Tracker, superframe};
use oxrtc_core::{Codec, CodecParams};

use super::run::{Admit, Run};
use super::{Built, FrameRtp, RtpIn};
use crate::{Depacketized, DepacketizerSpec};

/// Most layer frames in one picture (what a superframe holds).
const MAX_LAYER_FRAMES: usize = superframe::MAX_FRAMES;

/// Most reference differences of the flexible mode a descriptor lists.
const MAX_P_DIFF: usize = 3;

/// The depacketizer of one VP9 track.
#[derive(Default)]
pub(super) struct Vp9 {
    run: Run,
    held: Vec<u8>,
    /// Where each layer frame of `held` ends.
    ends: Vec<usize>,
    /// A layer frame is open: its `B` came and its `E` did not.
    open: bool,
    tracker: Tracker,
    params: Option<CodecParams>,
}

/// The builder of [`super::REGISTRY`]'s row.
pub(super) fn build(spec: &DepacketizerSpec) -> Option<Built> {
    (spec.media.eq_ignore_ascii_case("video") && spec.encoding.eq_ignore_ascii_case("vp9"))
        .then(|| Ok(Box::new(Vp9::default()) as Box<dyn FrameRtp>))
}

/// What the payload descriptor says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Descriptor {
    /// `B`: the first packet of a layer frame.
    pub begin: bool,
    /// `E`: the last packet of a layer frame.
    pub end: bool,
    /// Bytes the descriptor takes.
    pub len: usize,
}

/// A cursor over the descriptor's bytes.
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        let byte = *self.data.get(self.at).ok_or("VP9 descriptor cut short")?;
        self.at += 1;
        Ok(byte)
    }

    fn skip(&mut self, count: usize) -> Result<(), String> {
        let end = self.at.checked_add(count).filter(|&end| end <= self.data.len());
        self.at = end.ok_or("VP9 descriptor cut short")?;
        Ok(())
    }
}

/// Reads the payload descriptor at the start of `payload`.
pub(super) fn descriptor(payload: &[u8]) -> Result<Descriptor, String> {
    let mut at = Cursor { data: payload, at: 0 };
    let first = at.byte()?;
    let (picture_id, layers, predicted, flexible) =
        (first & 0x80 != 0, first & 0x20 != 0, first & 0x40 != 0, first & 0x10 != 0);
    if picture_id && at.byte()? & 0x80 != 0 {
        at.skip(1)?;
    }
    if layers {
        at.skip(1)?;
        if !flexible {
            at.skip(1)?;
        }
    }
    if flexible && predicted {
        for count in 1.. {
            let diff = at.byte()?;
            if diff & 0x01 == 0 {
                break;
            }
            if count == MAX_P_DIFF {
                return Err("VP9 descriptor lists more than three reference differences".to_owned());
            }
        }
    }
    if first & 0x02 != 0 {
        structure(&mut at)?;
    }
    if at.at >= payload.len() {
        return Err("VP9 packet with no payload".to_owned());
    }
    Ok(Descriptor { begin: first & 0x08 != 0, end: first & 0x04 != 0, len: at.at })
}

/// The scalability structure: `N_S Y G`, the sizes of the spatial layers, the
/// picture groups.
fn structure(at: &mut Cursor<'_>) -> Result<(), String> {
    let head = at.byte()?;
    if head & 0x10 != 0 {
        at.skip((usize::from(head >> 5) + 1) * 4)?;
    }
    if head & 0x08 != 0 {
        for _ in 0..at.byte()? {
            let group = at.byte()?;
            at.skip(usize::from((group >> 2) & 0x03))?;
        }
    }
    Ok(())
}

impl Vp9 {
    fn clear(&mut self) {
        self.held.clear();
        self.ends.clear();
        self.open = false;
    }

    /// The picture as one unit: its only layer frame, or the layer frames in a
    /// superframe.
    fn unit(&mut self) -> Result<Vec<u8>, String> {
        if self.ends.len() <= 1 {
            // The one layer frame is the unit as it is: no copy of a key frame's bytes.
            return Ok(std::mem::take(&mut self.held));
        }
        let mut frames: Vec<&[u8]> = Vec::with_capacity(self.ends.len());
        let mut start = 0usize;
        for &end in &self.ends {
            let layer = self.held.get(start..end).ok_or("VP9 layer frame bounds")?;
            // A layer frame that is itself a superframe (a hidden frame with
            // its shown one) gives its frames to the one index, not an index
            // inside a frame.
            frames.extend(superframe::split(layer).map_err(|e| format!("VP9 layer frame: {e}"))?.frames);
            start = end;
        }
        superframe::build(&frames).map_err(|e| format!("VP9 superframe: {e}"))
    }

    /// A finished picture: validated, and handed on once a key frame has begun.
    fn finish(&mut self, pts: i64, out: &mut Vec<Depacketized>) -> Result<(), String> {
        self.run.end_picture();
        if self.open {
            self.clear();
            return Err("VP9 picture ends inside a layer frame".to_owned());
        }
        let unit = self.unit();
        self.clear();
        let data = unit?;
        let packet = self.tracker.push_packet(&data).map_err(|e| format!("VP9 picture: {e}"))?;
        let keyframe = packet.is_key_frame();
        let mut new_parameters = false;
        if let Some(config) = packet.config().filter(|_| keyframe) {
            let fresh = config.params().map_err(|e| format!("VP9 parameters: {e}"))?;
            new_parameters = self.params.as_ref() != Some(&fresh);
            self.params = Some(fresh);
        }
        if self.run.deliver(keyframe) {
            out.push(Depacketized { pts, keyframe, data: Bytes::from(data), new_parameters });
        }
        Ok(())
    }
}

impl FrameRtp for Vp9 {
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
        let described = descriptor(packet.payload)?;
        // A picture begins with a layer frame that begins. One that does not
        // (the stream was joined mid-picture) is not a picture to hand on.
        if opens && !described.begin {
            self.run.lose_picture();
            if packet.marker {
                self.run.end_picture();
            }
            return Ok(());
        }
        // Inside a layer frame the next packet continues it; between two, the
        // next one begins another.
        if described.begin == self.open {
            return Err("VP9 layer frame begins or ends out of order".to_owned());
        }
        if described.begin && self.ends.len() == MAX_LAYER_FRAMES {
            return Err("VP9 picture of more than eight layer frames".to_owned());
        }
        self.held.extend_from_slice(packet.payload.get(described.len..).unwrap_or_default());
        self.open = !described.end;
        if described.end {
            self.ends.push(self.held.len());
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
        self.held.len()
    }

    fn reset(&mut self) {
        self.clear();
        self.run.reset();
    }
}

/// The codecs this file builds for.
pub(super) const CODECS: &[Codec] = &[Codec::Vp9];

#[cfg(test)]
#[path = "vp9_tests.rs"]
mod tests;
