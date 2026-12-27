//! Reading a publisher's offer: which of its lines send, and what each sends
//! that this server receives. The SDP itself is str0m's parser's; this reads
//! what that parser made, under bounds.
//!
//! A publisher's offer is hostile input (THREAT_MODEL.md, "a publisher's
//! offer"): its size is capped before it is parsed ([`MAX_PUBLISH_OFFER_BYTES`],
//! MediaMTX's `maxInboundSDPSize`), its media lines are counted before str0m
//! sees them ([`MAX_PUBLISH_LINES`]), and the codecs kept per line and named in
//! a refusal are bounded.

use oxrtc_core::{Codec, MediaKind};
use str0m::change::SdpOffer;
use str0m::media::{Direction, MediaKind as RtcKind, Mid};

use crate::client::codecs::ACCEPTED;
use crate::offer::{MAX_NAMED, media_codec_name};

/// The longest offer taken: MediaMTX's `maxInboundSDPSize` (128 KiB), twice
/// what a viewer's offer may be: a camera's lists every payload type it has.
pub const MAX_PUBLISH_OFFER_BYTES: usize = 128 * 1024;

/// Media lines an offer may have; the lines past it are refused before the
/// SDP is parsed (go2rtc and MediaMTX take one picture and one sound).
pub(crate) const MAX_PUBLISH_LINES: usize = 8;

/// Codecs of one line kept, at most (a browser lists about fifteen).
const MAX_LINE_CODECS: usize = 24;

/// One line of the offer that sends something this server receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublisherLine {
    /// Its media id.
    pub(crate) mid: Mid,
    /// Picture or sound.
    pub(crate) kind: MediaKind,
    /// What it lists that this server receives, in this server's order.
    pub(crate) codecs: Vec<Codec>,
}

/// What a publisher's offer says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PublisherOffer {
    /// The lines that send and carry a codec this server receives.
    pub(crate) lines: Vec<PublisherLine>,
    /// Positions of the lines the answer refuses: those that only receive,
    /// are inactive, or send nothing this server receives.
    pub(crate) refused: Vec<usize>,
    /// Every media codec the sending lines list, as go2rtc names them
    /// (`video:VP8`), at most [`MAX_NAMED`]: what a refusal says was offered.
    pub(crate) named: Vec<String>,
}

impl PublisherOffer {
    /// Whether any line carries a track.
    pub(crate) fn usable(&self) -> bool {
        !self.lines.is_empty()
    }

    /// The video lines' media ids.
    pub(crate) fn videos(&self) -> Vec<Mid> {
        self.lines.iter().filter(|l| l.kind == MediaKind::Video).map(|l| l.mid).collect()
    }

    /// The refusal's sentence: what the offer sends and what is received.
    pub(crate) fn mismatch(&self) -> String {
        let received: Vec<String> = ACCEPTED.iter().map(|c| c.as_str().to_owned()).collect();
        if self.named.is_empty() {
            return format!("no line of the offer sends; this server receives {}", received.join(", "));
        }
        format!("codecs not matched: {} => {}", self.named.join(", "), received.join(", "))
    }
}

/// The number of `m=` lines of an SDP, counted before it is parsed.
pub(crate) fn media_lines(sdp: &str) -> usize {
    sdp.lines().filter(|line| line.starts_with("m=")).count()
}

/// Reads the sending lines of a parsed offer.
pub(crate) fn read(offer: &SdpOffer) -> PublisherOffer {
    let mut found = PublisherOffer::default();
    for (index, line) in offer.media_lines.iter().enumerate() {
        if line.disabled {
            continue;
        }
        let kind = if line.typ == RtcKind::Video.into() {
            MediaKind::Video
        } else if line.typ == RtcKind::Audio.into() {
            MediaKind::Audio
        } else {
            found.refused.push(index);
            continue;
        };
        if !matches!(line.direction(), Direction::SendOnly | Direction::SendRecv) {
            found.refused.push(index);
            continue;
        }
        let word = if kind == MediaKind::Video { "video" } else { "audio" };
        let mut codecs: Vec<Codec> = Vec::new();
        for params in line.rtp_params() {
            let spec = params.spec();
            if let Some(name) = media_codec_name(spec.codec) {
                let name = format!("{word}:{name}");
                if found.named.len() < MAX_NAMED && !found.named.contains(&name) {
                    found.named.push(name);
                }
            }
            let Some(codec) = crate::codecs::from_rtc(spec.codec, spec.clock_rate.get()) else { continue };
            if codec.kind() == kind
                && ACCEPTED.contains(&codec)
                && !codecs.contains(&codec)
                && codecs.len() < MAX_LINE_CODECS
            {
                codecs.push(codec);
            }
        }
        codecs.sort_by_key(|codec| ACCEPTED.iter().position(|c| c == codec));
        if codecs.is_empty() {
            found.refused.push(index);
        } else {
            found.lines.push(PublisherLine { mid: line.mid(), kind, codecs });
        }
    }
    found
}

#[cfg(test)]
#[path = "offer_tests.rs"]
mod tests;
