//! The size of a track's picture as its parameters say it: what sizes the
//! encoder of a camera's H.264 transcode (D57, CDC5). H.264 and H.265 are
//! read by `oxrtc-mp4`; Motion JPEG says its size in its frames alone.

use oxrtc_core::{CodecParams, TrackInfo};

use crate::{av1, mpeg4v, mpeg12v};

/// The width and height of the picture `track` carries, for VP8, VP9, AV1,
/// MPEG-4 Visual and MPEG-1/2 video. `None` for another codec, parameters not
/// come yet, ones that do not read, and a zero size.
#[must_use]
pub fn size(track: &TrackInfo) -> Option<(u32, u32)> {
    let (width, height) = match &track.params {
        CodecParams::Vp8 { width, height } | CodecParams::Vp9 { width, height, .. } => (*width, *height),
        CodecParams::Av1 { sequence_header } => {
            let obu = av1::parse_obus(sequence_header).ok()?.into_iter().next()?;
            let header = av1::parse_sequence_header(obu.payload).ok()?;
            (header.max_width, header.max_height)
        }
        CodecParams::Mpeg4Video { config } => {
            let vol = mpeg4v::parse_config(config)?.vol;
            (u32::from(vol.width), u32::from(vol.height))
        }
        CodecParams::Mpeg12Video { sequence_header, .. } => {
            let sequence = mpeg12v::parse_sequence(sequence_header)?;
            (sequence.width, sequence.height)
        }
        _ => return None,
    };
    (width > 0 && height > 0).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use oxrtc_core::{Codec, Subsampling};

    use super::*;

    fn track(codec: Codec, params: CodecParams) -> TrackInfo {
        TrackInfo::video(codec).with_params(params)
    }

    #[test]
    fn every_picture_codec_says_its_size_and_a_cut_one_says_none() {
        let vp8 = track(Codec::Vp8, CodecParams::Vp8 { width: 1280, height: 720 });
        assert_eq!(size(&vp8), Some((1280, 720)));
        let vp9 = track(
            Codec::Vp9,
            CodecParams::Vp9 { profile: 0, bit_depth: 8, subsampling: Subsampling::Yuv420, width: 3840, height: 2160 },
        );
        assert_eq!(size(&vp9), Some((3840, 2160)));
        // The sequence header OBU MediaMTX 1.21.3 serves for a 640x360 clip (WEB1).
        let obu = Bytes::from_static(&[0x0a, 0x0b, 0, 0, 0, 0x0c, 0xc4, 0xff, 0x67, 0x36, 0xbe, 0x40, 0x10]);
        let av1 = |bytes: Bytes| track(Codec::Av1, CodecParams::Av1 { sequence_header: bytes });
        assert_eq!(size(&av1(obu.clone())), Some((640, 360)));
        assert_eq!(size(&av1(obu.slice(..5))), None);
        assert_eq!(size(&av1(Bytes::new())), None);
        assert_eq!(size(&TrackInfo::video(Codec::Jpeg)), None);
        assert_eq!(size(&track(Codec::Vp8, CodecParams::Vp8 { width: 0, height: 720 })), None);
    }
}
