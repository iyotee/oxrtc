#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! The envelope and the SDP repair of a Creality printer, without a socket.

use base64::Engine;

use super::*;

/// What a printer's browser stack sends: the first codec's `rtpmap` and `fmtp`,
/// then a second `fmtp` of the same codec with `x-google` keys.
const PRINTER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE 0\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\nc=IN IP4 0.0.0.0\r\na=mid:0\r\na=sendonly\r\n\
a=rtpmap:96 VP8/90000\r\na=rtcp-fb:96 nack\r\na=fmtp:96 x-google-start-bitrate=800\r\n\
a=rtpmap:97 H264/90000\r\na=rtcp-fb:97 nack\r\na=fmtp:97 packetization-mode=1;profile-level-id=42e01f\r\n\
a=fmtp:97 x-google-min-bitrate=300\r\na=ssrc:1 cname:x\r\n";

fn encoded(json: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(json)
}

#[test]
fn the_offer_is_the_base64_of_the_json_go2rtc_writes() {
    let body = offer_body("v=0\r\ns=-\r\n");
    let json = base64::engine::general_purpose::STANDARD.decode(body).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(value["type"], "offer");
    assert_eq!(value["sdp"], "v=0\r\ns=-\r\n");
    assert_eq!(value.as_object().unwrap().len(), 2);
}

#[test]
fn the_answer_is_read_from_base64_json_padded_or_not_and_from_the_two_unwrapped_forms() {
    let json = r#"{"type":"answer","sdp":"v=0\r\ns=-\r\n"}"#;
    let padded = encoded(json);
    for body in [
        padded.clone(),
        format!("  {padded}\r\n"),
        padded.trim_end_matches('=').to_owned(),
        base64::engine::general_purpose::URL_SAFE.encode(json),
        json.to_owned(),
        "v=0\r\ns=-\r\n".to_owned(),
    ] {
        assert_eq!(answer_sdp(body.as_bytes()).unwrap(), "v=0\r\ns=-\r\n", "{body:?}");
    }
}

#[test]
fn an_answer_that_is_not_one_is_a_protocol_error_that_quotes_nothing() {
    let cases: [&[u8]; 8] = [
        b"",
        b"   ",
        b"@@@@",
        &[0xff, 0xfe, 0x00],
        encoded("not json").as_bytes().to_vec().leak(),
        encoded(r#"{"type":"answer"}"#).as_bytes().to_vec().leak(),
        encoded(r#"{"sdp":42}"#).as_bytes().to_vec().leak(),
        encoded(r#"{"sdp":"hello"}"#).as_bytes().to_vec().leak(),
    ];
    for body in cases {
        let error = answer_sdp(body).unwrap_err();
        assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
        assert!(!error.to_string().contains("hello"), "{error}");
    }
}

#[test]
fn the_bounds_are_the_envelopes_and_the_engines() {
    assert!(answer_sdp(&vec![b'A'; MAX_ENVELOPE_BYTES + 1]).is_err());
    let at = format!("v=0\r\n{}", "a".repeat(MAX_SDP_BYTES - 5));
    assert_eq!(at.len(), MAX_SDP_BYTES);
    assert!(answer_sdp(at.as_bytes()).is_ok());
    assert!(answer_sdp(format!("{at}b").as_bytes()).is_err());
}

#[test]
fn the_first_codec_goes_with_its_attributes_and_so_does_every_x_google_line() {
    let repaired = repair(PRINTER).unwrap();
    assert_eq!(repaired.skipped.as_deref(), Some("96"));
    assert_eq!(repaired.removed, 4, "rtpmap, rtcp-fb and fmtp of 96, and the x-google fmtp of 97");
    assert!(repaired.sdp.contains("m=video 9 UDP/TLS/RTP/SAVPF 97\r\n"));
    assert!(repaired.sdp.contains("a=rtpmap:97 H264/90000\r\n"));
    assert!(repaired.sdp.contains("a=fmtp:97 packetization-mode=1;profile-level-id=42e01f\r\n"));
    assert!(repaired.sdp.contains("a=rtcp-fb:97 nack\r\n"));
    assert!(repaired.sdp.contains("a=ssrc:1 cname:x\r\n"));
    for gone in ["VP8", "x-google", "a=rtcp-fb:96", "a=fmtp:96"] {
        assert!(!repaired.sdp.contains(gone), "{gone}");
    }
    assert!(repaired.sdp.starts_with("v=0\r\no=- 1 2"), "the head is untouched");
}

#[test]
fn a_payload_type_that_only_shares_a_prefix_with_the_skipped_one_stays() {
    let sdp = "v=0\r\nm=video 9 X 9 96\r\na=rtpmap:9 A/1\r\na=rtpmap:96 B/1\r\na=fmtp:96 k=v\r\n";
    let repaired = repair(sdp).unwrap();
    assert_eq!(repaired.sdp, "v=0\r\nm=video 9 X 96\r\na=rtpmap:96 B/1\r\na=fmtp:96 k=v\r\n");
}

#[test]
fn only_the_first_media_section_is_touched() {
    let sdp = format!(
        "{PRINTER}m=audio 9 UDP/TLS/RTP/SAVPF 111 0\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 x-google-x=1\r\n"
    );
    let repaired = repair(&sdp).unwrap();
    assert!(
        repaired
            .sdp
            .ends_with("m=audio 9 UDP/TLS/RTP/SAVPF 111 0\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 x-google-x=1\r\n")
    );
}

#[test]
fn an_sdp_with_one_format_and_nothing_google_passes_unchanged_and_is_not_counted() {
    let sdp = "v=0\r\nm=video 9 X 96\r\na=rtpmap:96 H264/90000\r\n";
    let same = repair(sdp).unwrap();
    assert_eq!(same.sdp, sdp);
    assert_eq!((same.skipped, same.removed), (None, 0));
}

#[test]
fn one_format_is_never_skipped_because_that_would_leave_the_line_empty() {
    let sdp = "v=0\r\nm=video 9 X 96\r\na=rtpmap:96 H264/90000\r\na=fmtp:96 x-google-start-bitrate=1\r\n";
    let repaired = repair(sdp).unwrap();
    assert_eq!(repaired.sdp, "v=0\r\nm=video 9 X 96\r\na=rtpmap:96 H264/90000\r\n");
    assert_eq!(repaired.skipped, None);
}

#[test]
fn line_ends_are_kept_whatever_they_are() {
    let repaired = repair("v=0\nm=video 9 X 96 97\na=rtpmap:96 A/1\na=rtpmap:97 B/1").unwrap();
    assert_eq!(repaired.sdp, "v=0\nm=video 9 X 97\na=rtpmap:97 B/1");
}

#[test]
fn an_answer_with_no_media_section_is_refused_where_go2rtc_panics() {
    assert!(matches!(repair("v=0\r\ns=-\r\n"), Err(PeerError::Protocol(_))));
    assert!(matches!(repair(""), Err(PeerError::Protocol(_))));
}

#[test]
fn a_repair_is_counted_once_per_answer_that_changed() {
    let before = repaired();
    repair(PRINTER).unwrap();
    assert!(repaired() > before);
}

#[test]
fn a_codec_followed_only_by_its_repair_formats_is_not_skipped() {
    let sdp = "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=rtpmap:96 H264/90000\r\n\
               a=rtpmap:97 rtx/90000\r\na=fmtp:97 apt=96\r\n";
    let repaired = repair(sdp).unwrap();
    assert_eq!((repaired.sdp.as_str(), repaired.skipped, repaired.removed), (sdp, None, 0));
}
