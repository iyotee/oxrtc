//! The name `/api/streams` gives a track's codec in `codec_name` (F30 CDC3):
//! FFmpeg's, as go2rtc's `Codec.MarshalJSON` writes it (`pkg/core/codec.go`
//! `FFmpegCodecName`: `hevc`, `mjpeg`, `pcm_alaw`, `pcm_mulaw`, `pcm_s16be`,
//! `vp8`, `vp9`, `av1`, `flac`, `mp3`), extended with FFmpeg's own names for
//! the codecs go2rtc does not know (what `ffprobe` prints for the same
//! stream: `mpeg4`, `mpeg1video`, `mpeg2video`, `mp2`, `ac3`, `eac3`, `g722`,
//! `adpcm_g726`, `adpcm_g726le`, `pcm_u8`, `pcm_s24be`, `klv`).
//!
//! The `medias` lines keep the `rtpmap` form (`video, recvonly, VP9`):
//! [`crate::codecs::sdp_name`].

use oxrtc_core::{Codec, CodecParams, G726Packing, TrackInfo};

/// FFmpeg's name of `track`'s codec. A name a track's parameters decide (MPEG-1
/// against MPEG-2 video, the MPEG audio layer, G.726's packing, a pass-through
/// track's encoding) is read from them; without them the common one is named.
pub(crate) fn ffmpeg_name(track: &TrackInfo) -> String {
    let name = match track.codec {
        Codec::H264 => "h264",
        Codec::H265 => "hevc",
        Codec::Jpeg => "mjpeg",
        Codec::Opus => "opus",
        Codec::Pcma => "pcm_alaw",
        Codec::Pcmu => "pcm_mulaw",
        Codec::Aac => "aac",
        Codec::L16 => "pcm_s16be",
        Codec::Vp8 => "vp8",
        Codec::Vp9 => "vp9",
        Codec::Av1 => "av1",
        Codec::Mpeg4Video => "mpeg4",
        Codec::Mpeg12Video => match track.params {
            CodecParams::Mpeg12Video { mpeg2: false, .. } => "mpeg1video",
            _ => "mpeg2video",
        },
        Codec::G722 => "g722",
        Codec::G726 => match track.params {
            // FFmpeg's `g726` is the AAL2 packing, `g726le` the one RFC 3551 names.
            CodecParams::G726 { packing: G726Packing::Rfc3551, .. } => "adpcm_g726le",
            _ => "adpcm_g726",
        },
        Codec::MpegAudio => match track.params {
            CodecParams::MpegAudio { layer: 1, .. } => "mp1",
            CodecParams::MpegAudio { layer: 2, .. } => "mp2",
            _ => "mp3",
        },
        Codec::Ac3 => "ac3",
        Codec::Eac3 => "eac3",
        Codec::Flac => "flac",
        Codec::L8 => "pcm_u8",
        Codec::L24 => "pcm_s24be",
        Codec::Klv => "klv",
        Codec::PassVideo | Codec::PassAudio | Codec::PassData => {
            return match &track.params {
                CodecParams::Pass { encoding, .. } => encoding.to_ascii_lowercase(),
                _ => track.codec.as_str().to_owned(),
            };
        }
    };
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    fn named(codec: Codec) -> String {
        let track = match codec.kind() {
            oxrtc_core::MediaKind::Video => TrackInfo::video(codec),
            oxrtc_core::MediaKind::Audio => TrackInfo::audio(codec, 48_000, 2),
            oxrtc_core::MediaKind::Data => TrackInfo::data(codec),
        };
        ffmpeg_name(&track)
    }

    #[test]
    fn go2rtcs_names_are_kept() {
        for (codec, name) in [
            (Codec::H264, "h264"),
            (Codec::H265, "hevc"),
            (Codec::Jpeg, "mjpeg"),
            (Codec::Pcma, "pcm_alaw"),
            (Codec::Pcmu, "pcm_mulaw"),
            (Codec::L16, "pcm_s16be"),
            (Codec::Aac, "aac"),
            (Codec::Opus, "opus"),
            (Codec::Vp8, "vp8"),
            (Codec::Vp9, "vp9"),
            (Codec::Av1, "av1"),
            (Codec::Flac, "flac"),
        ] {
            assert_eq!(named(codec), name, "{codec:?}");
        }
    }

    #[test]
    fn the_others_are_the_names_ffprobe_prints() {
        for (codec, name) in [
            (Codec::Mpeg4Video, "mpeg4"),
            (Codec::G722, "g722"),
            (Codec::Ac3, "ac3"),
            (Codec::Eac3, "eac3"),
            (Codec::L8, "pcm_u8"),
            (Codec::L24, "pcm_s24be"),
            (Codec::Klv, "klv"),
            (Codec::MpegAudio, "mp3"),
            (Codec::Mpeg12Video, "mpeg2video"),
            (Codec::G726, "adpcm_g726"),
        ] {
            assert_eq!(named(codec), name, "{codec:?}");
        }
    }

    #[test]
    fn a_tracks_parameters_decide_what_the_codec_alone_cannot() {
        let mut track = TrackInfo::video(Codec::Mpeg12Video);
        track.params = CodecParams::mpeg12_video(Bytes::from_static(&[0, 0, 1, 0xB3]), false).unwrap();
        assert_eq!(ffmpeg_name(&track), "mpeg1video");
        let mut track = TrackInfo::audio(Codec::G726, 8000, 1);
        track.params = CodecParams::g726(4, G726Packing::Rfc3551).unwrap();
        assert_eq!(ffmpeg_name(&track), "adpcm_g726le");
        let mut track = TrackInfo::audio(Codec::MpegAudio, 44_100, 2);
        track.params = CodecParams::mpeg_audio(2, false, 44_100).unwrap();
        assert_eq!(ffmpeg_name(&track), "mp2");
        let mut track = TrackInfo::video(Codec::PassVideo);
        track.params = CodecParams::pass("X-Proprietary", "a=1", 96).unwrap();
        assert_eq!(ffmpeg_name(&track), "x-proprietary");
    }

    #[test]
    fn every_codec_has_a_name() {
        for codec in Codec::ALL {
            assert!(!named(codec).is_empty(), "{codec:?}");
        }
    }
}
