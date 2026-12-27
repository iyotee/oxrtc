#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;
use crate::source::signal::{MAX_CANDIDATE_BYTES, MAX_ERROR_CHARS};

const LINE: &str = "candidate:1 1 udp 2130706431 192.0.2.1 50000 typ host";
const OFFER: &str =
    "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:video0\r\na=ice-ufrag:abcd\r\na=ice-pwd:0123456789012345678901\r\n";

fn b64(value: &Value) -> String {
    BASE64.encode(value.to_string())
}

fn message(kind: &str, payload: &Value) -> String {
    json!({"messageType": kind, "messagePayload": b64(payload), "senderClientId": "master"}).to_string()
}

fn sent(text: &str) -> (Value, Value) {
    let frame: Value = serde_json::from_str(text).unwrap();
    let payload: Value =
        serde_json::from_slice(&BASE64.decode(frame["messagePayload"].as_str().unwrap()).unwrap()).unwrap();
    (frame, payload)
}

#[test]
fn the_offer_is_the_actions_name_the_recipient_and_the_base64_of_the_session_description() {
    let (frame, payload) = sent(&Kinesis::new("viewer-1").offer(OFFER, &[]));
    assert_eq!(frame["action"], "SDP_OFFER");
    assert_eq!(frame["recipientClientId"], "viewer-1");
    assert_eq!(payload, json!({"type": "offer", "sdp": OFFER}));
    assert_eq!(frame.as_object().unwrap().len(), 3, "no other member: {frame}");
}

#[test]
fn a_candidate_is_a_browsers_init_object_named_by_the_offers_first_section() {
    let envelope = Kinesis::new("viewer-1");
    let before = sent(&envelope.candidate(LINE)).1;
    assert_eq!(before["sdpMid"], "0", "no offer yet: the first section is mid 0");
    envelope.offer(OFFER, &[]);
    let (frame, payload) = sent(&envelope.candidate(LINE));
    assert_eq!(frame["action"], "ICE_CANDIDATE");
    assert_eq!(payload, json!({"candidate": LINE, "sdpMid": "video0", "sdpMLineIndex": 0, "usernameFragment": "abcd"}));
}

#[test]
fn the_servers_of_the_source_never_go_in_a_message() {
    let server = IceServer::new(vec!["turn:t.example:3478".to_owned()])
        .with_credential("user", oxrtc_core::Secret::new("pw-secret"));
    let text = Kinesis::new("v").offer(OFFER, &[server]);
    assert!(!text.contains("pw-secret") && !text.contains("ice_servers"));
    let (_, payload) = sent(&text);
    assert!(!payload.to_string().contains("pw-secret"));
}

#[test]
fn an_answer_and_a_candidate_are_read_from_their_base64_payloads() {
    assert_eq!(
        decode(&message("SDP_ANSWER", &json!({"type": "answer", "sdp": "v=0\r\ns=a"}))).unwrap(),
        Incoming::Answer("v=0\r\ns=a".to_owned())
    );
    assert_eq!(
        decode(&message("ICE_CANDIDATE", &json!({"candidate": LINE, "sdpMid": "0", "sdpMLineIndex": 0}))).unwrap(),
        Incoming::Candidate(Some(LINE.to_owned()))
    );
    assert_eq!(
        decode(&message("ICE_CANDIDATE", &json!({"candidate": format!("a={LINE}\r\n")}))).unwrap(),
        Incoming::Candidate(Some(LINE.to_owned())),
        "an a= and the line's end are taken off"
    );
    assert_eq!(decode(&message("ICE_CANDIDATE", &json!({"candidate": ""}))).unwrap(), Incoming::Candidate(None));
}

#[test]
fn a_payload_without_its_padding_is_read_as_well() {
    let unpadded = BASE64.encode(json!({"type": "answer", "sdp": "v=0"}).to_string());
    let trimmed = unpadded.trim_end_matches('=');
    let text = json!({"messageType": "SDP_ANSWER", "messagePayload": trimmed}).to_string();
    assert_eq!(decode(&text).unwrap(), Incoming::Answer("v=0".to_owned()));
}

#[test]
fn what_amazon_cuts_short_is_skipped_never_taken_for_an_answer() {
    let good = message("SDP_ANSWER", &json!({"type": "answer", "sdp": "v=0"}));
    for cut in [10, 30, good.len() - 2] {
        assert_eq!(decode(&good[..cut]), Err(DecodeError::NotMessage), "cut at {cut}");
    }
    let payload = BASE64.encode(json!({"type": "answer", "sdp": "v=0"}).to_string());
    for broken in [&payload[..payload.len() / 2], "!!!not base64!!!", ""] {
        let text = json!({"messageType": "SDP_ANSWER", "messagePayload": broken}).to_string();
        assert_eq!(decode(&text), Err(DecodeError::NotMessage), "{broken}");
    }
    let not_json = json!({"messageType": "SDP_ANSWER", "messagePayload": BASE64.encode("v=0 but not json")});
    assert_eq!(decode(&not_json.to_string()), Err(DecodeError::NotMessage));
    let not_object = json!({"messageType": "ICE_CANDIDATE", "messagePayload": BASE64.encode("[1,2]")});
    assert_eq!(decode(&not_object.to_string()), Err(DecodeError::NotMessage));
}

#[test]
fn an_answer_with_no_sdp_is_refused_and_an_offer_in_its_place_is_skipped() {
    for payload in [json!({"type": "answer"}), json!({"type": "answer", "sdp": ""}), json!({"sdp": "  "})] {
        assert_eq!(decode(&message("SDP_ANSWER", &payload)), Err(DecodeError::EmptyAnswer), "{payload}");
    }
    assert_eq!(decode(&message("SDP_ANSWER", &json!({"type": "offer", "sdp": "v=0"}))), Err(DecodeError::NotMessage));
}

#[test]
fn an_unknown_message_type_and_a_frame_that_is_no_message_are_not_an_error() {
    for kind in ["GO_AWAY", "RECONNECT_ICE_SERVER", "SDP_OFFER", "SOMETHING_NEW"] {
        assert_eq!(decode(&message(kind, &json!({}))).unwrap(), Incoming::Ignored, "{kind}");
    }
    for text in ["", "{", "[]", "null", "\"x\"", r#"{"messageType": 5}"#, r#"{"type": "webrtc/answer"}"#] {
        assert_eq!(decode(text), Err(DecodeError::NotMessage), "{text}");
    }
    assert_eq!(decode(&"x".repeat(MAX_MESSAGE + 1)), Err(DecodeError::NotMessage));
}

#[test]
fn a_failed_status_response_is_a_remark_in_the_services_words_and_a_good_one_is_nothing() {
    let failed = json!({"messageType": "STATUS_RESPONSE", "statusResponse": {
        "correlationId": "c", "errorType": "ClientLimitExceeded", "statusCode": "400",
        "description": "too many\r\nviewers"
    }});
    let Incoming::Note(note) = decode(&failed.to_string()).unwrap() else { panic!("a remark") };
    assert_eq!(note, "status 400: ClientLimitExceeded: too manyviewers");
    let numeric = json!({"messageType": "STATUS_RESPONSE", "statusResponse": {"statusCode": 500}});
    assert_eq!(decode(&numeric.to_string()).unwrap(), Incoming::Note("status 500".to_owned()));
    for ok in [
        json!({"messageType": "STATUS_RESPONSE", "statusResponse": {"statusCode": "200"}}),
        json!({"messageType": "STATUS_RESPONSE"}),
        json!({"messageType": "STATUS_RESPONSE", "statusResponse": {"statusCode": "x"}}),
        json!({"messageType": "STATUS_RESPONSE", "statusResponse": "no"}),
    ] {
        assert_eq!(decode(&ok.to_string()).unwrap(), Incoming::Ignored, "{ok}");
    }
    let long = json!({"messageType": "STATUS_RESPONSE", "statusResponse": {"statusCode": "400", "description": "d".repeat(5000)}});
    let Incoming::Note(note) = decode(&long.to_string()).unwrap() else { panic!("a remark") };
    assert!(note.chars().count() <= MAX_ERROR_CHARS);
}

#[test]
fn the_candidate_of_a_payload_is_the_one_reader_of_a_candidate_line() {
    for bad in ["", "typ host", "candidate:", &format!("candidate:{}", "1".repeat(2000)), "candidate:1\u{1}x"] {
        let incoming = decode(&message("ICE_CANDIDATE", &json!({"candidate": bad}))).unwrap();
        assert!(matches!(incoming, Incoming::Candidate(None) | Incoming::Candidate(Some(_))), "{bad}");
        if let Incoming::Candidate(Some(line)) = incoming {
            assert!(line.starts_with("candidate:") && line.len() <= MAX_CANDIDATE_BYTES && !line.contains('\u{1}'));
        }
    }
}
