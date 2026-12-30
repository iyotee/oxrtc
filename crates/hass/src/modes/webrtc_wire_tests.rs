#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use serde_json::json;

use super::*;

/// The recorded answer of the real Home Assistant 2026.11.3 (`real_client_config.json`), with its two stun URLs.
#[test]
fn the_real_client_configuration_is_read() {
    let result = json!({"configuration":{"iceServers":[{"urls":["stun:stun.home-assistant.io:3478","stun:stun.home-assistant.io:80"]}]}});
    let config = parse_client_config(&result);
    assert_eq!(config.ice_servers.len(), 1);
    assert_eq!(config.ice_servers[0].urls.len(), 2);
    assert!(config.ice_servers[0].credential.is_none());
    assert_eq!(config.data_channel, None);
}

#[test]
fn a_native_camera_names_its_data_channel_and_a_turn_server_keeps_its_credential() {
    let result = json!({
        "configuration":{"iceServers":[{"urls":"turn:turn.example.net:3478","username":"u","credential":"hunter2hunter2"}]},
        "dataChannel":"oxrtc-probe"
    });
    let config = parse_client_config(&result);
    assert_eq!(config.data_channel.as_deref(), Some("oxrtc-probe"));
    let server = &config.ice_servers[0];
    assert_eq!(server.username.as_deref(), Some("u"));
    assert!(server.credential.is_some());
    assert!(!format!("{config:?}").contains("hunter2"), "a credential never shows in a Debug");
}

#[test]
fn a_server_that_is_not_stun_or_turn_is_dropped_and_the_counts_are_bounded() {
    let many: Vec<_> = (0..40).map(|i| json!({"urls": [format!("stun:s{i}.example.net")]})).collect();
    let hostile = json!({"configuration":{"iceServers": [
        {"urls":["http://169.254.169.254/latest"]}, {"urls":["file:///etc/passwd"]}, {"urls":[7, null]}, "x", {"nourls":1}
    ]}});
    assert!(parse_client_config(&hostile).ice_servers.is_empty());
    let capped = parse_client_config(&json!({"configuration":{"iceServers": many}}));
    assert_eq!(capped.ice_servers.len(), MAX_ICE_SERVERS);
    let long = "stun:".to_owned() + &"a".repeat(MAX_FIELD_BYTES);
    assert!(parse_client_config(&json!({"configuration":{"iceServers":[{"urls":[long]}]}})).ice_servers.is_empty());
    assert!(parse_client_config(&json!(null)).ice_servers.is_empty());
    assert_eq!(parse_client_config(&json!({"dataChannel": ""})).data_channel, None);
    assert_eq!(parse_client_config(&json!({"dataChannel": "a\nb"})).data_channel, None);
}

#[test]
fn the_four_events_of_the_real_exchange_are_read() {
    let session = parse_event(&json!({"session_id":"01M9T9N0VYREQ22AJK0T1SH80K","type":"session"})).unwrap();
    assert_eq!(session, Event::Session("01M9T9N0VYREQ22AJK0T1SH80K".to_owned()));
    let answer = parse_event(&json!({"answer":"v=0\r\n","type":"answer"})).unwrap();
    assert_eq!(answer, Event::Answer("v=0\r\n".to_owned()));
    let candidate = parse_event(&json!({
        "candidate":{"candidate":"candidate:2878742611 1 udp 2130706429 127.0.0.1 38845 typ host","sdpMLineIndex":0},
        "type":"candidate"
    }))
    .unwrap();
    assert_eq!(
        candidate,
        Event::Candidate("candidate:2878742611 1 udp 2130706429 127.0.0.1 38845 typ host".to_owned())
    );
    let error = parse_event(&json!({"type":"error","code":"webrtc_offer_failed","message":"Camera is off"})).unwrap();
    assert_eq!(error, Event::Error { code: "webrtc_offer_failed".to_owned(), message: "Camera is off".to_owned() });
}

#[test]
fn an_empty_candidate_ends_them_and_an_a_prefix_is_removed() {
    assert_eq!(parse_event(&json!({"type":"candidate","candidate":{"candidate":""}})).unwrap(), Event::EndOfCandidates);
    assert_eq!(
        parse_event(&json!({"type":"candidate","candidate":"a=candidate:1 1 udp 1 10.0.0.1 9 typ host"})).unwrap(),
        Event::Candidate("candidate:1 1 udp 1 10.0.0.1 9 typ host".to_owned())
    );
}

#[test]
fn what_is_too_big_or_odd_is_refused_or_dropped() {
    let huge = "x".repeat(MAX_SDP_BYTES + 1);
    assert!(matches!(parse_event(&json!({"type":"answer","answer":huge})), Err(HassError::Protocol(_))));
    let long = "candidate:".to_owned() + &"1".repeat(MAX_CANDIDATE_BYTES);
    assert_eq!(parse_event(&json!({"type":"candidate","candidate":{"candidate":long}})).unwrap(), Event::Ignored);
    assert_eq!(parse_event(&json!({"type":"candidate","candidate":{"candidate":"a\u{0}b"}})).unwrap(), Event::Ignored);
    assert_eq!(parse_event(&json!({"type":"session","session_id":""})).unwrap(), Event::Ignored);
    assert_eq!(parse_event(&json!({"type":"answer","answer":7})).unwrap(), Event::Ignored);
    assert_eq!(parse_event(&json!({"type":"future_thing"})).unwrap(), Event::Ignored);
    assert_eq!(parse_event(&json!(null)).unwrap(), Event::Ignored);
    let loud = parse_event(&json!({"type":"error","code":"c\n","message":"m".repeat(5000)})).unwrap();
    let Event::Error { code, message } = loud else { panic!("an error event") };
    assert_eq!(code, "c");
    assert_eq!(message.len(), crate::error::MAX_MESSAGE_CHARS);
}

#[test]
fn the_candidate_message_names_the_entity_the_session_and_the_first_line() {
    let line = candidate_fields("camera.cam1", "SID", "0", Some("candidate:1 1 udp 1 10.0.0.1 9 typ host"));
    assert_eq!(
        line,
        json!({"entity_id":"camera.cam1","session_id":"SID",
            "candidate":{"candidate":"candidate:1 1 udp 1 10.0.0.1 9 typ host","sdpMid":"0","sdpMLineIndex":0}})
    );
    assert_eq!(candidate_fields("camera.cam1", "SID", "0", None)["candidate"]["candidate"], "");
}

#[test]
fn the_bundle_mid_is_the_offers_first_one_and_zero_when_it_names_none() {
    assert_eq!(bundle_mid("v=0\r\nm=video 9 X 96\r\na=mid:x7K\r\nm=audio 9 X 111\r\na=mid:Qp2\r\n"), "x7K");
    assert_eq!(bundle_mid("v=0\r\n"), "0");
    assert_eq!(bundle_mid("v=0\r\na=mid:\r\n"), "0");
}
