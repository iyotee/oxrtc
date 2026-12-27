//! H.264: `avc1` with its `avcC`.

use oxrtc_core::{Codec, CodecParams, MediaKind, TrackInfo};

use super::{Entry, dimension};
use crate::boxes::visual_entry;
use crate::track::{Packing, Track};
use crate::{HevcEntry, Mp4Error, h264};

pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::H264], build };

fn build(info: &TrackInfo, _id: u32, _hevc: HevcEntry) -> Result<Track, Mp4Error> {
    let CodecParams::H264 { sps, pps } = &info.params else {
        return Err(Mp4Error::MissingConfig("H.264 SPS and PPS"));
    };
    let parsed = h264::parse_sps(sps)?;
    let config = h264::avcc(sps, pps, &parsed)?;
    let (width, height) = (dimension(parsed.width)?, dimension(parsed.height)?);
    Ok(Track {
        kind: MediaKind::Video,
        timescale: info.clock_rate,
        width,
        height,
        entry: visual_entry(b"avc1", width, height, &config)?,
        codec: h264::codec_string(&parsed),
        packing: Packing::Nal,
    })
}
