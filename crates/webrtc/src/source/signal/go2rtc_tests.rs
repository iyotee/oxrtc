#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use oxrtc_core::{IceServer, PeerError, Secret};

use super::*;

const LINE: &str = "candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host";

#[test]
fn the_v1_offer_is_go2rtcs_own_bytes() {
    let sent: Value = serde_json::from_str(&offer("v=0\r\n")).unwrap();
    assert_eq!(sent, json!({"type": "webrtc/offer", "value": "v=0\r\n"}));
}

#[test]
fn the_v2_offer_carries_the_servers_as_pion_reads_them() {
    let mut turn = IceServer::new(vec!["stun:s.example:3478".to_owned()]);
    turn.urls.push("turn:t.example:3478".to_owned());
    turn = turn.with_credential("user", Secret::new("pw"));
    let sent: Value = serde_json::from_str(&offer_with_servers("v=0\r\n", &[turn])).unwrap();
    assert_eq!(
        sent,
        json!({"type": "webrtc", "value": {"type": "offer", "sdp": "v=0\r\n", "ice_servers": [
            {"urls": ["stun:s.example:3478", "turn:t.example:3478"], "username": "user", "credential": "pw"}
        ]}})
    );
    let none: Value = serde_json::from_str(&offer_with_servers("v=0", &[])).unwrap();
    assert_eq!(none["value"]["ice_servers"], json!([]));
}

#[test]
fn a_candidate_is_sent_as_its_line() {
    let sent: Value = serde_json::from_str(&candidate(LINE)).unwrap();
    assert_eq!(sent, json!({"type": "webrtc/candidate", "value": LINE}));
}

#[test]
fn both_answer_dialects_are_read() {
    assert_eq!(
        decode(r#"{"type":"webrtc/answer","value":"v=0\r\nm=video"}"#).unwrap(),
        Incoming::Answer("v=0\r\nm=video".to_owned())
    );
    assert_eq!(
        decode(r#"{"type":"webrtc","value":{"type":"answer","sdp":"v=0"}}"#).unwrap(),
        Incoming::Answer("v=0".to_owned())
    );
}

#[test]
fn an_answer_with_no_sdp_is_refused() {
    for text in [
        r#"{"type":"webrtc/answer"}"#,
        r#"{"type":"webrtc/answer","value":""}"#,
        r#"{"type":"webrtc/answer","value":"  "}"#,
        r#"{"type":"webrtc/answer","value":{"sdp":"v=0"}}"#,
        r#"{"type":"webrtc","value":"v=0"}"#,
        r#"{"type":"webrtc","value":{"type":"offer","sdp":"v=0"}}"#,
        r#"{"type":"webrtc","value":{"type":"answer"}}"#,
    ] {
        assert_eq!(decode(text), Err(DecodeError::EmptyAnswer), "{text}");
    }
}

#[test]
fn candidates_are_lines_and_an_empty_value_is_the_end() {
    let said = |value: &str| decode(&json!({"type": "webrtc/candidate", "value": value}).to_string()).unwrap();
    assert_eq!(said(LINE), Incoming::Candidate(Some(LINE.to_owned())));
    assert_eq!(said(&format!("a={LINE}\r\n")), Incoming::Candidate(Some(LINE.to_owned())));
    // Only the first line is read: a second one is never handed on.
    assert_eq!(said(&format!("{LINE}\r\na=ice-pwd:x")), Incoming::Candidate(Some(LINE.to_owned())));
    assert_eq!(said(""), Incoming::Candidate(None));
    assert_eq!(said("not a candidate"), Incoming::Candidate(None));
    assert_eq!(said(&format!("candidate:{}", "9".repeat(MAX_CANDIDATE_BYTES))), Incoming::Candidate(None));
    assert_eq!(decode(r#"{"type":"webrtc/candidate","value":7}"#).unwrap(), Incoming::Candidate(None));
    assert_eq!(decode(r#"{"type":"webrtc/candidate"}"#).unwrap(), Incoming::Candidate(None));
}

#[test]
fn an_error_keeps_the_servers_words_bounded_and_printable() {
    assert_eq!(
        decode(r#"{"type":"error","value":"webrtc/offer: stream not found"}"#).unwrap(),
        Incoming::Error("webrtc/offer: stream not found".to_owned())
    );
    let Incoming::Error(long) =
        decode(&json!({"type": "error", "value": format!("{}\u{7}\n", "x".repeat(5000))}).to_string()).unwrap()
    else {
        panic!("an error")
    };
    assert_eq!(long.chars().count(), MAX_ERROR_CHARS);
    assert!(!long.contains(char::is_control));
    assert_eq!(decode(r#"{"type":"error"}"#).unwrap(), Incoming::Error("an error without a reason".to_owned()));
}

#[test]
fn what_is_not_a_message_is_not_one_and_other_types_are_ignored() {
    for text in ["", "x", "[]", "[\"webrtc/answer\",\"v=0\"]", "{}", r#"{"type":7}"#, r#"{"value":"v=0"}"#, "null"] {
        assert_eq!(decode(text), Err(DecodeError::NotMessage), "{text}");
    }
    assert_eq!(decode(r#"{"type":"mse","value":"x"}"#).unwrap(), Incoming::Ignored);
    assert_eq!(decode(r#"{"type":"webrtc/offer","value":"v=0"}"#).unwrap(), Incoming::Ignored);
    let huge = format!(r#"{{"type":"webrtc/answer","value":"{}"}}"#, "a".repeat(MAX_MESSAGE));
    assert_eq!(decode(&huge), Err(DecodeError::NotMessage));
}

#[test]
fn a_servers_errors_are_classed() {
    assert!(matches!(error_class("webrtc/offer: stream not found"), PeerError::Declined(_)));
    assert!(matches!(error_class("webrtc/offer: codecs not matched: video:H264 => video:VP8"), PeerError::Declined(_)));
    assert!(matches!(error_class("webrtc/offer: too many sessions"), PeerError::Busy(_)));
    assert!(matches!(error_class("webrtc/offer: session limit reached"), PeerError::Busy(_)));
    // A camera that is not up yet may be next time: not a refusal that waits for nobody.
    assert!(matches!(
        error_class("webrtc/offer: streams: dial tcp 192.0.2.9:554: i/o timeout"),
        PeerError::Unreachable(_)
    ));
}
