//! MPEG-4 Visual in RTP (MP4V-ES, RFC 3016 section 3): the payload is a slice
//! of the elementary stream, a VOP spans the packets up to the marker, and the
//! configuration (VOS to VOL) is in the `fmtp` `config=` and sometimes in band.
//!
//! The frame out is the VOP as the bytes came. An intra VOP that carries no
//! Video Object Layer of its own gets the configuration put in front of it:
//! everything that reads the frames afterwards (an MP4 sample, an MPEG-TS
//! packet, an RTSP reader joining late) needs the layer ahead of every random
//! access point, and MediaMTX's format updater does the same.

use bytes::Bytes;
use oxrtc_codec::mpeg4v::{self, Config};
use oxrtc_core::{Codec, CodecParams};

use super::fmtp;
use super::picture::{Assembler, Gate, Unit, starts_with_start_code};
use super::{Built, Entry, FrameRtp, RtpIn};
use crate::{Depacketized, DepacketizerSpec};

/// The registry row.
pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::Mpeg4Video], build };

fn build(spec: &DepacketizerSpec) -> Option<Built> {
    if spec.encoding != "mp4v-es" {
        return None;
    }
    let config = spec
        .fmtp
        .as_deref()
        .and_then(|f| fmtp::param(f, "config"))
        .and_then(fmtp::hex)
        .and_then(|bytes| mpeg4v::parse_config(&bytes));
    Some(Ok(Box::new(Mpeg4Es { config, ..Mpeg4Es::default() })))
}

#[derive(Default)]
struct Mpeg4Es {
    assembler: Assembler,
    gate: Gate,
    config: Option<Config>,
    /// The configuration changed and no frame has said so yet.
    announce: bool,
}

/// What the first VOP of `data` is: its coding type (0 intra) and whether a
/// Video Object Layer came before it.
fn first_vop(data: &[u8]) -> (Option<u8>, bool) {
    let mut layer = false;
    for (at, window) in data.windows(4).enumerate() {
        if window.starts_with(&[0, 0, 1]) {
            match window.last() {
                Some(0x20..=0x2F) => layer = true,
                Some(&mpeg4v::VOP) => return (data.get(at + 4).map(|b| b >> 6), layer),
                _ => {}
            }
        }
    }
    (None, layer)
}

impl Mpeg4Es {
    fn emit(&mut self, unit: Unit, out: &mut Vec<Depacketized>) {
        if let Some(found) = mpeg4v::parse_config(&unit.bytes)
            && self.config.as_ref().map(|c| &c.bytes) != Some(&found.bytes)
        {
            self.config = Some(found);
            self.announce = true;
        }
        let (kind, layer) = first_vop(&unit.bytes);
        // Decoding starts at an intra VOP once a layer is known: from the SDP, or parsed from the stream.
        let key = kind == Some(0) && self.config.is_some();
        if !self.gate.admit(unit.after_loss, key) {
            return;
        }
        let data = match (&self.config, key && !layer) {
            (Some(config), true) => {
                let mut joined = Vec::with_capacity(config.bytes.len() + unit.bytes.len());
                joined.extend_from_slice(&config.bytes);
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

impl FrameRtp for Mpeg4Es {
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String> {
        let mut units = Vec::new();
        self.assembler.push(&packet, packet.payload, starts_with_start_code(packet.payload), &mut units);
        for unit in units {
            self.emit(unit, out);
        }
        Ok(())
    }

    fn params(&self) -> CodecParams {
        self.config.as_ref().and_then(|c| c.params().ok()).unwrap_or_default()
    }

    fn pending(&self) -> usize {
        self.assembler.pending()
    }

    fn reset(&mut self) {
        self.assembler.reset();
        self.gate.reset();
    }
}
