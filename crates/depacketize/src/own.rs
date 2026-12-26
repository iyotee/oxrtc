//! The depacketizers oxrtc writes itself, for the encodings retina has none
//! for (F30 CDC2): one file per codec family, one line in [`REGISTRY`].
//!
//! [`crate::TrackDepacketizer::new`] keeps retina's depacketizer for what retina
//! has (H.264, H.265, JPEG, MPEG-4 generic, G.726, G.722, G.711, L16, Opus...)
//! and asks [`for_spec`] for the rest. An implementation of [`FrameRtp`] is fed
//! the packets of one track, in arrival order, with what the shared front of
//! `push` already worked out (the extended timestamp and the packets lost
//! before this one); it answers frames, the codec parameters it knows, and how
//! many bytes of an unfinished frame it holds, so that the same `max_frame` cap
//! and the same loss accounting as retina's path apply to every one of them.

use oxrtc_core::{Codec, CodecParams};

use crate::{Depacketized, DepacketizerSpec};

mod ac3;
mod av1;
mod clock;
mod fmtp;
mod latm;
mod mpa;
mod mpeg12v;
mod mpeg4v;
mod picture;
mod run;
#[cfg(test)]
mod testing;
mod vp8;
mod vp9;

/// One RTP packet, as the shared front of `TrackDepacketizer::push` hands it on.
#[derive(Debug, Clone, Copy)]
pub struct RtpIn<'a> {
    /// The payload (the RTP header and padding already removed).
    pub payload: &'a [u8],
    /// The timestamp since the first packet of the track, in clock units, with
    /// wrap-arounds followed (what [`Depacketized::pts`] is made of).
    pub elapsed: i64,
    /// The sequence number.
    pub sequence_number: u16,
    /// The marker bit.
    pub marker: bool,
    /// Packets lost since the previous one (zero in order, bounded).
    pub loss: u16,
}

/// What turns the packets of one track into frames.
pub trait FrameRtp: Send {
    /// Feeds one packet; completed frames are appended to `out`. An error
    /// drops the frame in progress (the caller then calls [`FrameRtp::reset`]).
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String>;

    /// The codec configuration known so far.
    fn params(&self) -> CodecParams;

    /// Bytes held for a frame in progress: the cap of `max_frame` is judged on
    /// it after every packet.
    fn pending(&self) -> usize;

    /// Forgets the frame in progress (after an error, or a run of losses too
    /// long to account for).
    fn reset(&mut self);
}

/// What an implementation answers: the depacketizer, or why the announced
/// parameters are refused.
pub type Built = Result<Box<dyn FrameRtp>, String>;

/// One row of the registry: the codecs a family builds for and its builder.
/// The builder answers `None` for a spec that is not its family's.
pub struct Entry {
    /// The core codecs the family depacketizes.
    pub codecs: &'static [Codec],
    /// Builds the depacketizer for a spec of the family.
    pub build: fn(&DepacketizerSpec) -> Option<Built>,
}

/// Every own depacketizer. A lane that writes one adds a file and a line here.
///
/// MPG3 (RFC 3016, 2250, 4184, 4598): MPEG-4 Visual, MPEG-1/2 video, MPEG audio,
/// AC-3 and E-AC-3, and AAC in LATM (which leaves as [`Codec::Aac`]).
pub const REGISTRY: &[Entry] = &[
    Entry { codecs: vp8::CODECS, build: vp8::build },
    Entry { codecs: vp9::CODECS, build: vp9::build },
    Entry { codecs: av1::CODECS, build: av1::build },
    mpeg4v::ENTRY,
    mpeg12v::ENTRY,
    mpa::ENTRY,
    ac3::ENTRY,
    latm::ENTRY,
];

/// The own depacketizer for `spec` among `registry`, if one claims it.
pub fn for_spec_in(registry: &[Entry], spec: &DepacketizerSpec) -> Option<Built> {
    registry.iter().find_map(|entry| (entry.build)(spec))
}

/// The own depacketizer for `spec`, if [`REGISTRY`] has one.
pub fn for_spec(spec: &DepacketizerSpec) -> Option<Built> {
    for_spec_in(REGISTRY, spec)
}
