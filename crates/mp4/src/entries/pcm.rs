//! G.711 and 16-bit linear PCM, decoded and written as FLAC frames.

use oxrtc_core::{Codec, TrackInfo};

use super::{Entry, audio_track};
use crate::flac::{Framer, Pcm};
use crate::track::{Packing, Track};
use crate::{HevcEntry, Mp4Error, flac};

pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::Pcma, Codec::Pcmu, Codec::L16], build };

fn build(info: &TrackInfo, _id: u32, _hevc: HevcEntry) -> Result<Track, Mp4Error> {
    let pcm = Pcm::of(info.codec).ok_or(Mp4Error::Unsupported("this PCM coding"))?;
    let framer = Framer::new(info.channels, info.clock_rate)?;
    let config = flac::dfla(info.channels, info.clock_rate)?;
    audio_track(info, b"fLaC", info.clock_rate, config, "flac", Packing::Flac { pcm, framer, channels: info.channels })
}
