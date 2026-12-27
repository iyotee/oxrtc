//! Opus: `Opus` with its `dOps`, at 48 kHz.

use oxrtc_core::{Codec, TrackInfo};

use super::{Entry, audio_track};
use crate::track::{Packing, Track};
use crate::{HevcEntry, Mp4Error, opus};

pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::Opus], build };

fn build(info: &TrackInfo, _id: u32, _hevc: HevcEntry) -> Result<Track, Mp4Error> {
    if info.clock_rate != opus::RATE {
        return Err(Mp4Error::Unsupported("Opus at a clock other than 48 kHz"));
    }
    audio_track(info, b"Opus", opus::RATE, opus::dops(info.channels)?, "opus", Packing::Opus)
}
