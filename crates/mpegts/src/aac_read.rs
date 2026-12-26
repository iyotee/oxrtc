//! AAC read back from MPEG-TS: ADTS (stream type `0x0F`, ISO/IEC 14496-3,
//! 1.A.2) and LATM in a LOAS stream (`0x11`, 1.7.3), as raw access units with
//! the `AudioSpecificConfig` the first header or `StreamMuxConfig` gives.
//!
//! Frames are cut from the bytes of successive PES as one stream, so a frame
//! that runs past the end of a PES is finished by the next. The first frame
//! that starts in a PES is dated by its time; each after it is one frame
//! (1024 samples, or 960) later, counted in the track's clock to the sample.

use bytes::Bytes;
use oxrtc_codec::latm::{StreamMuxConfig, parse_audio_mux_element};
use oxrtc_core::aac::{Adts as AdtsHeader, AudioConfig};
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use crate::es_read::{EsReader, Out, Stamp, Timeline, Unit};
use crate::source_types::SourceCounters;

/// Most bytes held waiting for the rest of a frame: an ADTS frame is at most
/// 8191 bytes and a LOAS one 8192 plus its header.
const MAX_CARRY: usize = 8192 + 8;

const HE_AAC: &str = "HE-AAC (spectral band replication) is not read yet";

/// The track an `AudioSpecificConfig` makes, or why not.
fn track_of(config: &Bytes) -> Result<(TrackInfo, AudioConfig), &'static str> {
    let audio = AudioConfig::parse(config).map_err(|_| "an unreadable AAC config")?;
    if matches!(audio.object_type, 5 | 29) {
        return Err(HE_AAC);
    }
    AdtsHeader::of(&audio).map_err(|e| e.reason())?;
    let channels = if audio.channel_configuration == 7 { 8 } else { u16::from(audio.channel_configuration) };
    let info = TrackInfo::audio(Codec::Aac, audio.core_rate, channels)
        .with_params(CodecParams::Aac { config: config.clone() });
    Ok((info, audio))
}

/// What the head of the held bytes is.
enum Head {
    /// Not a frame: skip a byte.
    Bad,
    /// A frame needs more bytes than are held.
    More,
    /// A frame: its length with its header, and where its payload starts.
    Frame { len: usize, header: usize, config: [u8; 3] },
}

fn adts_head(buf: &[u8]) -> Head {
    // Told apart from garbage as early as the bytes allow.
    if buf.first().is_some_and(|b| *b != 0xFF) || buf.get(1).is_some_and(|b| b & 0xF6 != 0xF0) {
        return Head::Bad;
    }
    let Some(&[_, b1, b2, b3, b4, b5, b6]) = buf.get(..7).and_then(|s| <&[u8; 7]>::try_from(s).ok()) else {
        return Head::More;
    };
    let (profile, rate) = (b2 >> 6, (b2 >> 2) & 0x0F);
    let channels = ((b2 & 1) << 2) | (b3 >> 6);
    let len = (usize::from(b3 & 3) << 11) | (usize::from(b4) << 3) | usize::from(b5 >> 5);
    let header = if b1 & 1 == 0 { 9 } else { 7 };
    // A reserved rate, a frame shorter than its header, or several raw data
    // blocks in one frame (not one access unit).
    if rate >= 13 || len < header || b6 & 3 != 0 {
        return Head::Bad;
    }
    Head::Frame { len, header, config: [profile + 1, rate, channels] }
}

/// The `AudioSpecificConfig` of an ADTS header's fields.
fn adts_config(fields: [u8; 3]) -> Bytes {
    let [aot, rate, channels] = fields;
    let bits = (u16::from(aot) << 11) | (u16::from(rate) << 7) | (u16::from(channels) << 3);
    Bytes::copy_from_slice(&bits.to_be_bytes())
}

/// ADTS.
#[derive(Debug, Default)]
pub(crate) struct Adts {
    carry: Vec<u8>,
    line: Timeline,
    current: Option<[u8; 3]>,
    announced: Option<TrackInfo>,
    frame_length: i64,
    dead: bool,
}

impl Adts {
    pub(crate) fn new() -> Self {
        Self { frame_length: 1024, ..Self::default() }
    }

    fn emit(&mut self, payload: Bytes, out: &mut Vec<Out>, tally: &mut SourceCounters) {
        if payload.is_empty() {
            tally.bad_audio_frames += 1;
            return;
        }
        let Some((pts, offset)) = self.line.next(self.frame_length) else {
            tally.untimed += 1;
            return;
        };
        out.push(Out::Unit(Unit { pts, dts: None, offset, keyframe: true, recovery_point: false, data: payload }));
    }
}

impl EsReader for Adts {
    fn push(&mut self, stamp: Stamp, data: &[u8], out: &mut Vec<Out>, tally: &mut SourceCounters) {
        if self.dead {
            return;
        }
        let held = self.carry.len();
        let mut buf = std::mem::take(&mut self.carry);
        buf.extend_from_slice(data);
        let mut pending = stamp.pts;
        let mut at = 0usize;
        while at < buf.len() {
            let rest = buf.get(at..).unwrap_or_default();
            match adts_head(rest) {
                Head::More => break,
                Head::Bad => {
                    tally.audio_garbage_bytes += 1;
                    at += 1;
                }
                Head::Frame { len, header, config } => {
                    if rest.len() < len {
                        break;
                    }
                    if self.current.is_some() && Some(config) != self.current {
                        // A header that changes the configuration counts only when the
                        // frame after it says the same: a sync inside a payload does not.
                        let next = buf.get(at + len..).unwrap_or_default();
                        match adts_head(next) {
                            Head::Frame { config: after, .. } if after == config => {}
                            Head::More => break,
                            _ => {
                                tally.audio_garbage_bytes += 1;
                                at += 1;
                                continue;
                            }
                        }
                    }
                    if Some(config) != self.current {
                        let bytes = adts_config(config);
                        match track_of(&bytes) {
                            Ok((info, audio)) => {
                                self.frame_length = i64::from(audio.frame_length);
                                self.current = Some(config);
                                if self.announced.as_ref() != Some(&info) {
                                    out.push(Out::Track(info.clone()));
                                    self.announced = Some(info);
                                }
                            }
                            Err(reason) => {
                                self.dead = true;
                                out.push(Out::Unreadable(reason));
                                return;
                            }
                        }
                    }
                    if at >= held
                        && let Some(pts) = pending.take()
                    {
                        self.line.start(pts);
                    }
                    let payload = rest.get(header..len).unwrap_or_default();
                    self.emit(Bytes::copy_from_slice(payload), out, tally);
                    at += len;
                }
            }
        }
        let tail = buf.get(at..).unwrap_or_default();
        if tail.len() <= MAX_CARRY {
            self.carry = tail.to_vec();
        } else {
            tally.audio_garbage_bytes += tail.len() as u64;
        }
    }

    fn finish(&mut self, _out: &mut Vec<Out>, tally: &mut SourceCounters) {
        tally.audio_garbage_bytes += self.carry.len() as u64;
        self.carry.clear();
    }

    fn reset(&mut self, _out: &mut Vec<Out>, _tally: &mut SourceCounters) {
        self.carry.clear();
        self.line.reset();
    }
}

/// AAC in LATM, in LOAS frames.
#[derive(Debug, Default)]
pub(crate) struct Latm {
    carry: Vec<u8>,
    line: Timeline,
    config: Option<StreamMuxConfig>,
    announced: Option<TrackInfo>,
    dead: bool,
}

impl Latm {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// One LOAS frame's element: its payloads, dated one after the other.
    fn element(&mut self, element: &[u8], first: Option<i64>, out: &mut Vec<Out>, tally: &mut SourceCounters) {
        let parsed = match parse_audio_mux_element(element, self.config.as_ref(), true) {
            Ok(parsed) => parsed,
            Err(_) => {
                tally.bad_audio_frames += 1;
                return;
            }
        };
        if let Some(config) = parsed.config
            && self.config.as_ref() != Some(&config)
        {
            {
                match track_of(&config.asc) {
                    Ok((info, _)) => {
                        if self.announced.as_ref() != Some(&info) {
                            out.push(Out::Track(info.clone()));
                            self.announced = Some(info);
                        }
                        self.config = Some(config);
                    }
                    Err(reason) => {
                        self.dead = true;
                        out.push(Out::Unreadable(reason));
                        return;
                    }
                }
            }
        }
        let Some(length) = self.config.as_ref().map(|c| i64::from(c.audio.frame_length)) else { return };
        if let Some(pts) = first {
            self.line.start(pts);
        }
        for frame in parsed.frames {
            if frame.is_empty() {
                tally.bad_audio_frames += 1;
                continue;
            }
            match self.line.next(length) {
                Some((pts, offset)) if self.announced.is_some() => out.push(Out::Unit(Unit {
                    pts,
                    dts: None,
                    offset,
                    keyframe: true,
                    recovery_point: false,
                    data: frame,
                })),
                _ => tally.untimed += 1,
            }
        }
    }
}

impl EsReader for Latm {
    fn push(&mut self, stamp: Stamp, data: &[u8], out: &mut Vec<Out>, tally: &mut SourceCounters) {
        if self.dead {
            return;
        }
        let held = self.carry.len();
        let mut buf = std::mem::take(&mut self.carry);
        buf.extend_from_slice(data);
        let mut pending = stamp.pts;
        let mut at = 0usize;
        while let Some(rest) = buf.get(at..).filter(|r| !r.is_empty()) {
            let Some(&[b0, b1, b2]) = rest.get(..3).map(|s| <&[u8; 3]>::try_from(s).unwrap_or(&[0; 3])) else { break };
            // LOAS: 11 bits of sync (0x2B7), 13 bits of length.
            if b0 != 0x56 || b1 & 0xE0 != 0xE0 {
                tally.audio_garbage_bytes += 1;
                at += 1;
                continue;
            }
            let len = (usize::from(b1 & 0x1F) << 8) | usize::from(b2);
            let Some(element) = rest.get(3..3 + len) else { break };
            let first = if at >= held { pending.take() } else { None };
            let element = element.to_vec();
            self.element(&element, first, out, tally);
            if self.dead {
                return;
            }
            at += 3 + len;
        }
        let tail = buf.get(at..).unwrap_or_default();
        if tail.len() <= MAX_CARRY {
            self.carry = tail.to_vec();
        } else {
            tally.audio_garbage_bytes += tail.len() as u64;
        }
    }

    fn finish(&mut self, _out: &mut Vec<Out>, tally: &mut SourceCounters) {
        tally.audio_garbage_bytes += self.carry.len() as u64;
        self.carry.clear();
    }

    fn reset(&mut self, _out: &mut Vec<Out>, _tally: &mut SourceCounters) {
        self.carry.clear();
        self.line.reset();
    }
}
