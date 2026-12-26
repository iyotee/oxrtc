//! AAC in LATM (MP4A-LATM, RFC 3016 section 6): each RTP payload, or the
//! payloads of one timestamp up to the marker, are an `AudioMuxElement`. The
//! configuration is in the `fmtp` `config=` (`cpresent=0`) or in the element
//! (`cpresent=1`, which is also the default when the line says nothing).
//!
//! What comes out is what every other AAC source gives the core
//! ([`Codec::Aac`]): raw access units, with the `AudioSpecificConfig` as the
//! track's parameters. An element holds `numSubFrames + 1` access units, dated
//! one frame of the layer's own length apart.

use bytes::Bytes;
use oxrtc_codec::latm::{self, StreamMuxConfig};
use oxrtc_core::{Codec, CodecParams};

use super::clock::SampleClock;
use super::fmtp;
use super::picture::{Assembler, Unit};
use super::{Built, Entry, FrameRtp, RtpIn};
use crate::{Depacketized, DepacketizerSpec};

/// The registry row.
pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::Aac], build };

fn build(spec: &DepacketizerSpec) -> Option<Built> {
    if spec.encoding != "mp4a-latm" {
        return None;
    }
    let fmtp = spec.fmtp.as_deref().unwrap_or_default();
    let config =
        fmtp::param(fmtp, "config").and_then(fmtp::hex).and_then(|bytes| latm::parse_stream_mux_config(&bytes).ok());
    let config_present = fmtp::param(fmtp, "cpresent") != Some("0");
    if !config_present && config.is_none() {
        return Some(Err("MP4A-LATM with cpresent=0 and no usable config= in its fmtp".to_owned()));
    }
    Some(Ok(Box::new(LatmEs {
        config,
        config_present,
        clock_rate: spec.clock_rate.get(),
        assembler: Assembler::default(),
        clock: SampleClock::default(),
        announce: false,
    })))
}

struct LatmEs {
    config: Option<StreamMuxConfig>,
    config_present: bool,
    clock_rate: u32,
    assembler: Assembler,
    clock: SampleClock,
    announce: bool,
}

impl LatmEs {
    fn element(&mut self, unit: Unit, out: &mut Vec<Depacketized>) -> Result<(), String> {
        if unit.after_loss {
            self.clock.reset();
        }
        let element = latm::parse_audio_mux_element(&unit.bytes, self.config.as_ref(), self.config_present)
            .map_err(|e| format!("LATM element: {e}"))?;
        if let Some(carried) = element.config
            && self.config.as_ref().map(|c| &c.asc) != Some(&carried.asc)
        {
            self.config = Some(carried);
            self.announce = true;
        }
        let Some(config) = &self.config else { return Ok(()) };
        let (samples, rate) = (config.audio.frame_length, config.audio.core_rate);
        for (n, frame) in element.frames.into_iter().enumerate() {
            let pts = self.clock.stamp((n == 0).then_some(unit.pts), samples, rate, self.clock_rate);
            out.push(Depacketized {
                pts,
                keyframe: true,
                data: frame,
                new_parameters: std::mem::take(&mut self.announce),
            });
        }
        Ok(())
    }
}

impl FrameRtp for LatmEs {
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String> {
        let mut units = Vec::new();
        self.assembler.push(&packet, packet.payload, true, &mut units);
        let mut result = Ok(());
        for unit in units {
            if let Err(error) = self.element(unit, out) {
                result = Err(error);
            }
        }
        result
    }

    fn params(&self) -> CodecParams {
        self.config.as_ref().map_or(CodecParams::None, |c| CodecParams::Aac { config: Bytes::copy_from_slice(&c.asc) })
    }

    fn pending(&self) -> usize {
        self.assembler.pending()
    }

    fn reset(&mut self) {
        self.assembler.reset();
        self.clock.reset();
    }
}
