#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! The property twins of the fuzz targets `creality_envelope` and
//! `milestone_json`, and the seeds of both through their harness.

use base64::Engine;
use proptest::prelude::*;

use super::{creality_envelope, milestone_json};

fn sdp_shaped() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just("v=0\r\n".to_owned()),
            Just("m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\n".to_owned()),
            Just("m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n".to_owned()),
            Just("m=video 9 X\r\n".to_owned()),
            Just("a=rtpmap:96 VP8/90000\r\n".to_owned()),
            Just("a=rtpmap:97 H264/90000\r\n".to_owned()),
            Just("a=fmtp:96 x-google-start-bitrate=800\r\n".to_owned()),
            Just("a=fmtp:97 x-google-min-bitrate=300\r\n".to_owned()),
            Just("a=rtcp-fb:96 nack\r\n".to_owned()),
            Just("a=fmtp:97 packetization-mode=1\r\n".to_owned()),
            Just("a=mid:0\r\n".to_owned()),
            "[ -~]{0,10}\r?\n?",
        ],
        0..24,
    )
    .prop_map(|parts| parts.concat())
}

fn envelope_shaped() -> impl Strategy<Value = Vec<u8>> {
    (sdp_shaped(), 0u8..4).prop_map(|(sdp, form)| {
        let json = serde_json::json!({ "type": "answer", "sdp": sdp }).to_string();
        match form {
            0 => base64::engine::general_purpose::STANDARD.encode(json).into_bytes(),
            1 => base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json).into_bytes(),
            2 => json.into_bytes(),
            _ => sdp.into_bytes(),
        }
    })
}

fn gateway_shaped() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just(r#"{"access_token":"abc.def","expires_in":3600}"#.to_owned()),
            Just(r#"{"sessionId":"s-1","offerSDP":"{\"type\":\"offer\",\"sdp\":\"v=0\\r\\n\"}"}"#.to_owned()),
            Just(r#"{"candidates":["{\"candidate\":\"candidate:1 1 udp 1 192.0.2.1 5 typ host\"}"]}"#.to_owned()),
            Just(r#"{"sessionId":"../x","offerSDP":"v=0"}"#.to_owned()),
            Just("2024-02-29T10:15:00.000Z".to_owned()),
            "[ -~]{0,12}",
        ],
        0..4,
    )
    .prop_map(|parts| parts.concat())
}

proptest! {
    #[test]
    fn any_bytes_are_an_answer_or_a_refusal(data in proptest::collection::vec(any::<u8>(), 0..800)) {
        prop_assert_eq!(creality_envelope(&data), Ok(()));
    }

    #[test]
    fn any_text_survives_its_envelope(text in "\\PC{0,200}") {
        prop_assert_eq!(creality_envelope(text.as_bytes()), Ok(()));
    }

    #[test]
    fn envelopes_near_a_printers_keep_every_invariant(data in envelope_shaped()) {
        prop_assert_eq!(creality_envelope(&data), Ok(()));
    }

    #[test]
    fn any_bytes_are_a_gateway_reply_or_nothing(data in proptest::collection::vec(any::<u8>(), 0..800)) {
        prop_assert_eq!(milestone_json(&data), Ok(()));
    }

    #[test]
    fn replies_near_a_gateways_keep_every_invariant(text in gateway_shaped()) {
        prop_assert_eq!(milestone_json(text.as_bytes()), Ok(()));
    }
}

fn replay(target: &str, harness: fn(&[u8]) -> Result<(), String>, at_least: usize) {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds").join(target);
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(harness(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= at_least, "only {replayed} seeds found under {}", seeds.display());
}

#[test]
fn the_seeds_of_both_targets_pass() {
    replay("creality_envelope", creality_envelope, 6);
    replay("milestone_json", milestone_json, 6);
}
