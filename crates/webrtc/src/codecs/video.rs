//! H.264 and H.265 on WebRTC.

use oxrtc_core::Codec;
use str0m::format::Codec as RtcCodec;
use str0m::media::Pt;

use super::Row;

/// str0m's own payload types for H.265 and its retransmissions (the answer
/// takes the offer's numbers).
const H265_PT: u8 = 102;
const H265_RTX_PT: u8 = 103;

pub(super) const ROWS: &[Row] = &[
    Row {
        codec: Codec::H264,
        rtc: RtcCodec::H264,
        sendable: |_| true,
        offered: |_| true,
        enable: |config| config.enable_h264(true),
        answer: None,
        mic: false,
    },
    Row {
        codec: Codec::H265,
        rtc: RtcCodec::H265,
        sendable: |_| true,
        offered: |_| true,
        // The camera's own profile, tier and level, so that str0m
        // matches the offer's payload type of that profile (Main 10
        // is not Main) and the answer names what is sent; the
        // offer's own when none of its types takes the camera's
        // (`hevc::answered`).
        enable: |config| config.enable_h265(true),
        mic: false,
        answer: Some(|mut config, enabling| {
            match crate::hevc::answered(
                enabling.tracks.iter().find_map(oxrtc_core::h265_receiver::camera_of).as_ref(),
                &enabling.offered.receivers.h265,
            ) {
                Some(own) => {
                    let (pt, rtx) = (Pt::new_with_value(H265_PT), Some(Pt::new_with_value(H265_RTX_PT)));
                    config.codec_config().add_h265(pt, rtx, own.profile, own.tier, own.level);
                    config
                }
                None => config.enable_h265(true),
            }
        }),
    },
];
