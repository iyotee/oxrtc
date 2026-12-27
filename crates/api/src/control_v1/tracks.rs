//! A stream's tracks as `GET /api/v1/streams` shows them: what MediaMTX's
//! `tracks2` carries (`codec` and its `codecProps`: `width`, `height`,
//! `profile`, `level` for video, `sampleRate`, `channelCount` for sound),
//! measured on 1.21.3 with a 640x360 H.264 publisher: `{"codec":"H264",
//! "codecProps":{"width":640,"height":360,"profile":"Baseline","level":"3"}}`;
//! here in `snake_case`, flat, and with the RFC 6381 codec string a player
//! asks for beside it.

use oxrtc_core::{Codec, CodecParams, MediaKind, TrackInfo};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(super) struct TrackItem {
    kind: &'static str,
    codec: &'static str,
    /// RFC 6381 (`avc1.64001f`, `mp4a.40.2`), when the track's configuration
    /// has come.
    #[serde(skip_serializing_if = "Option::is_none")]
    codec_string: Option<String>,
    clock_rate: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
    /// H.264 only: MediaMTX's names (`Baseline`, `Main`, `High`...).
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<&'static str>,
    /// H.264 only, as MediaMTX writes it (`3`, `3.1`, `4.2`).
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channels: Option<u16>,
}

pub(super) fn item(track: &TrackInfo) -> TrackItem {
    let audio = track.kind == MediaKind::Audio;
    let size = oxrtc_mp4::picture_size(track);
    let (profile, level) = match (&track.codec, &track.params) {
        (Codec::H264, CodecParams::H264 { sps, .. }) => h264_profile_and_level(sps),
        _ => (None, None),
    };
    TrackItem {
        kind: track.kind.as_str(),
        codec: track.codec.as_str(),
        codec_string: oxrtc_mp4::codec_string(track).ok(),
        clock_rate: track.clock_rate,
        width: size.map(|s| s.0),
        height: size.map(|s| s.1),
        profile,
        level,
        sample_rate: audio.then_some(track.clock_rate).filter(|r| *r != 0),
        channels: audio.then_some(track.channels).filter(|c| *c != 0),
    }
}

/// An SPS NAL's `profile_idc` and `level_idc` (bytes 1 and 3, after the NAL
/// header) as MediaMTX names them.
fn h264_profile_and_level(sps: &[u8]) -> (Option<&'static str>, Option<String>) {
    let (Some(profile), Some(constraints), Some(level)) = (sps.get(1), sps.get(2), sps.get(3)) else {
        return (None, None);
    };
    let name = match profile {
        66 if constraints & 0x40 != 0 => "Constrained Baseline",
        66 => "Baseline",
        77 => "Main",
        88 => "Extended",
        100 => "High",
        110 => "High 10",
        122 => "High 4:2:2",
        244 => "High 4:4:4 Predictive",
        44 => "CAVLC 4:4:4 Intra",
        _ => return (None, Some(level_text(*level, *constraints))),
    };
    (Some(name), Some(level_text(*level, *constraints)))
}

/// `level_idc` 31 is level 3.1, 30 is 3, 9 (or 11 with constraint_set3) 1b.
fn level_text(level: u8, constraints: u8) -> String {
    if level == 9 || (level == 11 && constraints & 0x10 != 0) {
        return "1b".to_owned();
    }
    if level.is_multiple_of(10) { (level / 10).to_string() } else { format!("{}.{}", level / 10, level % 10) }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use super::*;

    fn hex(text: &str) -> Bytes {
        Bytes::from(
            (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect::<Vec<u8>>(),
        )
    }

    /// A real libx264 SPS (FFmpeg 8.0.1): the profile and level as the
    /// MediaMTX probe of 2026-12-14 names them for its own libx264 stream
    /// (`Baseline`, level `3`: its `codecProps`), here a 1080p Main level 4.
    fn track(sps: &str) -> TrackInfo {
        TrackInfo::video(Codec::H264)
            .with_params(CodecParams::H264 { sps: hex(sps), pps: Bytes::from_static(&[0x68, 0xce, 0x3c, 0x80]) })
    }

    #[test]
    fn a_video_track_names_its_size_profile_and_level_as_mediamtx_does() {
        let json = serde_json::to_value(item(&track("674d4028eca03c0113f2e022000003000200000300641e30632c"))).unwrap();
        assert_eq!(json["kind"], "video");
        assert_eq!(json["codec"], "h264");
        assert_eq!((json["width"].as_u64(), json["height"].as_u64()), (Some(1920), Some(1080)), "{json}");
        assert_eq!((&json["profile"], &json["level"]), (&"Main".into(), &"4".into()));
        assert_eq!(json["codec_string"], "avc1.4d4028");
        assert!(json.get("sample_rate").is_none() && json.get("channels").is_none());
        let small = serde_json::to_value(item(&track("6742c00dd90141fb011000000300100000030320f142a480"))).unwrap();
        assert_eq!((&small["profile"], &small["level"]), (&"Constrained Baseline".into(), &"1.3".into()));
        assert_eq!((small["width"].as_u64(), small["height"].as_u64()), (Some(320), Some(240)));
    }

    #[test]
    fn levels_are_written_as_numbers_with_a_dot_and_1b_apart() {
        assert_eq!(level_text(30, 0), "3");
        assert_eq!(level_text(31, 0), "3.1");
        assert_eq!(level_text(42, 0), "4.2");
        assert_eq!(level_text(9, 0), "1b");
        assert_eq!(level_text(11, 0x10), "1b");
        assert_eq!(level_text(11, 0), "1.1");
    }

    #[test]
    fn a_track_with_no_configuration_has_no_size_and_a_short_sps_none() {
        let json = serde_json::to_value(item(&TrackInfo::video(Codec::H264))).unwrap();
        assert!(json.get("width").is_none() && json.get("profile").is_none(), "{json}");
        assert_eq!(h264_profile_and_level(&[0x67, 0x42]), (None, None));
    }

    #[test]
    fn a_sound_track_carries_its_rate_and_channels() {
        let json = serde_json::to_value(item(&TrackInfo::audio(Codec::Opus, 48_000, 2))).unwrap();
        assert_eq!((json["sample_rate"].as_u64(), json["channels"].as_u64()), (Some(48_000), Some(2)));
    }
}
