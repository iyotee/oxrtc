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
use str0m::format::{Codec as RtcCodec, CodecConfig, FormatParams, PayloadParams};
use str0m::media::{Frequency, Pt};

/// What str0m calls `codec`, when the core carries it and a peer can send it
/// (the table of `crate::codecs`).
pub(crate) fn rtc_codec(codec: Codec) -> Option<RtcCodec> {
    crate::codecs::rtc_codec(codec)
}

/// The core's codec for what a peer sent, and its kind.
pub(crate) fn track_codec(codec: RtcCodec) -> Option<(Codec, MediaKind)> {
    crate::codecs::peer_codec(codec)
}

/// Which side of the SDP exchange a session is on, for the codecs it lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// It offers: a list a remote server picks from.
    Offer,
    /// It answers: whatever the peer's offer lists that the core carries.
    Answer,
}

/// The payload type of the Opus line (the one browsers use).
const OPUS_PT: u8 = 111;

/// The line of Opus a pulled session lists: stereo and in-band FEC are asked
/// for (`stereo=1;useinbandfec=1`), 10 ms packets at the least.
fn opus_params() -> Option<PayloadParams> {
    let mut config = CodecConfig::empty();
    let format = FormatParams {
        min_p_time: Some(10),
        use_inband_fec: Some(true),
        stereo: Some(true),
        ..FormatParams::default()
    };
    config.add_config(Pt::new_with_value(OPUS_PT), None, RtcCodec::Opus, Frequency::FORTY_EIGHT_KHZ, Some(2), format);
    config.params().first().copied()
}

fn h264_mode(params: &PayloadParams) -> Option<u8> {
    let spec = params.spec();
    (spec.codec == RtcCodec::H264).then_some(spec.format.packetization_mode.unwrap_or(0))
}

/// What str0m enables, made what a pulled session lists (WP2 (1) and (4)):
///
/// - **H.264 in packetization mode 1 first**, every profile the references'
///   cameras answer with (constrained baseline, baseline, main, high), and
///   mode 0 only as the last line, for the camera that cannot do better: the
///   remote picks its first match, so a camera that does mode 1 is never given
///   mode 0, and one that does only mode 0 still has a line;
/// - **the receive feedback of a client**: transport-cc, `nack`, `nack pli`
///   and `ccm fir` stay, `goog-remb` goes (this side sends no estimate; a
///   sender that waits for one would only be misled);
/// - **Opus asking for stereo and in-band FEC**.
///
/// RTX stays a payload type of each video line (retransmissions answer the
/// `NACK`s); RED, ULPFEC, comfort noise and telephone events are not enabled,
/// so they are not listed.
fn tuned(mut config: RtcConfig, role: Role) -> RtcConfig {
    let mut params: Vec<PayloadParams> = config.codec_config().params().to_vec();
    for p in &mut params {
        p.set_fb_remb(false);
        if p.spec().codec == RtcCodec::Opus
            && let Some(opus) = opus_params()
        {
            *p = opus;
        }
    }
    if role == Role::Offer {
        let rank = |p: &PayloadParams| match p.spec().format.profile_level_id {
            Some(0x42e01f) => 0,
            Some(0x42001f) => 1,
            Some(0x4d001f) => 2,
            Some(0x64001f) => 3,
            _ => 4,
        };
        let (mut mode_one, mut mode_zero): (Vec<_>, Vec<_>) =
            params.iter().copied().filter(|p| h264_mode(p).is_some()).partition(|p| h264_mode(p) != Some(0));
        mode_one.sort_by_key(|p| rank(p));
        // One mode-0 line, the constrained baseline: the others are the same
        // picture in the same packets under another profile.
        mode_zero.retain(|p| p.spec().format.profile_level_id == Some(0x42e01f));
        let mut h264 = mode_one.into_iter().chain(mode_zero);
        let mut ordered = Vec::with_capacity(params.len());
        let mut placed = false;
        for p in &params {
            if h264_mode(p).is_none() {
                ordered.push(*p);
            } else if !placed {
                // The H.264 lines go where the first of them was: the
                // preference order of the codecs is the caller's.
                placed = true;
                ordered.extend(h264.by_ref());
            }
        }
        params = ordered;
    }
    *config.codec_config() = CodecConfig::new_from_payload_params(params);
    config
}

/// A config that offers and accepts exactly `codecs`, in the order given:
/// str0m lists payload types in the order they are enabled.
pub(crate) fn config_for(codecs: &[Codec], role: Role) -> RtcConfig {
    let mut config = RtcConfig::new().clear_codecs();
    for codec in codecs {
        config = crate::codecs::enable_plain(config, *codec);
    }
    tuned(config, role)
}

/// The codecs a session that offers nothing in particular (the answerer's
/// role, where the peer's offer decides) accepts: everything the core
/// carries from a WebRTC peer, in the core's preference order.
pub(crate) const ACCEPTED: [Codec; 5] = [Codec::H264, Codec::H265, Codec::Opus, Codec::Pcma, Codec::Pcmu];

/// Whether a WebRTC peer's track of `codec` is taken in (WHIP ingest, a pulled
/// WHEP or `/api/ws` session), or why not: what [`ACCEPTED`] lists.
pub fn accepts(codec: Codec) -> oxrtc_core::Carry {
    if ACCEPTED.contains(&codec) {
        return oxrtc_core::Carry::Yes;
    }
    match crate::codecs::carries(codec) {
        oxrtc_core::Carry::Yes => oxrtc_core::Carry::No("sent to viewers, but not accepted from a peer yet"),
        no => no,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_peer_may_send_is_a_subset_of_what_the_egress_carries() {
        oxrtc_core::carry::assert_every_codec_listed("oxrtc-webrtc (peer in)", accepts);
        for codec in ACCEPTED {
            assert!(crate::codecs::carries(codec).is_yes(), "{codec:?}");
        }
    }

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

    /// The offer's SDP for `media`, as str0m writes it.
    fn offer_sdp(media: &[oxrtc_core::PeerMedia]) -> String {
        use str0m::media::{Direction, MediaKind as Kind};
        let mut rtc = super::super::offer::offer_config(media).unwrap().build(std::time::Instant::now());
        let mut api = rtc.sdp_api();
        for line in media {
            let kind = if line.kind == MediaKind::Video { Kind::Video } else { Kind::Audio };
            api.add_media(kind, Direction::RecvOnly, None, None, None);
        }
        api.apply().unwrap().0.to_sdp_string()
    }

    fn standard_offer() -> String {
        offer_sdp(&[
            oxrtc_core::PeerMedia::recv(MediaKind::Video, vec![Codec::H264, Codec::H265]),
            oxrtc_core::PeerMedia::recv(MediaKind::Audio, vec![Codec::Opus, Codec::Pcma, Codec::Pcmu]),
        ])
    }

    #[test]
    fn the_offer_lists_h264_in_mode_one_first_and_one_mode_zero_line_last() {
        let sdp = standard_offer();
        let video: Vec<&str> =
            sdp.lines().filter(|l| l.starts_with("a=fmtp:") && l.contains("profile-level-id")).collect();
        let modes: Vec<&str> =
            video.iter().map(|l| if l.contains("packetization-mode=1") { "1" } else { "0" }).collect();
        assert_eq!(modes, ["1", "1", "1", "1", "0"], "{video:?}");
        let profiles: Vec<&str> =
            video.iter().filter_map(|l| l.split("profile-level-id=").nth(1)).map(|p| &p[..6]).collect();
        assert_eq!(profiles, ["42e01f", "42001f", "4d001f", "64001f", "42e01f"]);
        assert!(sdp.contains("a=rtpmap:") && sdp.contains("H265/90000"), "H.265 follows when asked");
    }

    #[test]
    fn the_caller_decides_which_codec_comes_first() {
        let sdp = offer_sdp(&[oxrtc_core::PeerMedia::recv(MediaKind::Video, vec![Codec::H265, Codec::H264])]);
        let h265 = sdp.find("H265/90000").unwrap();
        let h264 = sdp.find("H264/90000").unwrap();
        assert!(h265 < h264, "the preference order is the caller's");
    }

    #[test]
    fn the_offer_asks_for_the_feedback_of_a_receiver_and_no_remb() {
        let sdp = standard_offer();
        for wanted in ["a=rtcp-fb:", "transport-cc", "nack pli", "ccm fir", "rtx/90000", "apt="] {
            assert!(sdp.contains(wanted), "{wanted} missing:\n{sdp}");
        }
        assert!(sdp.lines().any(|l| l.ends_with(" nack")), "plain nack");
        for unwanted in ["goog-remb", "red/", "ulpfec", "flexfec", "telephone-event", "CN/"] {
            assert!(!sdp.contains(unwanted), "{unwanted} must not be listed:\n{sdp}");
        }
    }

    #[test]
    fn the_offer_asks_for_stereo_opus_with_in_band_fec_and_the_g711_lines_after_it() {
        let sdp = standard_offer();
        let audio = sdp.split("m=audio").nth(1).unwrap();
        assert!(
            audio.contains("opus/48000/2") && audio.contains("stereo=1") && audio.contains("useinbandfec=1"),
            "{audio}"
        );
        assert!(audio.find("opus").unwrap() < audio.find("PCMA").unwrap());
        assert!(audio.find("PCMA").unwrap() < audio.find("PCMU").unwrap());
        assert!(!audio.contains("a=rtpmap:") || !audio.contains("rtx"), "no retransmission payload for sound");
    }

    #[test]
    fn an_answering_session_keeps_every_h264_mode_a_camera_may_offer() {
        let mut config = config_for(&ACCEPTED, Role::Answer);
        let modes: Vec<u8> =
            config.codec_config().params().iter().filter_map(|p| p.spec().format.packetization_mode).collect();
        assert!(modes.contains(&0) && modes.contains(&1), "{modes:?}");
        assert!(config.codec_config().params().iter().all(|p| !p.fb_remb()));
    }
}
