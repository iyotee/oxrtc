//! An init segment's tracks as the core's [`TrackInfo`], for the tracks oxrtc
//! carries.

use oxrtc_core::aac::AudioConfig;
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use crate::InitError;
use crate::entry::Entry;
use crate::init::InitTrack;
use crate::unsupported::{Unsupported, Why};

/// The channel count an AAC `channelConfiguration` names (ISO/IEC 14496-3
/// table 1.19); 0 when the stream's own program config element says.
fn aac_channels(configuration: u8) -> u16 {
    match configuration {
        n @ 1..=6 => u16::from(n),
        7 => 8,
        _ => 0,
    }
}

impl InitTrack {
    /// The track the core carries, or why it cannot. The clock of a picture is
    /// the core's 90 kHz and of a sound its sample rate: [`Frame`] times
    /// convert from [`InitTrack::timescale`] (HSFM2). An entry whose parameter
    /// sets travel in band gives a track without params, which the first
    /// keyframe completes.
    ///
    /// [`Frame`]: oxrtc_core::Frame
    pub fn track_info(&self) -> Result<TrackInfo, Unsupported> {
        let bad = |fourcc: [u8; 4], why: &'static str| Unsupported { fourcc, why: Why::Malformed(InitError::Bad(why)) };
        let info = match &self.entry {
            Entry::Unsupported(why) => return Err(*why),
            Entry::Avc { config, .. } => {
                let params = match (&config.sps, &config.pps) {
                    (Some(sps), Some(pps)) => CodecParams::H264 { sps: sps.clone(), pps: pps.clone() },
                    _ => CodecParams::None,
                };
                TrackInfo::video(Codec::H264).with_params(params)
            }
            Entry::Hevc { config, .. } => {
                let params = match (&config.vps, &config.sps, &config.pps) {
                    (Some(vps), Some(sps), Some(pps)) => {
                        CodecParams::H265 { vps: vps.clone(), sps: sps.clone(), pps: pps.clone() }
                    }
                    _ => CodecParams::None,
                };
                TrackInfo::video(Codec::H265).with_params(params)
            }
            Entry::Aac { esds, channels, sample_rate } => {
                let asc =
                    AudioConfig::parse(&esds.config).map_err(|_| bad(*b"mp4a", "AudioSpecificConfig unreadable"))?;
                let rate = if *sample_rate > 0 { *sample_rate } else { asc.core_rate };
                let channels = if *channels > 0 { *channels } else { aac_channels(asc.channel_configuration) };
                if channels == 0 {
                    return Err(bad(*b"mp4a", "AAC channel layout is in a program config element"));
                }
                TrackInfo::audio(Codec::Aac, rate, channels)
                    .with_params(CodecParams::Aac { config: esds.config.clone() })
            }
            Entry::Opus { config } => TrackInfo::audio(Codec::Opus, 48_000, u16::from(config.channels)),
            Entry::Flac { config } => TrackInfo::audio(Codec::Flac, config.sample_rate, u16::from(config.channels))
                .with_params(CodecParams::Flac { streaminfo: config.streaminfo }),
        };
        let fourcc = match &self.entry {
            Entry::Avc { fourcc, .. } | Entry::Hevc { fourcc, .. } => *fourcc,
            _ => *b"    ",
        };
        info.validate().map_err(|_| bad(fourcc, "configuration refused by the core"))?;
        Ok(info)
    }
}
