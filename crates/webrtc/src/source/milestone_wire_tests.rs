#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! XProtect's token, session and candidate documents, without a socket.

use oxrtc_core::{IceServer, Secret};
use serde_json::json;

use super::*;

const OFFER: &str =
    "v=0\r\no=- 1 2 IN IP4 10.0.0.9\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:video0\r\n";

fn session_reply(offer: serde_json::Value) -> Vec<u8> {
    json!({ "sessionId": "5d8f-ab12", "offerSDP": offer }).to_string().into_bytes()
}

#[test]
fn the_token_is_the_access_token_with_a_bounded_life() {
    let token = parse_token(br#"{"access_token":"abc.def-ghi","expires_in":3600,"token_type":"Bearer"}"#).unwrap();
    assert_eq!(token.access.expose(), "abc.def-ghi");
    assert_eq!(token.life, Duration::from_secs(3600));
    let none = parse_token(br#"{"access_token":"t"}"#).unwrap();
    assert_eq!(none.life, DEFAULT_TOKEN_LIFE, "XProtect's default when the reply says none");
    assert_eq!(parse_token(br#"{"access_token":"t","expires_in":1}"#).unwrap().life, TOKEN_LIFE.0);
    assert_eq!(parse_token(br#"{"access_token":"t","expires_in":1e12}"#).unwrap().life, TOKEN_LIFE.1);
    assert_eq!(parse_token(br#"{"access_token":"t","expires_in":-5}"#).unwrap().life, TOKEN_LIFE.0);
}

#[test]
fn a_token_reply_that_is_not_one_is_refused_without_quoting_it() {
    let long = format!(r#"{{"access_token":"{}"}}"#, "a".repeat(MAX_ACCESS_TOKEN_BYTES + 1));
    let big = format!(r#"{{"access_token":"t","pad":"{}"}}"#, "x".repeat(MAX_TOKEN_BYTES));
    for body in [
        &b""[..],
        b"<html>",
        b"[]",
        b"{}",
        br#"{"access_token":""}"#,
        br#"{"access_token":5}"#,
        br#"{"access_token":"a b"}"#,
        br#"{"access_token":"a\r\nX: y"}"#,
        long.as_bytes(),
        big.as_bytes(),
    ] {
        let error = parse_token(body).unwrap_err();
        assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
        assert!(!error.to_string().contains("<html>"));
    }
}

#[test]
fn the_token_debug_hides_the_bearer() {
    let token = parse_token(br#"{"access_token":"sekrit-bearer"}"#).unwrap();
    assert!(!format!("{token:?}").contains("sekrit"));
}

#[test]
fn the_password_grant_is_go2rtcs_form() {
    let form = token_form("u", "p");
    assert!(form.contains(&("client_id", "GrantValidatorClient")) && form.contains(&("grant_type", "password")));
    assert!(form.contains(&("username", "u")) && form.contains(&("password", "p")));
}

#[test]
fn a_live_request_has_go2rtcs_fields_an_empty_playback_node_and_milestones_current_ones() {
    let request = SessionRequest { camera_id: "cam-1".into(), stream_id: None, playback: None, include_audio: true };
    let body = request.body(&[]);
    assert_eq!(body["cameraId"], "cam-1");
    assert_eq!(body["deviceId"], "cam-1");
    assert_eq!(body["playbackTimeNode"], json!({}), "go2rtc sends an empty node for live");
    assert_eq!(body["includeAudio"], true);
    assert_eq!(body["iceServers"], json!([]));
    assert!(body.get("streamId").is_none());
}

#[test]
fn a_playback_request_carries_the_time_the_gap_rule_and_the_speed() {
    let request = SessionRequest {
        camera_id: "c".into(),
        stream_id: Some("s-2".into()),
        playback: Some(Playback { time: "2024-02-29T10:15:00.000Z".into(), skip_gaps: true, speed: Some(2.5) }),
        include_audio: false,
    };
    let body = request.body(&[]);
    assert_eq!(body["streamId"], "s-2");
    assert_eq!(body["includeAudio"], false);
    assert_eq!(
        body["playbackTimeNode"],
        json!({ "playbackTime": "2024-02-29T10:15:00.000Z", "skipGaps": true, "speed": 2.5 })
    );
}

#[test]
fn the_ice_servers_of_the_source_are_listed_one_per_url_with_their_credentials() {
    let request = SessionRequest { camera_id: "c".into(), stream_id: None, playback: None, include_audio: true };
    let servers = [IceServer {
        urls: vec!["turn:t.example:3478".into(), "stun:t.example:3478".into()],
        username: Some("u".into()),
        credential: Some(Secret::new("pw")),
    }];
    let listed = request.body(&servers)["iceServers"].clone();
    assert_eq!(listed[0], json!({ "url": "turn:t.example:3478", "username": "u", "credential": "pw" }));
    assert_eq!(listed.as_array().unwrap().len(), 2);
}

#[test]
fn the_offer_is_read_from_a_json_string_an_object_or_a_bare_sdp() {
    let wrapped = json!({ "type": "offer", "sdp": OFFER });
    for offer in [json!(wrapped.to_string()), wrapped.clone(), json!(OFFER)] {
        let opened = parse_session(&session_reply(offer)).unwrap();
        assert_eq!((opened.id.as_str(), opened.offer.as_str()), ("5d8f-ab12", OFFER));
    }
}

#[test]
fn a_session_reply_that_is_not_one_is_refused_without_quoting_it() {
    let wrapped = |t: &str| json!({ "type": t, "sdp": OFFER }).to_string();
    let big = json!({ "type": "offer", "sdp": format!("v=0\r\n{}", "a".repeat(MAX_SDP_BYTES)) }).to_string();
    let cases: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"nope".to_vec(),
        br#"{"offerSDP":"x"}"#.to_vec(),
        br#"{"sessionId":"a","offerSDP":null}"#.to_vec(),
        json!({ "sessionId": "../x", "offerSDP": wrapped("offer") }).to_string().into_bytes(),
        json!({ "sessionId": "a/b", "offerSDP": wrapped("offer") }).to_string().into_bytes(),
        json!({ "sessionId": "a?b", "offerSDP": wrapped("offer") }).to_string().into_bytes(),
        json!({ "sessionId": "a".repeat(MAX_SESSION_ID_BYTES + 1), "offerSDP": wrapped("offer") })
            .to_string()
            .into_bytes(),
        session_reply(json!(wrapped("answer"))),
        session_reply(json!("{not json")),
        session_reply(json!({ "type": "offer", "sdp": "hello" })),
        session_reply(json!(big)),
        vec![b' '; MAX_SESSION_BYTES + 1],
    ];
    for body in &cases {
        let error = parse_session(body).unwrap_err();
        assert!(matches!(error, PeerError::Protocol(_)), "{error:?}");
        assert!(!error.to_string().contains("hello"));
    }
}

#[test]
fn the_answer_goes_as_json_in_json() {
    let patch = answer_patch("v=0\r\ns=-\r\n");
    let inner: serde_json::Value = serde_json::from_str(patch["answerSDP"].as_str().unwrap()).unwrap();
    assert_eq!(inner, json!({ "type": "answer", "sdp": "v=0\r\ns=-\r\n" }));
    assert_eq!(token_patch(&Secret::new("t2")), json!({ "token": "t2" }));
}

#[test]
fn a_local_candidate_is_posted_as_a_json_string_of_a_candidate_init() {
    let body = candidate_post("candidate:1 1 udp 1 192.0.2.1 5000 typ host", "video0");
    let inner: serde_json::Value = serde_json::from_str(body["candidates"][0].as_str().unwrap()).unwrap();
    assert_eq!(inner["candidate"], "candidate:1 1 udp 1 192.0.2.1 5000 typ host");
    assert_eq!((inner["sdpMid"].as_str(), inner["sdpMLineIndex"].as_u64()), (Some("video0"), Some(0)));
}

#[test]
fn the_servers_candidates_are_read_from_strings_or_objects_and_bounded() {
    let one = json!({ "candidate": "candidate:1 1 udp 1 192.0.2.9 5000 typ host", "sdpMid": "0" });
    let two = json!({ "candidate": "a=candidate:2 1 udp 1 192.0.2.9 5001 typ host" });
    let junk = [json!({ "candidate": "" }), json!({ "candidate": "x\r\ncandidate:9" }), json!(5), json!("not json")];
    let body = json!({ "candidates": [one.to_string(), two, junk[0], junk[1], junk[2], junk[3]] }).to_string();
    let lines = parse_candidates(body.as_bytes());
    assert_eq!(lines, ["candidate:1 1 udp 1 192.0.2.9 5000 typ host", "candidate:2 1 udp 1 192.0.2.9 5001 typ host"]);
    let many: Vec<_> = (0..40)
        .map(|n| json!({ "candidate": format!("candidate:{n} 1 udp 1 192.0.2.9 {} typ host", 6000 + n) }))
        .collect();
    assert_eq!(
        parse_candidates(json!({ "candidates": many }).to_string().as_bytes()).len(),
        MAX_CANDIDATES_PER_MESSAGE
    );
    for body in [&b""[..], b"[]", b"{}", b"{\"candidates\":3}"] {
        assert!(parse_candidates(body).is_empty());
    }
}

#[test]
fn the_mid_is_the_first_sections() {
    assert_eq!(first_mid(OFFER), "video0");
    assert_eq!(first_mid("v=0\r\nm=video 9 X 96\r\nm=audio 9 X 0\r\na=mid:1\r\n"), "0");
}

#[test]
fn an_iso_time_has_a_date_a_time_and_a_zone() {
    for good in
        ["2020-07-10T15:00:00Z", "2020-07-10T15:00:00.000Z", "2020-07-10T17:00:00.5+02:00", "2020-07-10T15:00:00-05:30"]
    {
        assert!(is_iso_time(good), "{good}");
    }
    for bad in [
        "",
        "2020-07-10",
        "2020-07-10T15:00:00",
        "2020-07-10 15:00:00Z",
        "2020-07-10T15:00Z",
        "2020-07-10T15:00:00.Z",
        "2020-07-10T15:00:00.1234567890Z",
        "2020-07-10T15:00:00+0200",
        "2020-07-10T15:00:00Zjunk",
        "now",
        "20200710T150000Z",
    ] {
        assert!(!is_iso_time(bad), "{bad}");
    }
}
