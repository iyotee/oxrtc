#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! The property twin of the fuzz target `ws_signal`, and its seeds.

use proptest::prelude::*;

use super::ws_signal;

fn envelope_shaped() -> impl Strategy<Value = String> {
    (
        prop_oneof![
            Just("webrtc/answer"),
            Just("webrtc"),
            Just("webrtc/candidate"),
            Just("error"),
            Just("mse"),
            Just("webrtc/offer"),
            Just("")
        ],
        prop_oneof![
            Just("\"v=0\\r\\ns=x\"".to_owned()),
            Just("{\"type\":\"answer\",\"sdp\":\"v=0\"}".to_owned()),
            Just("\"a=candidate:1 1 udp 1 192.0.2.1 5000 typ host\\r\\na=x\"".to_owned()),
            Just("\"\"".to_owned()),
            Just("null".to_owned()),
            Just("7".to_owned()),
            "\"[ -~]{0,40}\"",
            "[ -~]{0,40}",
        ],
    )
        .prop_map(|(kind, value)| format!("{{\"type\":\"{kind}\",\"value\":{value}}}"))
}

/// A Kinesis message whose payload is the base64 of something near what it names.
fn kinesis_shaped() -> impl Strategy<Value = String> {
    use base64::Engine;
    (
        prop_oneof![
            Just("SDP_ANSWER"),
            Just("ICE_CANDIDATE"),
            Just("STATUS_RESPONSE"),
            Just("GO_AWAY"),
            Just("SDP_OFFER"),
            Just("")
        ],
        prop_oneof![
            Just("{\"type\":\"answer\",\"sdp\":\"v=0\"}".to_owned()),
            Just("{\"candidate\":\"candidate:1 1 udp 1 192.0.2.1 5000 typ host\"}".to_owned()),
            Just("{\"candidate\":\"\"}".to_owned()),
            Just("{\"type\":\"offer\",\"sdp\":\"v=0\"}".to_owned()),
            "[ -~]{0,60}",
        ],
        prop_oneof![Just(true), Just(false)],
    )
        .prop_map(|(kind, payload, encoded)| {
            let payload = if encoded {
                base64::engine::general_purpose::STANDARD.encode(payload)
            } else {
                payload.replace(['"', '\\'], "")
            };
            format!(
                "{{\"messageType\":\"{kind}\",\"messagePayload\":\"{payload}\",\"statusResponse\":{{\"statusCode\":\"{}\",\"description\":\"x\"}}}}",
                if kind.len() % 2 == 0 { "400" } else { "200" }
            )
        })
}

proptest! {
    #[test]
    fn messages_shaped_like_kinesis_keep_every_bound(text in kinesis_shaped()) {
        prop_assert_eq!(ws_signal(text.as_bytes()), Ok(()));
    }

    #[test]
    fn any_bytes_are_a_message_or_nothing(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
        prop_assert_eq!(ws_signal(&data), Ok(()));
    }

    #[test]
    fn messages_shaped_like_go2rtcs_keep_every_bound(text in envelope_shaped()) {
        prop_assert_eq!(ws_signal(text.as_bytes()), Ok(()));
    }
}

#[test]
fn the_seeds_hold() {
    for seed in [
        r#"{"type":"webrtc/answer","value":"v=0"}"#,
        r#"{"type":"webrtc","value":{"type":"answer","sdp":"v=0"}}"#,
        r#"{"type":"webrtc/candidate","value":"candidate:1 1 udp 1 192.0.2.1 5000 typ host"}"#,
        r#"{"type":"error","value":"webrtc/offer: stream not found"}"#,
        r#"{"messageType":"SDP_ANSWER","messagePayload":"eyJ0eXBlIjoiYW5zd2VyIiwic2RwIjoidj0wIn0="}"#,
        r#"{"messageType":"ICE_CANDIDATE","messagePayload":"eyJjYW5kaWRhdGUiOiJjYW5kaWRhdGU6MSAxIHVkcCAxIDE5Mi4wLjIuMSA1MDAwIHR5cCBob3N0In0="}"#,
        r#"{"messageType":"STATUS_RESPONSE","statusResponse":{"statusCode":"400","description":"no master"}}"#,
        r#"{"messageType":"GO_AWAY"}"#,
        "{}",
        "",
    ] {
        assert_eq!(ws_signal(seed.as_bytes()), Ok(()), "{seed}");
    }
}
