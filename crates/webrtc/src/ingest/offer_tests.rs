use std::time::Instant;

use str0m::RtcConfig;

use super::*;

/// An offer as a publisher makes it, from a str0m client: one line a kind and direction.
pub(crate) fn offer_of(config: RtcConfig, lines: &[(RtcKind, Direction)]) -> SdpOffer {
    let mut rtc = config.build(Instant::now());
    let mut api = rtc.sdp_api();
    for (kind, direction) in lines {
        api.add_media(*kind, *direction, Some("stream".into()), Some("track".into()), None);
    }
    let (offer, _pending) = api.apply().unwrap();
    SdpOffer::from_sdp_string(&offer.to_sdp_string()).unwrap()
}

fn everything() -> RtcConfig {
    RtcConfig::new()
        .clear_codecs()
        .enable_vp8(true)
        .enable_h264(true)
        .enable_h265(true)
        .enable_opus(true, false)
        .enable_pcma(true, false)
}

const SEND: Direction = Direction::SendOnly;

#[test]
fn a_camera_offer_is_read_line_by_line_in_this_servers_order() {
    let offer = offer_of(everything(), &[(RtcKind::Video, SEND), (RtcKind::Audio, SEND)]);
    let read = read(&offer);
    assert_eq!(read.lines.len(), 2);
    assert_eq!(read.lines[0].kind, MediaKind::Video);
    // VP8 is listed first by the offer and is not received: H.264 then H.265, this server's order.
    assert_eq!(read.lines[0].codecs, vec![Codec::H264, Codec::H265]);
    assert_eq!(read.lines[1].codecs, vec![Codec::Opus, Codec::Pcma]);
    assert!(read.refused.is_empty() && read.usable());
    assert_eq!(read.videos(), vec![read.lines[0].mid]);
    assert!(read.named.contains(&"video:VP8".to_owned()), "{:?}", read.named);
}

#[test]
fn a_line_that_does_not_send_is_refused_and_one_that_sends_both_ways_is_taken() {
    let offer = offer_of(
        everything(),
        &[
            (RtcKind::Video, Direction::RecvOnly),
            (RtcKind::Audio, Direction::SendRecv),
            (RtcKind::Video, Direction::Inactive),
        ],
    );
    let read = read(&offer);
    assert_eq!(read.refused, vec![0, 2]);
    assert_eq!(read.lines.len(), 1);
    assert_eq!(read.lines[0].kind, MediaKind::Audio);
}

#[test]
fn a_line_with_no_codec_this_server_receives_is_refused_and_named_in_the_mismatch() {
    let config = RtcConfig::new().clear_codecs().enable_vp8(true).enable_vp9(true);
    let read = read(&offer_of(config, &[(RtcKind::Video, SEND)]));
    assert!(!read.usable());
    assert_eq!(read.refused, vec![0]);
    let reason = read.mismatch();
    assert!(reason.starts_with("codecs not matched: video:VP8, video:VP9 => "), "{reason}");
    assert!(reason.contains("H264") || reason.contains("h264") || reason.contains("H.264"), "{reason}");
}

#[test]
fn an_offer_with_no_line_that_sends_says_so() {
    let read = read(&offer_of(everything(), &[(RtcKind::Audio, Direction::RecvOnly)]));
    assert!(!read.usable());
    assert!(read.mismatch().starts_with("no line of the offer sends"), "{}", read.mismatch());
}

#[test]
fn media_lines_are_counted_before_parsing() {
    assert_eq!(media_lines("v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\n"), 2);
    assert_eq!(media_lines("not sdp"), 0);
}
