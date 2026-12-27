//! Opus and G.711 on WebRTC.

use oxrtc_core::Codec;
use str0m::format::Codec as RtcCodec;

use super::Row;

pub(super) const ROWS: &[Row] = &[
    Row {
        codec: Codec::Opus,
        rtc: RtcCodec::Opus,
        sendable: |_| true,
        offered: |_| true,
        enable: |config| config.enable_opus(true, false),
        answer: None,
        mic: true,
    },
    Row {
        codec: Codec::Pcma,
        rtc: RtcCodec::PCMA,
        sendable: |track| track.clock_rate == 8000,
        offered: |clock| clock == 8000,
        enable: |config| config.enable_pcma(true, false),
        answer: None,
        mic: true,
    },
    Row {
        codec: Codec::Pcmu,
        rtc: RtcCodec::PCMU,
        sendable: |track| track.clock_rate == 8000,
        offered: |clock| clock == 8000,
        enable: |config| config.enable_pcmu(true, false),
        answer: None,
        mic: true,
    },
];
