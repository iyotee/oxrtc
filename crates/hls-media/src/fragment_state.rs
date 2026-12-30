//! What a [`crate::FragmentReader`] keeps for each track of the init segment.

use oxrtc_core::{Codec, CodecParams, TrackInfo};

use crate::moof::Known;
use crate::sample::Scan;
use crate::{Init, InitTrack, Trex};

/// One track of the init segment.
#[derive(Debug, Clone)]
pub(crate) struct Slot {
    pub(crate) id: u32,
    trex: Option<Trex>,
    /// The track's own timescale (`mdhd`).
    pub(crate) timescale: u32,
    /// The core's clock for the track.
    pub(crate) clock: u32,
    /// Decode time after the last sample read, in the track's timescale.
    pub(crate) next_dts: u64,
    /// The codec, for a track oxrtc carries.
    pub(crate) codec: Option<Codec>,
    /// The track's index in [`crate::FragmentReader::tracks`].
    pub(crate) index: Option<u8>,
    /// The samples are encrypted.
    pub(crate) protected: bool,
    /// Bytes of a NAL length prefix in the samples (video).
    pub(crate) length_size: u8,
    /// The parameter sets travel in the samples.
    pub(crate) in_band: bool,
}

impl Slot {
    pub(crate) fn new(init: &Init, track: &InitTrack, infos: &mut Vec<TrackInfo>) -> Self {
        let carried = track.track_info().ok().filter(|_| track.timescale > 0);
        let index = carried.as_ref().and_then(|_| u8::try_from(infos.len()).ok());
        let (codec, clock) = carried.as_ref().map_or((None, 0), |info| (Some(info.codec), info.clock_rate));
        if let (Some(info), Some(_)) = (carried, index) {
            infos.push(info);
        }
        Self {
            id: track.id,
            trex: init.trex.iter().find(|t| t.track_id == track.id).copied(),
            timescale: track.timescale,
            clock,
            next_dts: 0,
            codec: index.and(codec),
            index,
            protected: track.protection.is_some(),
            length_size: track.entry.length_size().unwrap_or(4),
            in_band: track.entry.in_band(),
        }
    }

    pub(crate) fn known(&self) -> Known {
        Known { id: self.id, trex: self.trex, next_dts: self.next_dts }
    }

    pub(crate) fn carried(&self) -> bool {
        self.index.is_some()
    }
}

/// The parameters a sample's in-band parameter sets make, when they differ from
/// `current`. A set the sample lacks keeps the current one; no change without
/// a complete set.
pub(crate) fn updated_params(codec: Codec, current: &CodecParams, found: &Scan) -> Option<CodecParams> {
    let next = match (codec, current) {
        (Codec::H264, CodecParams::H264 { sps, pps }) => CodecParams::H264 {
            sps: found.sps.clone().unwrap_or_else(|| sps.clone()),
            pps: found.pps.clone().unwrap_or_else(|| pps.clone()),
        },
        (Codec::H264, _) => CodecParams::H264 { sps: found.sps.clone()?, pps: found.pps.clone()? },
        (Codec::H265, CodecParams::H265 { vps, sps, pps }) => CodecParams::H265 {
            vps: found.vps.clone().unwrap_or_else(|| vps.clone()),
            sps: found.sps.clone().unwrap_or_else(|| sps.clone()),
            pps: found.pps.clone().unwrap_or_else(|| pps.clone()),
        },
        (Codec::H265, _) => {
            CodecParams::H265 { vps: found.vps.clone()?, sps: found.sps.clone()?, pps: found.pps.clone()? }
        }
        _ => return None,
    };
    (&next != current).then_some(next)
}
