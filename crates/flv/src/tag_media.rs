//! What a video or an audio tag does to the reader: declare a track, or give a
//! frame of one. The other half of [`crate::reader`].
//!
//! Only a tag that carries a frame moves the timeline. A sequence header is
//! often written with a timestamp of 0 in the middle of a stream, and taking
//! it for the clock would shift everything after it.

use bytes::Bytes;
use oxrtc_codec::mpa;
use oxrtc_core::aac::AudioConfig;
use oxrtc_core::frame::{h264_is_keyframe, h265_is_keyframe};
use oxrtc_core::{Codec, CodecParams, Frame, MediaKind, TrackInfo};

use crate::config_record::{Record, parse_avcc, parse_hvcc};
use crate::error::{FlvError, Refusal};
use crate::events::Event;
use crate::legacy::{self, AudioPacket, VideoPacket};
use crate::nal::four_byte_prefixes;
use crate::reader::{Slot, TagDemuxer, at};
use crate::timeline::to_clock;

/// The clock of video tracks, and of MPEG audio.
const VIDEO_CLOCK: u32 = 90_000;

impl TagDemuxer {
    pub(crate) fn video_tag(&mut self, timestamp: u32, payload: &Bytes, out: &mut Vec<Event>) -> Result<(), FlvError> {
        match legacy::video(payload) {
            VideoPacket::Config { codec, record } => return self.video_config(codec, &record, out),
            VideoPacket::Coded { codec, keyframe, cts, data } => {
                let time = self.place(timestamp);
                let Some(slot) = self.video else {
                    self.counters.frames_before_header += 1;
                    return Ok(());
                };
                if slot.codec != codec {
                    return Err(FlvError::CodecChanged(MediaKind::Video));
                }
                let Some(data) = four_byte_prefixes(data, slot.nal_length_size) else {
                    self.counters.invalid_frames += 1;
                    return Ok(());
                };
                // MediaMTX 1.21.3 (gortmplib) writes its Enhanced RTMP H.265
                // frames with no frame type at all: the NAL units say what
                // the header does not.
                let keyframe = keyframe
                    || match codec {
                        Codec::H264 => h264_is_keyframe(&data),
                        Codec::H265 => h265_is_keyframe(&data),
                        _ => false,
                    };
                if !slot.started {
                    if !keyframe {
                        self.counters.frames_before_keyframe += 1;
                        return Ok(());
                    }
                    self.video = Some(Slot { started: true, ..slot });
                }
                // The tag's time is the decode time, and the composition time
                // is how much later the picture is shown (B-frames).
                let pts = to_clock(time.saturating_add(i64::from(cts)), VIDEO_CLOCK);
                let frame = Frame::new(slot.index, pts, keyframe, data);
                self.emit(frame.decoded_at(to_clock(time, VIDEO_CLOCK)), out);
            }
            VideoPacket::Skip => {}
            VideoPacket::Short => self.counters.short_tags += 1,
            VideoPacket::Refused(refusal) => self.refuse(refusal, out),
        }
        Ok(())
    }

    pub(crate) fn audio_tag(&mut self, timestamp: u32, payload: &Bytes, out: &mut Vec<Event>) -> Result<(), FlvError> {
        match legacy::audio(payload) {
            AudioPacket::AacConfig(config) => return self.aac_config(&config, out),
            AudioPacket::AacFrame(data) => {
                let time = self.place(timestamp);
                let Some(slot) = self.audio else {
                    self.counters.frames_before_header += 1;
                    return Ok(());
                };
                if slot.codec != Codec::Aac {
                    return Err(FlvError::CodecChanged(MediaKind::Audio));
                }
                if !data.is_empty() {
                    let pts = to_clock(time, slot.rate);
                    self.emit(Frame::new(slot.index, pts, true, data), out);
                }
            }
            AudioPacket::Frame { track, data } => {
                let time = self.place(timestamp);
                if data.is_empty() {
                    self.counters.short_tags += 1;
                    return Ok(());
                }
                let Some(slot) = self.same_audio(&track, out)? else { return Ok(()) };
                let pts = to_clock(time, slot.rate);
                self.emit(Frame::new(slot.index, pts, true, data), out);
            }
            AudioPacket::Mpeg(data) => self.mpeg_audio(timestamp, &data, out)?,
            AudioPacket::Short => self.counters.short_tags += 1,
            AudioPacket::Refused(refusal) => self.refuse(refusal, out),
        }
        Ok(())
    }

    /// An MP3 tag: one frame as FFmpeg writes it, or several in a row. Each is
    /// an access unit, dated by the samples before it in the tag.
    fn mpeg_audio(&mut self, timestamp: u32, data: &Bytes, out: &mut Vec<Event>) -> Result<(), FlvError> {
        let time = self.place(timestamp);
        let (mut start, mut samples) = (0usize, 0u64);
        while start < data.len() {
            let header = data.get(start..).and_then(mpa::parse_header);
            let whole = header.and_then(|header| {
                let end = start.checked_add(header.frame_len()).filter(|end| *end <= data.len() && *end > start)?;
                Some((header, header.params().ok()?, end))
            });
            let Some((header, params, end)) = whole else {
                self.counters.invalid_frames += 1;
                break;
            };
            let track =
                TrackInfo::audio(Codec::MpegAudio, VIDEO_CLOCK, u16::from(header.channels())).with_params(params);
            if let Some(slot) = self.same_audio(&track, out)? {
                let offset = mpa::ticks(samples, 1, header.sample_rate, VIDEO_CLOCK);
                let pts = to_clock(time, VIDEO_CLOCK).saturating_add(i64::try_from(offset).unwrap_or(i64::MAX));
                let frame = Frame::new(slot.index, pts, true, data.slice(start..end));
                self.emit(frame, out);
            }
            samples += u64::from(header.samples());
            start = end;
        }
        Ok(())
    }

    /// The audio slot of a codec whose tags each describe their own track:
    /// declared by the first, and a later tag that says otherwise is dropped.
    fn same_audio(&mut self, track: &TrackInfo, out: &mut Vec<Event>) -> Result<Option<Slot>, FlvError> {
        match self.audio {
            None => {
                self.declare(track.clone(), 0, out)?;
                Ok(self.audio)
            }
            Some(slot) if slot.codec != track.codec => Err(FlvError::CodecChanged(MediaKind::Audio)),
            Some(slot) if slot.rate != track.clock_rate || slot.channels != track.channels => {
                self.counters.audio_mismatches += 1;
                Ok(None)
            }
            Some(slot) => Ok(Some(slot)),
        }
    }

    fn video_config(&mut self, codec: Codec, record: &Bytes, out: &mut Vec<Event>) -> Result<(), FlvError> {
        let parsed = match codec {
            Codec::H265 => parse_hvcc(record),
            _ => parse_avcc(record),
        };
        let Ok(Record { nal_length_size, vps, sps, pps }) = parsed else {
            self.counters.bad_headers += 1;
            return Ok(());
        };
        // Copies: a few dozen bytes that would otherwise keep a whole read
        // alive for as long as the track.
        let own = |set: &Bytes| Bytes::copy_from_slice(set);
        let params = match vps {
            Some(vps) if codec == Codec::H265 => CodecParams::H265 { vps: own(&vps), sps: own(&sps), pps: own(&pps) },
            _ => CodecParams::H264 { sps: own(&sps), pps: own(&pps) },
        };
        self.declare(TrackInfo::video(codec).with_params(params), nal_length_size, out)
    }

    fn aac_config(&mut self, config: &Bytes, out: &mut Vec<Event>) -> Result<(), FlvError> {
        let Ok(parsed) = AudioConfig::parse(config) else {
            self.counters.bad_headers += 1;
            return Ok(());
        };
        // 7 names eight channels; 0 leaves them to the stream, taken as two.
        let channels = match parsed.channel_configuration {
            0 => 2,
            7 => 8,
            count => u16::from(count),
        };
        let params = CodecParams::Aac { config: Bytes::copy_from_slice(config) };
        self.declare(TrackInfo::audio(Codec::Aac, parsed.core_rate, channels).with_params(params), 0, out)
    }

    /// Adds a track, or takes the new parameters of one that is there. A
    /// repeated sequence header says nothing; one that differs is announced,
    /// and a video track waits for its next keyframe.
    fn declare(&mut self, info: TrackInfo, nal_length_size: u8, out: &mut Vec<Event>) -> Result<(), FlvError> {
        let kind = info.kind;
        let present = match kind {
            MediaKind::Video => self.video,
            _ => self.audio,
        };
        let slot = if let Some(slot) = present {
            if slot.codec != info.codec {
                return Err(FlvError::CodecChanged(kind));
            }
            let Some(track) = self.tracks.get_mut(usize::from(slot.index)) else { return Ok(()) };
            let same = *track == info;
            let slot = Slot {
                rate: info.clock_rate,
                channels: info.channels,
                nal_length_size,
                started: slot.started && same,
                ..slot
            };
            if !same {
                *track = info;
                if self.announced {
                    out.push(Event::TracksChanged(self.tracks.clone()));
                }
            }
            slot
        } else {
            let index = u8::try_from(self.tracks.len()).unwrap_or(u8::MAX);
            let slot = Slot {
                index,
                codec: info.codec,
                rate: info.clock_rate,
                channels: info.channels,
                nal_length_size,
                started: false,
            };
            self.tracks.push(info);
            if self.announced {
                out.push(Event::TracksChanged(self.tracks.clone()));
            }
            slot
        };
        match kind {
            MediaKind::Video => self.video = Some(slot),
            _ => self.audio = Some(slot),
        }
        Ok(())
    }

    fn refuse(&mut self, refusal: Refusal, out: &mut Vec<Event>) {
        self.counters.refused_frames += 1;
        if let Some(first @ None) = self.refused.get_mut(at(refusal.kind)) {
            *first = Some(refusal);
            out.push(Event::Refused(refusal));
        }
    }

    fn place(&mut self, timestamp: u32) -> i64 {
        let (time, reset) = self.timeline.place(timestamp);
        self.counters.timestamp_resets += u64::from(reset);
        time
    }
}
