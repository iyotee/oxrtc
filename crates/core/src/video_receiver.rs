//! What one reader decodes of the pictures a camera may send: the profile
//! rules the fallback to H.264 ([`crate::video_fallback`]) holds a track to,
//! beyond the codec itself (which the reader's wish already names).
//!
//! H.265 keeps its profile, tier and level rule ([`crate::h265_receiver`]).
//! VP9 and AV1 compare the profile alone: a level or tier is no ceiling,
//! because Chromium writes `level-idx=5` (level 3.1) for AV1 in every offer
//! and decodes 4K all the same (D41 as amended did the same for H.265's
//! absent level), and neither go2rtc 1.9.15 nor MediaMTX 1.21.3 checks any
//! level before sending. Every other codec is taken on the codec alone.

use crate::h265_receiver::{HevcReceiver, refused as hevc_refused};
use crate::media::{Codec, CodecParams, MediaKind, TrackInfo};

/// Most profiles one reader's VP9 or AV1 list holds (the standards have 4
/// and 3).
pub const MAX_PROFILES: usize = 8;

/// The video profiles one reader decodes. A list that is empty says nothing:
/// every profile of that codec is taken (H.265's is the exception, since a
/// reader that lists H.265 lists the profiles with it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoReceivers {
    /// The H.265 receivers.
    pub h265: Vec<HevcReceiver>,
    /// The VP9 `profile-id`s.
    pub vp9: Vec<u8>,
    /// The AV1 `seq_profile`s.
    pub av1: Vec<u8>,
}

impl VideoReceivers {
    /// Those of a reader that lists H.265 alone.
    #[must_use]
    pub fn hevc(h265: Vec<HevcReceiver>) -> Self {
        Self { h265, ..Self::default() }
    }

    /// One more VP9 profile (a repeat or one past [`MAX_PROFILES`] is left).
    pub fn add_vp9(&mut self, profile: u8) {
        add(&mut self.vp9, profile);
    }

    /// One more AV1 profile.
    pub fn add_av1(&mut self, profile: u8) {
        add(&mut self.av1, profile);
    }

    /// Reads one entry of an MSE codec list: `vp09.PP.LL.DD...` and
    /// `av01.P.LLT.DD...` name a profile; any other entry, a malformed one and
    /// `vp9` alone say nothing.
    pub fn add_codec_string(&mut self, name: &str) {
        let mut parts = name.split('.');
        let (Some(family), Some(profile)) = (parts.next(), parts.next()) else { return };
        let Some(profile) = decimal(profile) else { return };
        if family.eq_ignore_ascii_case("vp09") {
            self.add_vp9(profile);
        } else if family.eq_ignore_ascii_case("av01") {
            self.add_av1(profile);
        }
    }

    /// The codec of the first video track of `tracks` this reader does not
    /// take for its profile. A track whose profile is not known yet is taken
    /// on trust.
    #[must_use]
    pub fn refused(&self, tracks: &[TrackInfo]) -> Option<Codec> {
        tracks.iter().filter(|t| t.kind == MediaKind::Video).find(|t| !self.takes(t)).map(|t| t.codec)
    }

    fn takes(&self, track: &TrackInfo) -> bool {
        match (track.codec, &track.params) {
            (Codec::H265, _) => hevc_refused(&self.h265, std::slice::from_ref(track)).is_none(),
            (Codec::Vp9, CodecParams::Vp9 { profile, .. }) => listed(&self.vp9, *profile),
            (Codec::Av1, CodecParams::Av1 { sequence_header }) => {
                av1_profile(sequence_header).is_none_or(|profile| listed(&self.av1, profile))
            }
            _ => true,
        }
    }
}

fn add(list: &mut Vec<u8>, profile: u8) {
    if list.len() < MAX_PROFILES && !list.contains(&profile) {
        list.push(profile);
    }
}

fn listed(list: &[u8], profile: u8) -> bool {
    list.is_empty() || list.contains(&profile)
}

/// One or two decimal digits.
fn decimal(text: &str) -> Option<u8> {
    if text.is_empty() || text.len() > 2 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// `seq_profile` of an AV1 sequence header OBU with its header byte: the first
/// three bits of its payload, after the extension byte and the leb128 size
/// when the header says them (AV1 5.3.1, 5.5.1). `oxrtc-codec` reads the
/// whole header, and its tests hold this to it.
#[must_use]
pub fn av1_profile(obu: &[u8]) -> Option<u8> {
    let header = *obu.first()?;
    let mut at = 1 + usize::from(header & 0x04 != 0);
    if header & 0x02 != 0 {
        // leb128, at most 8 bytes (AV1 4.10.5).
        let size = obu.get(at..)?.iter().take(8).position(|byte| byte & 0x80 == 0)?;
        at += size + 1;
    }
    obu.get(at).map(|byte| byte >> 5)
}

#[cfg(test)]
#[path = "video_receiver_tests.rs"]
mod tests;
