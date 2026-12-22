//! VP8 (RFC 6386): the frame tag, and the key frame's start code and picture
//! size, which is all a gateway needs to carry the stream: whether a frame is a
//! key frame, whether it is shown, and how large the picture is.
//!
//! A frame starts with a three-byte tag (section 9.1): bit 0 is 0 for a key
//! frame, bits 1 to 3 the version, bit 4 `show_frame`, and bits 5 to 23 the
//! size of the first partition. A key frame then has the start code `9d 01 2a`
//! and two 16-bit words, each a 14-bit size and a 2-bit upscaling hint. The
//! first partition must lie inside the frame: a tag that claims more is refused,
//! which is also what keeps a truncated key frame from being started on.
//!
//! The version is 0 to 3 (the four profiles of the reconstruction and loop
//! filters); 4 to 7 are reserved and refused rather than decoded as version 3
//! the way libvpx does, because no encoder writes them.

use oxrtc_core::{CodecParams, ParamsError};

use crate::vpcc::{CHROMA_420_COLOCATED, VpcC};
use crate::webvideo::VideoError;

/// The RFC 6381 string of VP8 in any browser's `isTypeSupported`.
pub const CODEC_STRING: &str = "vp8";

/// The start code of a key frame.
pub const START_CODE: [u8; 3] = [0x9d, 0x01, 0x2a];

/// The bytes of the tag.
pub const TAG_LEN: usize = 3;

/// The bytes before a key frame's first partition: the tag, the start code and
/// the two size words.
pub const KEY_HEADER_LEN: usize = 10;

/// The tag every frame starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTag {
    /// Whether this is a key frame.
    pub key_frame: bool,
    /// The version (profile), 0 to 3.
    pub version: u8,
    /// Whether the frame is to be displayed (an alternate reference is not).
    pub show_frame: bool,
    /// The size in bytes of the first partition.
    pub first_part_size: u32,
}

/// What a key frame says about the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyHeader {
    /// The width in pixels (14 bits, never 0).
    pub width: u16,
    /// The horizontal upscaling hint: 0 none, 1 by 5/4, 2 by 5/3, 3 by 2.
    pub horizontal_scale: u8,
    /// The height in pixels (14 bits, never 0).
    pub height: u16,
    /// The vertical upscaling hint, as the horizontal one.
    pub vertical_scale: u8,
}

/// A frame's header: the tag and, for a key frame, the picture's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// The tag.
    pub tag: FrameTag,
    /// Present exactly when the tag says key frame.
    pub key: Option<KeyHeader>,
}

impl Frame {
    /// The bytes before the first partition.
    pub fn header_len(&self) -> usize {
        if self.key.is_some() { KEY_HEADER_LEN } else { TAG_LEN }
    }
}

/// Reads the header of the frame at the start of `data`: the tag, and for a key
/// frame the start code and the size.
pub fn parse_frame(data: &[u8]) -> Result<Frame, VideoError> {
    let Some(&[b0, b1, b2]) = data.get(..TAG_LEN) else {
        return Err(VideoError::Truncated);
    };
    let bits = u32::from(b0) | (u32::from(b1) << 8) | (u32::from(b2) << 16);
    let tag = FrameTag {
        key_frame: bits & 1 == 0,
        version: ((bits >> 1) & 0x07) as u8,
        show_frame: (bits >> 4) & 1 == 1,
        first_part_size: bits >> 5,
    };
    if tag.version > 3 {
        return Err(VideoError::Unsupported("VP8 version above 3 is reserved"));
    }
    let key = if tag.key_frame { Some(parse_key(data)?) } else { None };
    let frame = Frame { tag, key };
    let end = frame.header_len().saturating_add(tag.first_part_size as usize);
    if end > data.len() {
        return Err(VideoError::Invalid("VP8 first partition runs past the frame"));
    }
    Ok(frame)
}

fn parse_key(data: &[u8]) -> Result<KeyHeader, VideoError> {
    let Some(&[s0, s1, s2, w0, w1, h0, h1]) = data.get(TAG_LEN..KEY_HEADER_LEN) else {
        return Err(VideoError::Truncated);
    };
    if [s0, s1, s2] != START_CODE {
        return Err(VideoError::Invalid("VP8 key frame without its start code"));
    }
    let (w, h) = (u16::from_le_bytes([w0, w1]), u16::from_le_bytes([h0, h1]));
    let key = KeyHeader {
        width: w & 0x3fff,
        horizontal_scale: (w >> 14) as u8,
        height: h & 0x3fff,
        vertical_scale: (h >> 14) as u8,
    };
    if key.width == 0 || key.height == 0 {
        return Err(VideoError::Invalid("VP8 picture of size zero"));
    }
    Ok(key)
}

/// Whether `data` is a well-formed key frame: the test the keyframe and PLI
/// rules of a session stand on.
pub fn is_key_frame(data: &[u8]) -> bool {
    parse_frame(data).is_ok_and(|f| f.key.is_some())
}

impl KeyHeader {
    /// The parameters of the core's VP8 variant.
    pub fn params(&self) -> Result<CodecParams, ParamsError> {
        CodecParams::vp8(u32::from(self.width), u32::from(self.height))
    }

    /// The `vpcC` of a `vp08` sample entry: the version as the profile, 8-bit
    /// 4:2:0 (VP8 has no other), colour codes "unspecified" (a VP8 stream
    /// carries none), level 0 (there is no level for VP8).
    pub fn vpcc(&self, version: u8) -> VpcC {
        VpcC {
            profile: version.min(3),
            level: 0,
            bit_depth: 8,
            chroma_subsampling: CHROMA_420_COLOCATED,
            full_range: false,
            colour_primaries: 2,
            transfer_characteristics: 2,
            matrix_coefficients: 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key frame of 640x360, version 0, shown, with a first partition of `part` bytes.
    fn key(part: u32, total: usize) -> Vec<u8> {
        let bits = (part << 5) | (1 << 4); // key (bit 0 = 0), version 0, show_frame
        let mut v = vec![bits as u8, (bits >> 8) as u8, (bits >> 16) as u8, 0x9d, 0x01, 0x2a];
        v.extend_from_slice(&640u16.to_le_bytes());
        v.extend_from_slice(&360u16.to_le_bytes());
        v.resize(total, 0);
        v
    }

    #[test]
    fn a_key_frame_gives_its_size_and_flags() {
        let frame = parse_frame(&key(100, 200)).expect("frame");
        assert!(frame.tag.key_frame && frame.tag.show_frame);
        assert_eq!((frame.tag.version, frame.tag.first_part_size), (0, 100));
        let k = frame.key.expect("key header");
        assert_eq!((k.width, k.height, k.horizontal_scale, k.vertical_scale), (640, 360, 0, 0));
        assert_eq!(k.params(), CodecParams::vp8(640, 360));
        assert!(is_key_frame(&key(100, 200)));
    }

    #[test]
    fn the_scaling_bits_are_kept_apart_from_the_size() {
        let mut data = key(4, 20);
        data[6..8].copy_from_slice(&(640u16 | (3 << 14)).to_le_bytes());
        data[8..10].copy_from_slice(&(360u16 | (1 << 14)).to_le_bytes());
        let k = parse_frame(&data).expect("frame").key.expect("key");
        assert_eq!((k.width, k.horizontal_scale, k.height, k.vertical_scale), (640, 3, 360, 1));
    }

    #[test]
    fn an_inter_frame_has_a_tag_and_no_size() {
        // bit 0 = 1 (inter), version 1, show_frame 0, first partition 5 bytes.
        let bits = (5u32 << 5) | (1 << 1) | 1;
        let data = [bits as u8, (bits >> 8) as u8, (bits >> 16) as u8, 1, 2, 3, 4, 5];
        let frame = parse_frame(&data).expect("frame");
        assert_eq!((frame.tag.key_frame, frame.tag.version, frame.tag.show_frame), (false, 1, false));
        assert_eq!((frame.key, frame.header_len()), (None, 3));
        assert!(!is_key_frame(&data));
    }

    #[test]
    fn a_first_partition_past_the_frame_is_refused() {
        assert_eq!(parse_frame(&key(191, 200)), Err(VideoError::Invalid("VP8 first partition runs past the frame")));
        assert!(parse_frame(&key(190, 200)).is_ok());
    }

    #[test]
    fn a_wrong_start_code_a_cut_header_and_an_empty_picture_are_refused() {
        let mut data = key(4, 20);
        data[3] = 0x9c;
        assert!(matches!(parse_frame(&data), Err(VideoError::Invalid(_))));
        assert_eq!(parse_frame(&key(4, 20)[..9]), Err(VideoError::Truncated));
        assert_eq!(parse_frame(&[]), Err(VideoError::Truncated));
        let mut empty = key(4, 20);
        empty[6..8].copy_from_slice(&0u16.to_le_bytes());
        assert!(matches!(parse_frame(&empty), Err(VideoError::Invalid(_))));
    }

    #[test]
    fn a_reserved_version_is_refused() {
        let mut data = key(4, 20);
        data[0] |= 4 << 1; // version 4
        assert!(matches!(parse_frame(&data), Err(VideoError::Unsupported(_))));
    }

    #[test]
    fn the_vpcc_is_eight_bit_420() {
        let k = parse_frame(&key(4, 20)).expect("frame").key.expect("key");
        let boxed = k.vpcc(0).to_box().expect("box");
        assert_eq!(boxed.get(4..8), Some(&b"vpcC"[..]));
        assert_eq!(boxed.get(14), Some(&0x82));
        assert_eq!(CODEC_STRING, "vp8");
    }
}
