//! The codec table of a pulled session: the one place where the core's
//! [`Codec`] and str0m's are matched, so that a codec the engine gains later
//! (F30's VP8, VP9, AV1 and G.722, WP8) is one line here and nothing else.
//!
//! Only codecs the core carries are offered; RTX, RED, FEC, comfort noise and
//! telephone events are never tracks (go2rtc's `SkipNonMediaCodecs` does the
//! same) - they are not in [`track_codec`]'s answer, so a frame of them is
//! not published.

use oxrtc_core::{Codec, MediaKind};
use str0m::RtcConfig;
use str0m::format::Codec as RtcCodec;

/// What str0m calls `codec`, when the core carries it and a peer can send it.
pub(crate) fn rtc_codec(codec: Codec) -> Option<RtcCodec> {
    Some(match codec {
        Codec::H264 => RtcCodec::H264,
        Codec::H265 => RtcCodec::H265,
        Codec::Opus => RtcCodec::Opus,
        Codec::Pcma => RtcCodec::PCMA,
        Codec::Pcmu => RtcCodec::PCMU,
        // Named by F30 CDC1; a WebRTC peer carries them from the step of the lane that owns each (WEB8, AUD).
        Codec::Jpeg
        | Codec::Aac
        | Codec::L16
        | Codec::Vp8
        | Codec::Vp9
        | Codec::Av1
        | Codec::Mpeg4Video
        | Codec::Mpeg12Video
        | Codec::G722
        | Codec::G726
        | Codec::MpegAudio
        | Codec::Ac3
        | Codec::Eac3
        | Codec::Flac
        | Codec::L8
        | Codec::L24
        | Codec::Klv
        | Codec::PassVideo
        | Codec::PassAudio
        | Codec::PassData => return None,
    })
}

/// The core's codec for what a peer sent, and its kind.
pub(crate) fn track_codec(codec: RtcCodec) -> Option<(Codec, MediaKind)> {
    Some(match codec {
        RtcCodec::H264 => (Codec::H264, MediaKind::Video),
        RtcCodec::H265 => (Codec::H265, MediaKind::Video),
        RtcCodec::Opus => (Codec::Opus, MediaKind::Audio),
        RtcCodec::PCMA => (Codec::Pcma, MediaKind::Audio),
        RtcCodec::PCMU => (Codec::Pcmu, MediaKind::Audio),
        _ => return None,
    })
}

/// A config that offers and accepts exactly `codecs`, in the order given:
/// str0m lists payload types in the order they are enabled.
pub(crate) fn config_for(codecs: &[Codec]) -> RtcConfig {
    let mut config = RtcConfig::new().clear_codecs();
    for codec in codecs {
        config = match codec {
            Codec::H264 => config.enable_h264(true),
            Codec::H265 => config.enable_h265(true),
            Codec::Opus => config.enable_opus(true, false),
            Codec::Pcma => config.enable_pcma(true, false),
            Codec::Pcmu => config.enable_pcmu(true, false),
            Codec::Jpeg
            | Codec::Aac
            | Codec::L16
            | Codec::Vp8
            | Codec::Vp9
            | Codec::Av1
            | Codec::Mpeg4Video
            | Codec::Mpeg12Video
            | Codec::G722
            | Codec::G726
            | Codec::MpegAudio
            | Codec::Ac3
            | Codec::Eac3
            | Codec::Flac
            | Codec::L8
            | Codec::L24
            | Codec::Klv
            | Codec::PassVideo
            | Codec::PassAudio
            | Codec::PassData => config,
        };
    }
    config
}

/// The codecs a session that offers nothing in particular (the answerer's
/// role, where the peer's offer decides) accepts: everything the core
/// carries from a WebRTC peer, in the core's preference order.
pub(crate) const ACCEPTED: [Codec; 5] = [Codec::H264, Codec::H265, Codec::Opus, Codec::Pcma, Codec::Pcmu];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_a_peer_can_send_round_trips_and_the_rest_is_not_a_track() {
        for codec in ACCEPTED {
            let rtc = rtc_codec(codec).unwrap();
            assert_eq!(track_codec(rtc).map(|(c, _)| c), Some(codec));
        }
        assert!(rtc_codec(Codec::Jpeg).is_none() && rtc_codec(Codec::Aac).is_none());
        for skipped in [RtcCodec::Rtx, RtcCodec::Vp8, RtcCodec::Vp9, RtcCodec::Av1] {
            assert!(track_codec(skipped).is_none(), "{skipped:?}");
        }
    }
}
