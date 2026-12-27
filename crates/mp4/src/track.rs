//! One track of a writer: its sample entry, codec string and clock, and how
//! a frame of it becomes a sample.

use bytes::Bytes;
use oxrtc_core::frame::validate_avcc;
use oxrtc_core::{Codec, CodecParams, MediaKind, TrackInfo};

use crate::flac::{Framer, Pcm};
use crate::{Mp4Error, h264, h265, opus};

/// How a frame of the track becomes a sample.
#[derive(Debug, Clone)]
pub(crate) enum Packing {
    /// Length-prefixed NAL units, as the core carries them and MP4 stores them.
    Nal,
    /// AAC access units, each lasting `frame` ticks.
    Aac { frame: u32 },
    /// Opus packets, lasting what their table of contents says.
    Opus,
    /// PCM decoded and written as FLAC frames.
    Flac { pcm: Pcm, framer: Framer, channels: u16 },
}

/// A track's fixed description and its packing state.
#[derive(Debug, Clone)]
pub(crate) struct Track {
    pub kind: MediaKind,
    pub timescale: u32,
    pub width: u16,
    pub height: u16,
    /// The complete sample entry box, for `stsd`.
    pub entry: Vec<u8>,
    pub codec: String,
    pub packing: Packing,
}

/// Whether [`crate::Writer::new`] takes this track, or will once its
/// configuration arrives (the parameter sets of a video track, the
/// `AudioSpecificConfig` of AAC, not given by its source yet): false for what
/// the writer refuses whatever configuration comes - Motion JPEG, Opus with
/// more than two channels or at a clock other than 48 kHz, PCM with no channel
/// or more than eight - and for a configuration it cannot read. A caller that
/// keeps a subscription's tracks it says yes to never builds a writer that
/// fails on one of them.
pub fn supported(track: &TrackInfo) -> bool {
    matches!(Track::new(track, 1, crate::HevcEntry::Hvc1), Ok(_) | Err(Mp4Error::MissingConfig(_)))
}

/// The RFC 6381 codec string a track would have (`avc1.64001f`, `hvc1.1.6.L120.90`,
/// `mp4a.40.2`, `opus`, `flac`), for MSE's `isTypeSupported` and HLS's `CODECS`.
pub fn codec_string(track: &TrackInfo) -> Result<String, Mp4Error> {
    Track::new(track, 1, crate::HevcEntry::Hvc1).map(|t| t.codec)
}

/// The picture size a video track's SPS codes, its conformance window
/// applied (`(3840, 2160)`): what sizes the encoder of a camera's H.264
/// transcode (D57). `None` for a track of another codec, one whose SPS has
/// not come, and an SPS that does not read.
pub fn picture_size(track: &TrackInfo) -> Option<(u32, u32)> {
    match (track.codec, &track.params) {
        (Codec::H264, CodecParams::H264 { sps, .. }) => h264::parse_sps(sps).ok().map(|s| (s.width, s.height)),
        (Codec::H265, CodecParams::H265 { sps, .. }) => h265::parse_sps(sps).ok().map(|s| (s.width, s.height)),
        _ => None,
    }
}

impl Track {
    pub(crate) fn new(info: &TrackInfo, id: u32, hevc: crate::HevcEntry) -> Result<Self, Mp4Error> {
        crate::entries::entry(info, id, hevc)
    }

    /// The sample a frame becomes, and its length when its content says it.
    /// A refused frame leaves the track as it was.
    pub(crate) fn pack(&mut self, data: &Bytes) -> Result<(Bytes, Option<u32>), Mp4Error> {
        if data.len() > crate::MAX_SAMPLE_BYTES {
            return Err(Mp4Error::TooLarge(data.len()));
        }
        match &mut self.packing {
            Packing::Nal => {
                validate_avcc(data).map_err(|_| Mp4Error::BadFrame("NAL units whose length prefixes do not add up"))?;
                Ok((data.clone(), None))
            }
            Packing::Aac { frame } => {
                if data.is_empty() {
                    return Err(Mp4Error::BadFrame("an empty AAC access unit"));
                }
                Ok((data.clone(), Some(*frame)))
            }
            Packing::Opus => {
                let samples = opus::packet_samples(data)?;
                Ok((data.clone(), Some(samples)))
            }
            Packing::Flac { pcm, framer, channels } => {
                let mut samples = Vec::with_capacity(data.len());
                pcm.decode(data, *channels, &mut samples)?;
                let (frame, block) = framer.frame(&samples)?;
                Ok((Bytes::from(frame), Some(block)))
            }
        }
    }
}

#[cfg(test)]
#[path = "track_tests.rs"]
pub(crate) mod tests;
