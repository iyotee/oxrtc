#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

const OFFER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=ice-options:trickle\r\n\
    m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\na=ice-ufrag:abcd\r\na=ice-pwd:secretpwd0123456789ab\r\n\
    a=candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host\r\n\
    m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:1\r\na=ice-ufrag:abcd\r\na=ice-pwd:secretpwd0123456789ab\r\n";

#[test]
fn every_status_of_the_matrix_is_classed_as_a_pulled_source_s_errors_are() {
    assert_eq!(refusal(401, "x"), PeerError::Auth);
    assert_eq!(refusal(403, "x"), PeerError::Auth);
    assert!(matches!(refusal(404, "the offer"), PeerError::Declined(m) if m.contains("404")));
    assert!(matches!(refusal(410, "x"), PeerError::Declined(_)));
    assert!(matches!(refusal(429, "x"), PeerError::Busy(_)));
    assert!(matches!(refusal(503, "x"), PeerError::Busy(_)));
    assert!(matches!(refusal(400, "x"), PeerError::Declined(_)));
    assert!(matches!(refusal(415, "x"), PeerError::Declined(_)));
    assert!(matches!(refusal(500, "x"), PeerError::Unreachable(_)));
    assert!(matches!(refusal(502, "x"), PeerError::Unreachable(_)));
    assert!(matches!(refusal(302, "x"), PeerError::Protocol(_)));
    assert!(matches!(refusal(204, "x"), PeerError::Protocol(_)));
}

#[test]
fn patch_in_the_allowed_methods_turns_trickle_on_whatever_its_case_and_company() {
    assert!(allows_patch("OPTIONS, GET, POST, PATCH, DELETE"));
    assert!(allows_patch("patch"));
    assert!(allows_patch("POST,PATCH"));
    assert!(!allows_patch("OPTIONS, POST, DELETE"));
    assert!(!allows_patch("PATCHES"));
    assert!(!allows_patch(""));
}

#[test]
fn a_201_with_application_sdp_is_the_answer_and_its_location_and_tag_are_kept() {
    let base = "http://cam.lan:8889/hall/whep";
    let answer =
        answer_of(201, Some("application/sdp"), Some("/hall/whep/abc"), Some(" \"t1\" "), b"v=0\r\n", base).unwrap();
    assert_eq!(answer.sdp, "v=0\r\n");
    assert_eq!(answer.location.as_deref(), Some("http://cam.lan:8889/hall/whep/abc"));
    assert_eq!(answer.etag.as_deref(), Some("\"t1\""));
    let params = answer_of(201, Some("Application/SDP; charset=utf-8"), None, None, b"v=0", base).unwrap();
    assert_eq!(params.location, None);
}

#[test]
fn a_200_and_an_answer_with_no_type_are_taken_when_the_body_is_an_sdp_and_not_otherwise() {
    let base = "http://cam.lan:1984/api/webrtc?src=hall";
    assert!(answer_of(200, None, None, None, b"v=0\r\ns=-\r\n", base).is_ok(), "go2rtc's answer");
    assert!(answer_of(201, Some(""), None, None, b"v=0\r\n", base).is_ok());
    let wrong = answer_of(201, Some("text/html"), None, None, b"v=0\r\n", base);
    assert!(matches!(wrong, Err(PeerError::Protocol(m)) if m.contains("application/sdp")));
    assert!(matches!(answer_of(201, None, None, None, b"<html>", base), Err(PeerError::Protocol(_))));
    assert!(matches!(
        answer_of(201, Some("application/sdp"), None, None, &[0xff, 0xfe], base),
        Err(PeerError::Protocol(_))
    ));
}

#[test]
fn a_location_elsewhere_is_refused_without_naming_it() {
    let base = "https://cam.lan:8889/hall/whep";
    assert_eq!(resolve_location(base, "abc").unwrap(), "https://cam.lan:8889/hall/abc");
    assert!(resolve_location(base, "https://cam.lan/x").is_err(), "another port is another authority");
    for elsewhere in [
        "https://evil.example:8889/x",
        "http://cam.lan:8889/x",
        "https://cam.lan:8890/x",
        "//evil.example/x",
        "https://user:pw@cam.lan:8889/x",
        "javascript:alert(1)",
    ] {
        let error = resolve_location(base, elsewhere).unwrap_err().to_string();
        assert!(error.contains("Location"), "{error}");
        assert!(!error.contains("evil") && !error.contains("pw"), "the refusal repeats the address: {error}");
    }
    let answer = answer_of(201, Some("application/sdp"), Some("https://evil.example/x"), None, b"v=0", base);
    assert!(answer.is_err());
}

#[test]
fn a_trickled_candidate_is_the_offer_s_first_media_line_with_its_credentials() {
    let line = "candidate:2 1 udp 1694498815 203.0.113.9 50001 typ srflx raddr 192.0.2.1 rport 50000";
    let fragment = trickle_fragment(OFFER, line).unwrap();
    assert_eq!(
        fragment,
        format!(
            "m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\na=ice-ufrag:abcd\r\na=ice-pwd:secretpwd0123456789ab\r\na={line}\r\n"
        )
    );
    assert!(trickle_fragment("v=0\r\ns=-\r\n", line).is_none(), "no media section");
    assert!(trickle_fragment("v=0\r\nm=video 9 X 96\r\na=mid:0\r\n", line).is_none(), "no credentials");
    assert!(trickle_fragment(OFFER, "candidate:1\r\na=evil").is_none(), "no injected line");
    let session_level = "v=0\r\na=ice-ufrag:u\r\na=ice-pwd:p\r\nm=audio 9 X 111\r\na=mid:a\r\n";
    assert!(trickle_fragment(session_level, "candidate:1").unwrap().contains("a=ice-ufrag:u\r\na=ice-pwd:p"));
}

#[test]
fn a_complete_offer_gains_only_the_candidates_it_lacks_in_its_first_section() {
    let held = "candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host";
    let fresh = "candidate:2 1 udp 1694498815 203.0.113.9 50001 typ srflx raddr 192.0.2.1 rport 50000";
    assert_eq!(with_candidates(OFFER, &[held.to_owned()]), OFFER, "nothing new: the offer is unchanged");
    let complete = with_candidates(OFFER, &[held.to_owned(), fresh.to_owned()]);
    let video = complete.split("m=audio").next().unwrap();
    assert!(video.contains(&format!("a={fresh}\r\na=end-of-candidates\r\n")), "{complete}");
    assert_eq!(complete.matches(held).count(), 1);
    assert_eq!(complete.matches("end-of-candidates").count(), 1);
    assert!(complete.contains("m=audio 9"));
    let single = "v=0\r\ns=-\r\nm=video 9 X 96\r\na=mid:0\r\n";
    assert!(with_candidates(single, &[fresh.to_owned()]).ends_with(&format!("a={fresh}\r\na=end-of-candidates\r\n")));
}

proptest! {
    #[test]
    fn no_text_makes_the_wire_readers_panic(text in "\\PC{0,300}", other in "\\PC{0,60}") {
        let _ = trickle_fragment(&text, &other);
        let _ = with_candidates(&text, std::slice::from_ref(&other));
        let _ = resolve_location(&text, &other);
        let _ = allows_patch(&text);
        let _ = answer_of(201, Some(&other), Some(&other), Some(&other), text.as_bytes(), "http://h/p");
    }
}
