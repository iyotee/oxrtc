//! AAC: `mp4a` with its `esds`.

use oxrtc_core::{Codec, CodecParams, TrackInfo};

use super::{Entry, audio_track};
use crate::track::{Packing, Track};
use crate::{HevcEntry, Mp4Error, aac};

pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::Aac], build };

fn build(info: &TrackInfo, id: u32, _hevc: HevcEntry) -> Result<Track, Mp4Error> {
    let CodecParams::Aac { config } = &info.params else {
        return Err(Mp4Error::MissingConfig("AAC AudioSpecificConfig"));
    };
    let es_id = u16::try_from(id).unwrap_or(0);
    let parsed = aac::parse(config)?;
    let packing = Packing::Aac { frame: aac::frame_duration(&parsed, info.clock_rate) };
    audio_track(info, b"mp4a", info.clock_rate, aac::esds(config, es_id)?, &aac::codec_string(&parsed), packing)
}
