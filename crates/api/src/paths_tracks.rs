//! A stream's tracks as MediaMTX 1.21.3 describes them in `tracks` (the
//! codec labels) and `tracks2` (`codec` and `codecProps`), N-PATHS-REGEX PA1.
//!
//! Read from `internal/formatlabel/formatlabel.go` and
//! `internal/defs/api_path_track_codec_props.go`, and held to a path of each
//! codec recorded from the 1.21.3 binary (`scripts/paths_golden_diff.py`).
//! The rules that differ from what a reader would expect, all MediaMTX's:
//! a video track whose SPS has not come has `width` 0, `height` 0 and empty
//! `profile` and `level` (not `null`); an H.264 profile it has no name for
//! is the number (`Constrained Baseline` is `Baseline`: the name follows
//! `profile_idc` alone); `level` is `level_idc / 10` and, when the rest is
//! not 0, a dot and the rest (level 1b is `0.9`); an H.265 level is
//! `general_level_idc / 30`, one decimal unless it is a whole number; AV1's
//! `width` and `height` are always 0; a codec MediaMTX shows nothing of
//! (Motion JPEG, VP8, FLAC, G.722...) has `null`.

use oxrtc_core::bits::BitReader;
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use crate::paths_json::{
    AudioProps, Av1Props, CodecProps, G711Props, LpcmProps, OpusProps, PathTrack, VideoProps, Vp9Props,
};

/// MediaMTX's label of a codec (`formatlabel.FormatToLabel`).
pub(crate) fn label(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "H264",
        Codec::H265 => "H265",
        Codec::Jpeg => "M-JPEG",
        Codec::Opus => "Opus",
        Codec::Pcma | Codec::Pcmu => "G711",
        Codec::Aac => "MPEG-4 Audio",
        Codec::L8 | Codec::L16 | Codec::L24 => "LPCM",
        Codec::Vp8 => "VP8",
        Codec::Vp9 => "VP9",
        Codec::Av1 => "AV1",
        Codec::Mpeg4Video => "MPEG-4 Video",
        Codec::Mpeg12Video => "MPEG-1/2 Video",
        Codec::G722 => "G722",
        Codec::G726 => "G726",
        Codec::MpegAudio => "MPEG-1/2 Audio",
        Codec::Ac3 => "AC3",
        // MediaMTX has no E-AC-3: it relays one as a generic format.
        Codec::Eac3 => "E-AC3",
        Codec::Flac => "FLAC",
        Codec::Klv => "KLV",
        _ => "Generic",
    }
}

/// One track of the stream.
pub(crate) fn track(info: &TrackInfo) -> PathTrack {
    PathTrack { codec: label(info.codec).to_owned(), codec_props: props(info) }
}

fn props(track: &TrackInfo) -> Option<CodecProps> {
    let rate = track.sample_rate().unwrap_or(track.clock_rate);
    let channels = u32::from(track.channels);
    match (track.codec, &track.params) {
        (Codec::H264, params) => Some(CodecProps::Video(h264(track, params))),
        (Codec::H265, params) => Some(CodecProps::Video(h265(track, params))),
        (Codec::Av1, CodecParams::Av1 { sequence_header }) => Some(CodecProps::Av1(av1(sequence_header))),
        (Codec::Av1, _) => Some(CodecProps::Av1(Av1Props { width: 0, height: 0, profile: 0, level: 0, tier: 0 })),
        (Codec::Vp9, CodecParams::Vp9 { profile, .. }) => {
            Some(CodecProps::Vp9(Vp9Props { profile: u32::from(*profile) }))
        }
        (Codec::Vp9, _) => Some(CodecProps::Vp9(Vp9Props { profile: 0 })),
        (Codec::Opus, _) => Some(CodecProps::Opus(OpusProps { channel_count: channels })),
        (Codec::Aac | Codec::Ac3, _) => {
            Some(CodecProps::Audio(AudioProps { sample_rate: rate, channel_count: channels }))
        }
        (Codec::Pcma | Codec::Pcmu, _) => Some(CodecProps::G711(G711Props {
            mu_law: track.codec == Codec::Pcmu,
            sample_rate: rate,
            channel_count: channels,
        })),
        (Codec::L8 | Codec::L16 | Codec::L24, _) => Some(CodecProps::Lpcm(LpcmProps {
            bit_depth: match track.codec {
                Codec::L8 => 8,
                Codec::L16 => 16,
                _ => 24,
            },
            sample_rate: rate,
            channel_count: channels,
        })),
        _ => None,
    }
}

fn h264(track: &TrackInfo, params: &CodecParams) -> VideoProps {
    let (width, height) = oxrtc_mp4::picture_size(track).unwrap_or((0, 0));
    let (profile, level) = match params {
        // The SPS NAL unit: its header byte, then profile_idc, the constraint
        // flags and level_idc.
        CodecParams::H264 { sps, .. } => match (sps.get(1), sps.get(3)) {
            (Some(profile), Some(level)) if width != 0 => (h264_profile(*profile), h264_level(*level)),
            _ => (String::new(), String::new()),
        },
        _ => (String::new(), String::new()),
    };
    VideoProps { width, height, profile, level }
}

/// `h264ProfileString`.
fn h264_profile(idc: u8) -> String {
    match idc {
        66 => "Baseline".to_owned(),
        77 => "Main".to_owned(),
        88 => "Extended".to_owned(),
        100 => "High".to_owned(),
        110 => "High 10".to_owned(),
        122 => "High 4:2:2".to_owned(),
        244 => "High 4:4:4 Predictive".to_owned(),
        other => other.to_string(),
    }
}

/// `h264LevelString`.
fn h264_level(idc: u8) -> String {
    let (major, minor) = (idc / 10, idc % 10);
    if minor == 0 { major.to_string() } else { format!("{major}.{minor}") }
}

fn h265(track: &TrackInfo, params: &CodecParams) -> VideoProps {
    let (width, height) = oxrtc_mp4::picture_size(track).unwrap_or((0, 0));
    let (profile, level) = match params {
        CodecParams::H265 { sps, .. } => match oxrtc_core::h265::sps_profile_tier_level(sps) {
            Some(ptl) if width != 0 => (h265_profile(ptl.profile), h265_level(ptl.level)),
            _ => (String::new(), String::new()),
        },
        _ => (String::new(), String::new()),
    };
    VideoProps { width, height, profile, level }
}

/// `h265ProfileString`.
fn h265_profile(idc: u8) -> String {
    match idc {
        1 => "Main".to_owned(),
        2 => "Main 10".to_owned(),
        3 => "Main Still Picture".to_owned(),
        4 => "Range Extensions".to_owned(),
        5 => "High Throughput".to_owned(),
        6 => "Multiview Main".to_owned(),
        7 => "Scalable Main".to_owned(),
        8 => "3D Main".to_owned(),
        9 => "Screen Content Coding Extensions".to_owned(),
        10 => "Scalable Range Extensions".to_owned(),
        other => other.to_string(),
    }
}

/// `h265LevelString`: 30 times the level, a whole number without its decimal.
fn h265_level(idc: u8) -> String {
    if idc.is_multiple_of(30) { (idc / 30).to_string() } else { format!("{:.1}", f64::from(idc) / 30.0) }
}

/// The profile, level and tier of an AV1 sequence header OBU (header byte
/// included), the three MediaMTX takes from the SDP's `profile`, `level-idx`
/// and `tier`; zeros when the header does not say (a stream with timing
/// information, which MediaMTX would not either, or one too short).
fn av1(obu: &[u8]) -> Av1Props {
    let zero = Av1Props { width: 0, height: 0, profile: 0, level: 0, tier: 0 };
    let Some(&head) = obu.first() else { return zero };
    // obu_header: forbidden, type (4), extension flag, has_size flag, reserved.
    let mut at = 1 + usize::from(head & 0b100 != 0);
    if head & 0b10 != 0 {
        // obu_size, LEB128: at most 8 bytes.
        let Some(rest) = obu.get(at..) else { return zero };
        let Some(length) = rest.iter().take(8).position(|b| b & 0x80 == 0) else { return zero };
        at += length + 1;
    }
    let Some(body) = obu.get(at..) else { return zero };
    let mut bits = BitReader::new(body);
    let read = |bits: &mut BitReader<'_>| -> Option<Av1Props> {
        let profile = u32::from(bits.u8(3).ok()?);
        bits.skip(1).ok()?; // still_picture
        let reduced = bits.bit().ok()?;
        let (level, tier) = if reduced {
            (u32::from(bits.u8(5).ok()?), 0)
        } else {
            if bits.bit().ok()? {
                return None; // timing_info_present_flag: not read here
            }
            bits.skip(1).ok()?; // initial_display_delay_present_flag
            bits.skip(5).ok()?; // operating_points_cnt_minus_1
            bits.skip(12).ok()?; // operating_point_idc[0]
            let level = u32::from(bits.u8(5).ok()?);
            (level, if level > 7 { u32::from(bits.bit().ok()?) } else { 0 })
        };
        Some(Av1Props { width: 0, height: 0, profile, level, tier })
    };
    read(&mut bits).unwrap_or(zero)
}

#[cfg(test)]
#[path = "paths_tracks_tests.rs"]
mod tests;
