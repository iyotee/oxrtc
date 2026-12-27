//! H.265: `hvc1` (parameter sets in the box) or `hev1` (in band), with its `hvcC`.

use oxrtc_core::{Codec, CodecParams, MediaKind, TrackInfo};

use super::{Entry, dimension};
use crate::boxes::visual_entry;
use crate::track::{Packing, Track};
use crate::{HevcEntry, Mp4Error, h265};

pub(super) const ENTRY: Entry = Entry { codecs: &[Codec::H265], build };

fn build(info: &TrackInfo, _id: u32, hevc: HevcEntry) -> Result<Track, Mp4Error> {
    let CodecParams::H265 { vps, sps, pps } = &info.params else {
        return Err(Mp4Error::MissingConfig("H.265 VPS, SPS and PPS"));
    };
    let parsed = h265::parse_sps(sps)?;
    let config = h265::hvcc(vps, sps, pps, &parsed, hevc == HevcEntry::Hvc1)?;
    let (width, height) = (dimension(parsed.width)?, dimension(parsed.height)?);
    let (tag, kind) = match hevc {
        HevcEntry::Hvc1 => ("hvc1", b"hvc1"),
        HevcEntry::Hev1 => ("hev1", b"hev1"),
    };
    Ok(Track {
        kind: MediaKind::Video,
        timescale: info.clock_rate,
        width,
        height,
        entry: visual_entry(kind, width, height, &config)?,
        codec: h265::codec_string(tag, &parsed.ptl),
        packing: Packing::Nal,
    })
}
