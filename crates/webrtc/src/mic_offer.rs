//! The microphone in an offer: which of its lines send, and what they send.
//!
//! A browser that wants to talk to the camera adds an audio line it only
//! sends on (go2rtc's page: `addTransceiver(track, {direction: 'sendonly'})`).
//! That line is never part of what the viewer receives
//! ([`OfferedCodecs::want`](crate::OfferedCodecs::want) reads receiving lines
//! alone) and never joins its `MediaStream` ([`crate::msid`]): it is the
//! other direction. At most ONE such line is taken; every other line that only
//! sends (a second microphone, a camera's picture) is refused, whatever the
//! viewer's lines are, because this server takes no picture from a viewer and
//! one speaker has one voice.

use oxrtc_core::Codec;
use str0m::change::SdpOffer;
use str0m::format::{Codec as RtcCodec, PayloadParams};
use str0m::media::{Direction, MediaKind as RtcKind, Mid};

/// Codecs of the microphone line kept, at most (a browser lists about ten).
const MAX_MIC_CODECS: usize = 16;

/// One codec the microphone line lists and this server receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MicCodec {
    /// The codec.
    pub codec: Codec,
    /// The payload type the offer gives it.
    pub pt: u8,
    /// Its RTP clock rate.
    pub clock_rate: u32,
    /// Its channels as the offer's `rtpmap` says (Opus is `opus/48000/2`).
    pub channels: u16,
}

/// The line the microphone arrives on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicLine {
    /// The line's position in the offer.
    pub index: usize,
    /// Its media id.
    pub mid: Mid,
    /// What it lists that this server receives, in the offer's order.
    pub codecs: Vec<MicCodec>,
    /// Every media codec it lists as go2rtc names them (`OPUS`, `G722`), at
    /// most [`MAX_MIC_CODECS`]: what a refusal says the page sends.
    pub named: Vec<String>,
}

/// What an offer's sending lines are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MicOffer {
    /// The microphone: the first audio line that only sends.
    pub line: Option<MicLine>,
    /// The first audio line that sends and receives, which carries the
    /// microphone when no line only sends (a page that used `addTrack`).
    pub shared: Option<MicLine>,
    /// Lines that only send and are not the microphone, by position: further
    /// audio lines, and picture lines (a camera). Refused.
    pub refused: Vec<usize>,
}

impl MicOffer {
    /// Reads the sending lines of a parsed offer.
    pub(crate) fn read(offer: &SdpOffer) -> Self {
        let mut found = Self::default();
        for (index, line) in offer.media_lines.iter().enumerate() {
            if line.disabled {
                continue;
            }
            let is_audio = line.typ == RtcKind::Audio.into();
            if !is_audio && line.typ != RtcKind::Video.into() {
                continue;
            }
            match line.direction() {
                Direction::SendOnly if !is_audio || found.line.is_some() => found.refused.push(index),
                Direction::SendOnly => found.line = Some(scan(index, line.mid(), line.rtp_params())),
                Direction::SendRecv if is_audio && found.shared.is_none() => {
                    found.shared = Some(scan(index, line.mid(), line.rtp_params()))
                }
                _ => {}
            }
        }
        found
    }

    /// The line the microphone arrives on, and whether it is the viewer's own
    /// (a line that sends and receives): a line that only sends is preferred.
    pub fn microphone(&self) -> Option<(&MicLine, bool)> {
        self.line.as_ref().map(|line| (line, false)).or_else(|| self.shared.as_ref().map(|line| (line, true)))
    }

    /// Whether the offer sends anything this server must answer specially.
    pub fn is_empty(&self) -> bool {
        self.microphone().is_none() && self.refused.is_empty()
    }
}

fn scan(index: usize, mid: Mid, params: Vec<PayloadParams>) -> MicLine {
    let mut codecs = Vec::new();
    let mut named = Vec::new();
    for params in params {
        let spec = params.spec();
        let codec = match spec.codec {
            RtcCodec::Opus => Some(Codec::Opus),
            RtcCodec::PCMA if spec.clock_rate.get() == 8000 => Some(Codec::Pcma),
            RtcCodec::PCMU if spec.clock_rate.get() == 8000 => Some(Codec::Pcmu),
            _ => None,
        };
        if let Some(name) = crate::offer::media_codec_name(spec.codec)
            && named.len() < MAX_MIC_CODECS
            && !named.contains(&name)
        {
            named.push(name);
        }
        let Some(codec) = codec else { continue };
        if codecs.len() < MAX_MIC_CODECS && !codecs.iter().any(|c: &MicCodec| c.codec == codec) {
            codecs.push(MicCodec {
                codec,
                pt: *params.pt(),
                clock_rate: spec.clock_rate.get(),
                channels: spec.channels.map_or(1, u16::from),
            });
        }
    }
    MicLine { index, mid, codecs, named }
}

#[cfg(test)]
#[path = "mic_offer_tests.rs"]
pub(crate) mod tests;
