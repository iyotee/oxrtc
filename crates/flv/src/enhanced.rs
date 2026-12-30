//! The video header of enhanced FLV ("Enhancing RTMP, FLV", the E-RTMP
//! specification), as far as the reader needs for H.265: FFmpeg 6.1 and later
//! write HEVC this way, as go2rtc's reader takes it. A frame is `[1 bit
//! IsExHeader][3 bits frame type][4 bits packet type][FourCC]` and then, for
//! coded frames, a 24-bit composition time (none for packet type 3).
//!
//! The other FourCCs, the multitrack packets and the enhanced audio are named
//! and refused here; F10's FMT5 step reads them.

use bytes::Bytes;
use oxrtc_core::{Codec, MediaKind};

use crate::error::Refusal;
use crate::legacy::{FRAME_KEY, VideoPacket, si24};

const SEQUENCE_START: u8 = 0;
const CODED_FRAMES: u8 = 1;
const CODED_FRAMES_X: u8 = 3;
const MULTITRACK: u8 = 6;
const FRAME_INFO: u8 = 5;

fn refused(name: &'static str) -> VideoPacket {
    VideoPacket::Refused(Refusal { kind: MediaKind::Video, name })
}

/// Reads a video tag body whose first bit is set.
pub(crate) fn video(payload: &Bytes) -> VideoPacket {
    let Some(&first) = payload.first() else { return VideoPacket::Short };
    let (frame_type, packet_type) = ((first >> 4) & 7, first & 0x0F);
    if packet_type == MULTITRACK {
        return refused("enhanced FLV multitrack video");
    }
    let Some(code) = payload.get(1..5).and_then(|c| <[u8; 4]>::try_from(c).ok()) else { return VideoPacket::Short };
    let codec = match &code {
        b"hvc1" => Codec::H265,
        b"avc1" => Codec::H264,
        b"av01" => return refused("AV1"),
        b"vp09" => return refused("VP9"),
        b"vp08" => return refused("VP8"),
        b"vvc1" => return refused("H.266"),
        _ => return refused("unknown FourCC"),
    };
    if frame_type == FRAME_INFO {
        return VideoPacket::Skip;
    }
    match packet_type {
        SEQUENCE_START => VideoPacket::Config { codec, record: payload.slice(5..) },
        CODED_FRAMES | CODED_FRAMES_X => {
            let (cts, from) = if packet_type == CODED_FRAMES {
                let Some(cts) = si24(payload, 5) else { return VideoPacket::Short };
                (cts, 8)
            } else {
                (0, 5)
            };
            VideoPacket::Coded { codec, keyframe: frame_type == FRAME_KEY, cts, data: payload.slice(from..) }
        }
        _ => VideoPacket::Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(bytes: &[u8]) -> Bytes {
        Bytes::copy_from_slice(bytes)
    }

    #[test]
    fn hevc_packets_are_told_apart() {
        match video(&b(&[0x90, b'h', b'v', b'c', b'1', 7, 7])) {
            VideoPacket::Config { codec: Codec::H265, record } => assert_eq!(&record[..], &[7, 7]),
            other => panic!("{other:?}"),
        }
        match video(&b(&[0x91, b'h', b'v', b'c', b'1', 0, 0, 40, 5, 5])) {
            VideoPacket::Coded { codec: Codec::H265, keyframe: true, cts: 40, data } => assert_eq!(&data[..], &[5, 5]),
            other => panic!("{other:?}"),
        }
        match video(&b(&[0xA3, b'h', b'v', b'c', b'1', 5, 5])) {
            VideoPacket::Coded { cts: 0, keyframe: false, data, .. } => assert_eq!(&data[..], &[5, 5]),
            other => panic!("{other:?}"),
        }
        assert!(matches!(video(&b(&[0x92, b'h', b'v', b'c', b'1'])), VideoPacket::Skip));
        assert!(matches!(video(&b(&[0x91, b'h', b'v', b'c', b'1', 0])), VideoPacket::Short));
        assert!(matches!(video(&b(&[0x90, b'h'])), VideoPacket::Short));
    }

    #[test]
    fn the_other_codecs_and_multitrack_are_refused_by_name() {
        for (code, name) in [(b"av01", "AV1"), (b"vp09", "VP9"), (b"vvc1", "H.266"), (b"zzzz", "unknown FourCC")] {
            let mut tag = vec![0x90];
            tag.extend(code);
            assert!(matches!(video(&b(&tag)), VideoPacket::Refused(r) if r.name == name), "{name}");
        }
        assert!(matches!(video(&b(&[0x96])), VideoPacket::Refused(r) if r.name.contains("multitrack")));
    }
}
