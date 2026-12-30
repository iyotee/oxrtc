//! The first bytes of a video or audio tag: what codec it is, what kind of
//! packet, how its bytes are laid out. Adobe's "Video File Format
//! Specification, Version 10.1", Annex E, and the two de-facto extensions the
//! world sends: HEVC under id 12 (the Chinese CDNs and FFmpeg's reader), and
//! the enhanced FLV of E-RTMP, whose header is read in [`crate::enhanced`].
//!
//! Nothing here allocates except the byte swap of little-endian PCM: a frame
//! is a slice of its tag.

use bytes::{Bytes, BytesMut};
use oxrtc_core::{Codec, MediaKind, TrackInfo};

use crate::enhanced;
use crate::error::Refusal;

/// A video tag, read.
#[derive(Debug)]
pub(crate) enum VideoPacket {
    /// A sequence header: an `avcC` or `hvcC` record.
    Config { codec: Codec, record: Bytes },
    /// One access unit with its NAL units length-prefixed as the stream says.
    Coded { codec: Codec, keyframe: bool, cts: i32, data: Bytes },
    /// A packet that carries no picture: end of sequence, a video info frame,
    /// the enhanced metadata.
    Skip,
    /// Too short for its own header.
    Short,
    /// A codec this reader names and refuses.
    Refused(Refusal),
}

pub(crate) const FRAME_KEY: u8 = 1;
const FRAME_INFO: u8 = 5;

/// The 24-bit signed composition time at `at`.
pub(crate) fn si24(bytes: &[u8], at: usize) -> Option<i32> {
    let b = bytes.get(at..at.checked_add(3)?)?;
    let [a, b, c] = *<&[u8; 3]>::try_from(b).ok()?;
    Some(i32::from_be_bytes([a, b, c, 0]) >> 8)
}

fn video_refusal(id: u8) -> &'static str {
    match id {
        2 => "Sorenson H.263",
        3 => "Screen video",
        4 => "VP6",
        5 => "VP6 with alpha",
        6 => "Screen video 2",
        _ => "unknown id",
    }
}

/// Reads a video tag body.
pub(crate) fn video(payload: &Bytes) -> VideoPacket {
    let Some(&first) = payload.first() else { return VideoPacket::Short };
    if first & 0x80 != 0 {
        return enhanced::video(payload);
    }
    let (frame_type, id) = (first >> 4, first & 0x0F);
    let codec = match id {
        7 => Codec::H264,
        12 => Codec::H265,
        other => return VideoPacket::Refused(Refusal { kind: MediaKind::Video, name: video_refusal(other) }),
    };
    if frame_type == FRAME_INFO {
        return VideoPacket::Skip;
    }
    let (Some(&packet), Some(cts)) = (payload.get(1), si24(payload, 2)) else { return VideoPacket::Short };
    match packet {
        0 => VideoPacket::Config { codec, record: payload.slice(5..) },
        1 => VideoPacket::Coded { codec, keyframe: frame_type == FRAME_KEY, cts, data: payload.slice(5..) },
        _ => VideoPacket::Skip,
    }
}

/// An audio tag, read.
#[derive(Debug)]
pub(crate) enum AudioPacket {
    /// An AAC `AudioSpecificConfig`.
    AacConfig(Bytes),
    /// One AAC access unit (raw, no ADTS).
    AacFrame(Bytes),
    /// One frame of a codec whose track is described by the tag itself.
    Frame { track: TrackInfo, data: Bytes },
    /// MPEG audio (MP3): the track is described by the frame's own header.
    Mpeg(Bytes),
    /// Too short for its own header.
    Short,
    /// A codec this reader names and refuses.
    Refused(Refusal),
}

/// The sampling rates of the two flag bits: 5.5, 11, 22 and 44 kHz.
const FLAG_RATES: [u32; 4] = [5512, 11_025, 22_050, 44_100];

fn audio_refusal(id: u8) -> &'static str {
    match id {
        1 => "ADPCM",
        4..=6 => "Nellymoser",
        9 => "enhanced FLV audio",
        11 => "Speex",
        15 => "device-specific sound",
        _ => "unknown id",
    }
}

/// Reads an audio tag body.
pub(crate) fn audio(payload: &Bytes) -> AudioPacket {
    let Some(&first) = payload.first() else { return AudioPacket::Short };
    let (id, flags) = (first >> 4, first & 0x0F);
    let refused = |name| AudioPacket::Refused(Refusal { kind: MediaKind::Audio, name });
    let rate = FLAG_RATES.get(usize::from(flags >> 2)).copied().unwrap_or(44_100);
    let channels = if flags & 1 == 1 { 2 } else { 1 };
    let body = payload.slice(1..);
    match id {
        // The flags say 44.1 kHz stereo whatever an AAC stream is.
        10 => match payload.get(1) {
            None => AudioPacket::Short,
            Some(0) => AudioPacket::AacConfig(payload.slice(2..)),
            Some(_) => AudioPacket::AacFrame(payload.slice(2..)),
        },
        // G.711 is 8 kHz mono whatever the rate bits say: no muxer agrees on them.
        7 => AudioPacket::Frame { track: TrackInfo::audio(Codec::Pcma, 8000, 1), data: body },
        8 => AudioPacket::Frame { track: TrackInfo::audio(Codec::Pcmu, 8000, 1), data: body },
        // Linear PCM: 16-bit only; 0 is big-endian here (what an RTP L16 is), 3 little-endian.
        0 | 3 => {
            if flags & 2 == 0 {
                return refused("8-bit linear PCM");
            }
            let whole = body.len() & !1;
            let data = if id == 0 { body.slice(..whole) } else { swap_pairs(body.get(..whole).unwrap_or_default()) };
            AudioPacket::Frame { track: TrackInfo::audio(Codec::L16, rate, channels), data }
        }
        // MP3 at any rate (2) and at 8 kHz (14): the frame says which itself.
        2 | 14 => AudioPacket::Mpeg(body),
        other => refused(audio_refusal(other)),
    }
}

fn swap_pairs(data: &[u8]) -> Bytes {
    let mut swapped = BytesMut::with_capacity(data.len());
    for &[a, b] in data.as_chunks::<2>().0 {
        swapped.extend_from_slice(&[b, a]);
    }
    swapped.freeze()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(bytes: &[u8]) -> Bytes {
        Bytes::copy_from_slice(bytes)
    }

    #[test]
    fn composition_time_is_signed() {
        assert_eq!(si24(&[0, 0, 0, 0x00, 0x00, 0x28], 3), Some(40));
        assert_eq!(si24(&[0xFF, 0xFF, 0xD8], 0), Some(-40));
        assert_eq!(si24(&[0, 0], 0), None);
    }

    #[test]
    fn avc_packets_are_told_apart() {
        match video(&b(&[0x17, 0, 0, 0, 0, 1, 2])) {
            VideoPacket::Config { codec: Codec::H264, record } => assert_eq!(&record[..], &[1, 2]),
            other => panic!("{other:?}"),
        }
        match video(&b(&[0x27, 1, 0xFF, 0xFF, 0xD8, 9, 9])) {
            VideoPacket::Coded { codec: Codec::H264, keyframe: false, cts: -40, data } => {
                assert_eq!(&data[..], &[9, 9])
            }
            other => panic!("{other:?}"),
        }
        match video(&b(&[0x1C, 1, 0, 0, 0, 5])) {
            VideoPacket::Coded { codec: Codec::H265, keyframe: true, cts: 0, .. } => {}
            other => panic!("{other:?}"),
        }
        assert!(matches!(video(&b(&[0x17, 2, 0, 0, 0])), VideoPacket::Skip));
        assert!(matches!(video(&b(&[0x57, 0, 0])), VideoPacket::Skip));
        assert!(matches!(video(&b(&[0x17, 1])), VideoPacket::Short));
        assert!(matches!(video(&b(&[])), VideoPacket::Short));
    }

    #[test]
    fn a_codec_that_is_not_carried_is_refused_by_name() {
        for (byte, name) in [(0x14, "VP6"), (0x12, "Sorenson H.263"), (0x13, "Screen video"), (0x1E, "unknown id")] {
            match video(&b(&[byte, 1, 0, 0, 0])) {
                VideoPacket::Refused(refusal) => {
                    assert_eq!(refusal.name, name);
                    assert_eq!(refusal.to_string(), format!("unsupported FLV video codec: {name}"));
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn aac_is_a_config_or_a_frame() {
        assert!(matches!(audio(&b(&[0xAF, 0, 0x12, 0x10])), AudioPacket::AacConfig(c) if c[..] == [0x12, 0x10]));
        assert!(matches!(audio(&b(&[0xAF, 1, 7, 7])), AudioPacket::AacFrame(f) if f[..] == [7, 7]));
        assert!(matches!(audio(&b(&[0xAF])), AudioPacket::Short));
    }

    #[test]
    fn g711_is_8k_mono_whatever_the_flags_say() {
        match audio(&b(&[0x7F, 1, 2, 3])) {
            AudioPacket::Frame { track, data } => {
                assert_eq!((track.codec, track.clock_rate, track.channels), (Codec::Pcma, 8000, 1));
                assert_eq!(&data[..], &[1, 2, 3]);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(audio(&b(&[0x82, 1])), AudioPacket::Frame { track, .. } if track.codec == Codec::Pcmu));
    }

    #[test]
    fn linear_pcm_is_16_bit_big_endian_out() {
        // id 3 (little-endian), 44.1 kHz, 16-bit, stereo.
        match audio(&b(&[0x3F, 1, 2, 3, 4, 5])) {
            AudioPacket::Frame { track, data } => {
                assert_eq!((track.codec, track.clock_rate, track.channels), (Codec::L16, 44_100, 2));
                assert_eq!(&data[..], &[2, 1, 4, 3]); // the odd byte is dropped
            }
            other => panic!("{other:?}"),
        }
        // id 0 is carried as it is; 8-bit is refused.
        assert!(matches!(audio(&b(&[0x0E, 1, 2])), AudioPacket::Frame { data, .. } if data[..] == [1, 2]));
        assert!(matches!(audio(&b(&[0x0D, 1, 2])), AudioPacket::Refused(r) if r.name == "8-bit linear PCM"));
    }

    #[test]
    fn the_codecs_without_a_core_codec_are_refused_by_name() {
        for (byte, name) in [(0x1F, "ADPCM"), (0x5F, "Nellymoser"), (0xBF, "Speex"), (0x9F, "enhanced FLV audio")] {
            assert!(matches!(audio(&b(&[byte, 0])), AudioPacket::Refused(r) if r.name == name), "{name}");
        }
        for byte in [0x2F, 0xEF] {
            assert!(matches!(audio(&b(&[byte, 0xFF, 0xFB])), AudioPacket::Mpeg(data) if data[..] == [0xFF, 0xFB]));
        }
    }
}
