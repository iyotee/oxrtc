//! Silence of every sound codec a slate carries (F24G1).
//!
//! One [`Silence`] makes the frames of one audio track at the codec's natural
//! cadence: 20 ms for G.711, L8, L16, L24, G.722 and Opus, one block of 1024
//! samples (or 960, as the `AudioSpecificConfig` says) for AAC. (MediaMTX
//! writes ten buffers a second whatever the codec; a viewer's jitter buffer
//! and a recorder's index see the packet rate a real source has here.) A frame
//! is built once and shared: nothing is encoded while the slate runs, and a
//! frame costs a reference count.
//!
//! | Codec | A frame of silence | Decodes to |
//! |---|---|---|
//! | G.711 mu-law | `0xFF` for every sample | exactly 0 |
//! | G.711 A-law | `0xD5` for every sample (A-law has no zero: its smallest level, +8 of 32768) | +8 |
//! | L16, L24 | zero bytes | exactly 0 |
//! | L8 (unsigned) | `0x80` | exactly 0 |
//! | G.722 | `0xFF` for every byte (both sub-bands at their lowest step, which holds the ADPCM predictors at rest; the encoder's own output for zeros is not constant and decodes no better) | within 3 |
//! | Opus | the three bytes of a CELT silence frame, fullband 20 ms (`F8 FF FE` mono, `FC FF FE` stereo), written by hand from RFC 6716 sections 3.1 and 4.3.2 (the silence flag of the CELT frame is set): no libopus | exactly 0 |
//! | AAC-LC | a `raw_data_block` of channel elements with no spectral data, written from ISO/IEC 14496-3 sections 4.4.2.1 and 4.4.2.7 for every channel configuration 1 to 7, then `ID_END` | exactly 0 |
//!
//! | MPEG audio layers II and III | a frame header and zeros (`audio_mpeg.rs`, ISO/IEC 11172-3 and 13818-3) | exactly 0 |
//!
//! Not made, and said so by [`supports`]: MPEG audio layer I, AC-3,
//! E-AC-3, FLAC, G.726 and the pass-through names. A slot whose sound is one
//! of them gets no sound on its slate (the picture alone), or the nearest
//! codec that is made, by the maker's own rule (`GapMaker::supports`).

use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::aac::{AacConfigError, AudioConfig};
use oxrtc_core::{Codec, CodecParams, MediaKind, TrackInfo};

use crate::audio_mpeg;

/// Lowest sample rate a PCM or G.711 slate is made at.
pub const MIN_RATE: u32 = 8_000;

/// Highest sample rate a PCM or G.711 slate is made at.
pub const MAX_RATE: u32 = 192_000;

/// Most channels of a PCM or G.711 slate.
pub const MAX_CHANNELS: u16 = 8;

/// The most frames one [`Silence::poll`] writes: a second of 20 ms frames.
/// After a longer pause of the caller the clock skips ahead (a gap of silence
/// is not worth a burst of packets) and the pts keep their spacing.
pub const MAX_CATCH_UP: u64 = 50;

/// Why a slate's sound cannot be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SilenceError {
    /// A codec this module does not make silence of (see [`supports`]).
    #[error("no silence of {0} is made")]
    Unsupported(&'static str),
    /// A track that is not sound.
    #[error("not an audio track")]
    NotAudio,
    /// A clock rate the codec does not run at.
    #[error("{codec} cannot run at {clock_rate} Hz")]
    Clock {
        /// The codec's name.
        codec: &'static str,
        /// The clock rate asked.
        clock_rate: u32,
    },
    /// A channel count the codec does not carry here.
    #[error("{codec} cannot carry {channels} channels")]
    Channels {
        /// The codec's name.
        codec: &'static str,
        /// The channel count asked.
        channels: u16,
    },
    /// No usable `AudioSpecificConfig`: missing, unreadable, not AAC-LC, or a
    /// channel configuration of 0 (a program config element) or over 7.
    #[error("AAC config: {0}")]
    Aac(String),
}

/// Whether [`Silence`] makes sound of `codec`.
pub fn supports(codec: Codec) -> bool {
    matches!(
        codec,
        Codec::Pcma
            | Codec::Pcmu
            | Codec::L16
            | Codec::L8
            | Codec::L24
            | Codec::G722
            | Codec::Opus
            | Codec::Aac
            | Codec::MpegAudio
    )
}

/// One frame of a slate's sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SilenceFrame {
    /// Presentation time, in the track's own clock, from 0 at the first frame.
    pub pts: i64,
    /// The codec's bytes (shared: a clone of the one frame the generator holds).
    pub data: Bytes,
}

/// The frames of one track of silence, paced by the caller's clock.
#[derive(Debug, Clone)]
pub struct Silence {
    track: TrackInfo,
    frame: Bytes,
    /// Samples in one frame, at `rate`.
    samples: u64,
    /// The sample rate the frame's duration is measured at.
    rate: u64,
    /// Clock ticks in one frame: the step of the pts.
    ticks: u64,
    next: u64,
}

/// What a frame of silence is made of, once a codec's rules are applied.
struct Plan {
    frame: Bytes,
    samples: u64,
    rate: u64,
    ticks: u64,
}

impl Silence {
    /// The generator for `track` (its codec, clock rate, channels and, for AAC,
    /// its `AudioSpecificConfig`).
    pub fn new(track: &TrackInfo) -> Result<Self, SilenceError> {
        if track.kind != MediaKind::Audio {
            return Err(SilenceError::NotAudio);
        }
        let plan = match track.codec {
            Codec::Pcma => g711(track, 0xD5)?,
            Codec::Pcmu => g711(track, 0xFF)?,
            Codec::L16 => pcm(track, 2, 0x00)?,
            Codec::L24 => pcm(track, 3, 0x00)?,
            Codec::L8 => pcm(track, 1, 0x80)?,
            Codec::G722 => g722(track)?,
            Codec::Opus => opus(track)?,
            Codec::Aac => aac(track)?,
            Codec::MpegAudio => mpeg(track)?,
            other => return Err(SilenceError::Unsupported(other.as_str())),
        };
        Ok(Self {
            track: track.clone(),
            frame: plan.frame,
            samples: plan.samples,
            rate: plan.rate,
            ticks: plan.ticks,
            next: 0,
        })
    }

    /// The track as the slate announces it.
    pub fn track(&self) -> &TrackInfo {
        &self.track
    }

    /// How long one frame lasts.
    pub fn frame_duration(&self) -> Duration {
        self.due(1)
    }

    /// The bytes of one frame.
    pub fn frame(&self) -> &Bytes {
        &self.frame
    }

    /// When frame `index` is due, from the generator's opening.
    fn due(&self, index: u64) -> Duration {
        let nanos = u128::from(index) * u128::from(self.samples) * 1_000_000_000 / u128::from(self.rate.max(1));
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    /// When the next frame is due, from the generator's opening.
    pub fn next_due(&self) -> Duration {
        self.due(self.next)
    }

    /// Appends the frames due by `elapsed` (from the generator's opening), in
    /// order. The first call at 0 gives the first frame. At most
    /// [`MAX_CATCH_UP`] come at once; a caller that was away longer skips the
    /// rest, and the pts of the frames after the skip stay on the clock.
    pub fn poll(&mut self, elapsed: Duration, out: &mut Vec<SilenceFrame>) {
        let frame_nanos = u128::from(self.samples) * 1_000_000_000 / u128::from(self.rate.max(1));
        let due = u64::try_from(elapsed.as_nanos() / frame_nanos.max(1)).unwrap_or(u64::MAX).saturating_add(1);
        if due.saturating_sub(self.next) > MAX_CATCH_UP {
            self.next = due - MAX_CATCH_UP;
        }
        while self.next < due {
            let pts = i64::try_from(self.next.saturating_mul(self.ticks)).unwrap_or(i64::MAX);
            out.push(SilenceFrame { pts, data: self.frame.clone() });
            self.next += 1;
        }
    }
}

/// A frame of `samples` samples of `channels` channels, `width` bytes each,
/// filled with `fill`.
fn filled(samples: u64, channels: u16, width: usize, fill: u8) -> Bytes {
    let len = usize::try_from(samples).unwrap_or(0) * usize::from(channels) * width;
    Bytes::from(vec![fill; len])
}

/// Checks a PCM-family track's rate and channels.
fn rate_and_channels(track: &TrackInfo) -> Result<(u32, u16), SilenceError> {
    let codec = track.codec.as_str();
    if !(MIN_RATE..=MAX_RATE).contains(&track.clock_rate) {
        return Err(SilenceError::Clock { codec, clock_rate: track.clock_rate });
    }
    if !(1..=MAX_CHANNELS).contains(&track.channels) {
        return Err(SilenceError::Channels { codec, channels: track.channels });
    }
    Ok((track.clock_rate, track.channels))
}

fn g711(track: &TrackInfo, code: u8) -> Result<Plan, SilenceError> {
    pcm(track, 1, code)
}

fn pcm(track: &TrackInfo, width: usize, fill: u8) -> Result<Plan, SilenceError> {
    let (rate, channels) = rate_and_channels(track)?;
    let samples = u64::from(rate / 50);
    Ok(Plan { frame: filled(samples, channels, width, fill), samples, rate: u64::from(rate), ticks: samples })
}

fn g722(track: &TrackInfo) -> Result<Plan, SilenceError> {
    // RFC 3551: the RTP clock of G.722 is 8000 although its samples are 16000.
    if track.clock_rate != 8_000 {
        return Err(SilenceError::Clock { codec: "g722", clock_rate: track.clock_rate });
    }
    if track.channels != 1 {
        return Err(SilenceError::Channels { codec: "g722", channels: track.channels });
    }
    // The code 0xFF in both sub-bands holds both ADPCM predictors at rest: a
    // decoder fed it from its reset state, or from the middle of a stream,
    // gives samples of at most 3, then of at most 2, out of 32768 (what this
    // crate's own encoder writes for zeros is not constant, and no better:
    // its decoded samples reach 4).
    Ok(Plan { frame: Bytes::from_static(&[0xFF; 160]), samples: 320, rate: 16_000, ticks: 160 })
}

fn opus(track: &TrackInfo) -> Result<Plan, SilenceError> {
    if track.clock_rate != 48_000 {
        return Err(SilenceError::Clock { codec: "opus", clock_rate: track.clock_rate });
    }
    // The table of contents (RFC 6716, 3.1): configuration 31 (CELT, fullband,
    // 20 ms) in the top five bits, the stereo bit, code 0 (one frame); the
    // frame is the CELT silence flag, coded in two bytes of the range coder.
    let toc = match track.channels {
        1 => 0xF8,
        2 => 0xFC,
        channels => return Err(SilenceError::Channels { codec: "opus", channels }),
    };
    Ok(Plan { frame: Bytes::from(vec![toc, 0xFF, 0xFE]), samples: 960, rate: 48_000, ticks: 960 })
}

fn mpeg(track: &TrackInfo) -> Result<Plan, SilenceError> {
    let CodecParams::MpegAudio { layer, mpeg2, sample_rate } = track.params else {
        return Err(SilenceError::Unsupported("mpa without its layer and sample rate"));
    };
    if track.clock_rate != audio_mpeg::CLOCK_RATE {
        return Err(SilenceError::Clock { codec: "mpa", clock_rate: track.clock_rate });
    }
    let made = audio_mpeg::frame(layer, mpeg2, sample_rate, track.channels)
        .ok_or(SilenceError::Unsupported("mpa of this layer, rate or channel count"))?;
    let ticks = made.samples * u64::from(audio_mpeg::CLOCK_RATE) / u64::from(sample_rate);
    Ok(Plan { frame: made.bytes, samples: made.samples, rate: u64::from(sample_rate), ticks })
}

fn aac(track: &TrackInfo) -> Result<Plan, SilenceError> {
    let CodecParams::Aac { config } = &track.params else {
        return Err(SilenceError::Aac("the track has no AudioSpecificConfig".into()));
    };
    let parsed = AudioConfig::parse(config).map_err(|e: AacConfigError| SilenceError::Aac(e.to_string()))?;
    if parsed.core_object_type != 2 {
        return Err(SilenceError::Aac(format!("object type {} is not AAC-LC", parsed.core_object_type)));
    }
    let block = aac_silence_block(parsed.channel_configuration).ok_or_else(|| {
        SilenceError::Aac(format!("channel configuration {} is not 1 to 7", parsed.channel_configuration))
    })?;
    let ticks = u64::from(parsed.frame_duration(track.clock_rate));
    Ok(Plan {
        frame: Bytes::from(block),
        samples: u64::from(parsed.frame_length),
        rate: u64::from(parsed.core_rate),
        ticks,
    })
}

/// The `AudioSpecificConfig` of plain AAC-LC at sampling-frequency index
/// `rate_index` (0 to 12) with channel configuration `channels` (1 to 7):
/// object type 2, then 1024-sample frames and no extension (ISO/IEC 14496-3,
/// 1.6.2.1 and 4.4.1).
pub fn aac_lc_config(rate_index: u8, channels: u8) -> Option<Bytes> {
    if rate_index > 12 || !(1..=7).contains(&channels) {
        return None;
    }
    let mut bits = BitWriter::default();
    bits.put(2, 5);
    bits.put(u32::from(rate_index), 4);
    bits.put(u32::from(channels), 4);
    bits.put(0, 3); // frameLengthFlag, dependsOnCoreCoder, extensionFlag
    Some(Bytes::from(bits.finish()))
}

/// An AAC-LC `raw_data_block` of silence for channel configuration 1 to 7.
///
/// Each element (ISO/IEC 14496-3, 4.4.2.1) has its `id_syn_ele`, a 4-bit
/// instance tag, and an `individual_channel_stream` whose `max_sfb` is 0: no
/// scale factor band, so no section, no scale factor and no spectral data, a
/// global gain of 0, and the pulse, TNS and gain-control flags off. A channel
/// pair shares one `ics_info` (`common_window`) and has no mid/side mask.
pub fn aac_silence_block(channel_configuration: u8) -> Option<Vec<u8>> {
    const SCE: u32 = 0;
    const CPE: u32 = 1;
    const LFE: u32 = 3;
    const END: u32 = 7;
    let elements: &[u32] = match channel_configuration {
        1 => &[SCE],
        2 => &[CPE],
        3 => &[SCE, CPE],
        4 => &[SCE, CPE, SCE],
        5 => &[SCE, CPE, CPE],
        6 => &[SCE, CPE, CPE, LFE],
        7 => &[SCE, CPE, CPE, CPE, LFE],
        _ => return None,
    };
    let mut bits = BitWriter::default();
    let mut tags = [0u32; 4];
    for &id in elements {
        bits.put(id, 3);
        let tag = tags.get_mut(id as usize)?;
        bits.put(*tag, 4);
        *tag += 1;
        if id == CPE {
            bits.put(1, 1); // common_window
            bits.put(0, 11); // ics_info: reserved, window_sequence, window_shape, max_sfb, predictor_data_present
            bits.put(0, 2); // ms_mask_present
            bits.put(0, 11); // channel 0: global_gain, pulse, tns, gain control
            bits.put(0, 11); // channel 1
        } else {
            bits.put(0, 8); // global_gain
            bits.put(0, 11); // ics_info
            bits.put(0, 3); // pulse_data_present, tns_data_present, gain_control_data_present
        }
    }
    bits.put(END, 3);
    Some(bits.finish())
}

/// Bits written most significant first.
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    used: u32,
}

impl BitWriter {
    fn put(&mut self, value: u32, count: u32) {
        for shift in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if value >> shift & 1 == 1
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 0x80 >> (self.used % 8);
            }
            self.used += 1;
        }
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

#[cfg(test)]
#[path = "audio_tests.rs"]
mod tests;
