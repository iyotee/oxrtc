use oxrtc_core::Codec;
use rtsp_types::{Method, Request};

use super::*;

fn with_require(value: &str) -> Req {
    Request::builder(Method::Describe, rtsp_types::Version::V1_0)
        .request_uri(rtsp_types::Url::parse("rtsp://127.0.0.1/cam").unwrap())
        .header(REQUIRE, value)
        .build(Vec::new())
}

fn pcma() -> TalkFormat {
    TalkFormat::new(Codec::Pcma, 8000, 1)
}

#[test]
fn the_backchannel_tag_is_read_with_no_regard_to_case_and_among_others() {
    let found = requires(&with_require("WWW.onvif.org/ver20/BackChannel"));
    assert!(found.backchannel && found.unknown.is_empty() && !found.overflow);
    let found = requires(&with_require("play.basic, www.onvif.org/ver20/backchannel ,x"));
    assert!(found.backchannel);
    assert_eq!(found.unknown, ["play.basic", "x"]);
    assert!(!requires(&with_require("")).backchannel);
}

#[test]
fn a_request_with_no_require_asks_for_nothing() {
    let request = Request::builder(Method::Describe, rtsp_types::Version::V1_0)
        .request_uri(rtsp_types::Url::parse("rtsp://127.0.0.1/cam").unwrap())
        .build(Vec::new());
    assert_eq!(requires(&request), Requires::default());
    assert!(requires(&request).is_served(false));
}

#[test]
fn what_is_served_depends_on_whether_the_backchannel_is_on() {
    let tag = requires(&with_require(BACKCHANNEL));
    assert!(tag.is_served(true));
    assert!(!tag.is_served(false));
    assert_eq!(tag.unsupported(false), [BACKCHANNEL]);
    let other = requires(&with_require("implicit-play"));
    assert!(!other.is_served(true));
    assert_eq!(other.unsupported(true), ["implicit-play"]);
}

#[test]
fn a_tag_is_cleaned_before_it_is_named_back_and_the_list_is_bounded() {
    let found = requires(&with_require("a b\u{e9}\"c"));
    assert_eq!(found.unknown, ["a?b??c"]);
    let long = "x".repeat(300);
    assert_eq!(requires(&with_require(&long)).unknown[0].len(), MAX_TAG_BYTES);
    let flood: Vec<String> = (0..40).map(|i| format!("t{i}")).collect();
    let found = requires(&with_require(&flood.join(",")));
    assert!(found.unknown.len() <= MAX_UNSUPPORTED && found.overflow);
    assert!(!found.is_served(true));
    // A value past the byte bound is flagged whatever it holds.
    let wide = format!("{}{}", "a,".repeat(300), "b");
    assert!(requires(&with_require(&wide)).overflow);
}

#[test]
fn go2rtcs_query_spelling_is_read() {
    assert!(query_asks("backchannel=1"));
    assert!(query_asks("video&backchannel=true&audio"));
    assert!(query_asks("?backchannel=YES"));
    assert!(!query_asks("backchannel=0"));
    assert!(!query_asks("video&audio"));
    assert!(!query_asks("xbackchannel=1"));
    assert!(!query_asks("backchannel"));
}

#[test]
fn static_payload_types_where_rfc_3551_has_them_and_dynamic_ones_elsewhere() {
    assert_eq!(payload_type_of(&pcma(), 0), 8);
    assert_eq!(payload_type_of(&TalkFormat::new(Codec::Pcmu, 8000, 1), 1), 0);
    assert_eq!(payload_type_of(&TalkFormat::new(Codec::G722, 8000, 1), 2), 9);
    assert_eq!(payload_type_of(&TalkFormat::new(Codec::L16, 44_100, 2), 0), 10);
    assert_eq!(payload_type_of(&TalkFormat::new(Codec::Pcma, 16_000, 1), 0), 96);
    assert_eq!(payload_type_of(&TalkFormat::new(Codec::Opus, 48_000, 2), 3), 99);
}

fn text(formats: &[TalkFormat], first: usize) -> String {
    crate::sdp::describe_with(&[], None, None, None, medias(formats, first)).iter().map(|b| char::from(*b)).collect()
}

#[test]
fn a_line_is_an_audio_media_the_client_sends_with_its_control_and_format() {
    let sdp = text(&[pcma().with_ptime(20).with_max_ptime(40), TalkFormat::new(Codec::Opus, 48_000, 2)], 2);
    assert!(sdp.contains("m=audio 0 RTP/AVP 8\r\n"), "{sdp}");
    assert!(sdp.contains("a=rtpmap:8 PCMA/8000\r\n"), "{sdp}");
    assert!(sdp.contains("a=ptime:20\r\n") && sdp.contains("a=maxptime:40\r\n"), "{sdp}");
    assert!(sdp.contains("a=control:trackID=2\r\n") && sdp.contains("a=control:trackID=3\r\n"), "{sdp}");
    assert!(sdp.contains("m=audio 0 RTP/AVP 97\r\n") && sdp.contains("a=rtpmap:97 opus/48000/2\r\n"), "{sdp}");
    assert_eq!(sdp.matches("a=sendonly\r\n").count(), 2, "{sdp}");
}

#[test]
fn no_lines_add_nothing_to_a_description() {
    assert!(!text(&[], 1).contains("m=audio"));
}
