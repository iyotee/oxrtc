//! The secrets of a pulled WebRTC source (F29 WH1): `#token`, `#header`, the
//! user information of the nested address and the keys only these schemes
//! carry, hidden in the listing, in a message and in a debug print, and left
//! visible under a scheme that has no such secret.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::spec::redact;

/// A source, its redacted listing, and what must never appear.
const CORPUS: [(&str, &str, &[&str]); 10] = [
    (
        "webrtc:http://user:hunter2@cam.local:1984/api/webrtc?src=hall",
        "webrtc:http://***@cam.local:1984/api/webrtc?src=hall",
        &["hunter2"],
    ),
    (
        "whep://cam.local:8889/hall/whep#token=abcdef123456",
        "whep://cam.local:8889/hall/whep#token=***",
        &["abcdef123456"],
    ),
    (
        "wheps://cam.local/hall/whep#header=Authorization: Bearer abcdef123456#header=X-Site: north",
        "wheps://cam.local/hall/whep#header=Authorization: ***#header=X-Site: ***",
        &["abcdef123456", "north"],
    ),
    (
        "webrtc:wss://kvs.example.amazonaws.com/?X-Amz-Credential=AKIAXXXX%2F2026&X-Amz-Signature=deadbeef01&X-Amz-Security-Token=tok123456&X-Amz-Expires=300#format=kinesis",
        "webrtc:wss://kvs.example.amazonaws.com/?X-Amz-Credential=***&X-Amz-Signature=***&X-Amz-Security-Token=***&X-Amz-Expires=300#format=kinesis",
        &["AKIAXXXX", "deadbeef01", "tok123456"],
    ),
    (
        "webrtc:ws://cam.local/ws?access_token=zzz987654&signature=sig123456&src=a",
        "webrtc:ws://cam.local/ws?access_token=***&signature=***&src=a",
        &["zzz987654", "sig123456"],
    ),
    (
        "webrtc:ws://cam/x#ice_servers=[{\"urls\":\"turn:t\",\"username\":\"u\",\"credential\":\"pw123456\"}]#client_id=7",
        "webrtc:ws://cam/x#ice_servers=***#client_id=7",
        &["pw123456"],
    ),
    // A bracket closed too early hides nothing less: all that follows goes.
    (
        "webrtc:ws://cam/x#ice_servers=[{}],{\"credential\":\"pw123456\"}#client_id=7",
        "webrtc:ws://cam/x#ice_servers=***",
        &["pw123456"],
    ),
    ("webrtc:ws://cam/x#ice_servers={}A", "webrtc:ws://cam/x#ice_servers=***", &[]),
    // The same keys under a scheme that has no such secret stay visible.
    (
        "http://cam/x?signature=visible1&access_token=visible2",
        "http://cam/x?signature=visible1&access_token=visible2",
        &[],
    ),
    ("rtsp://cam/x#ice_servers=visible3", "rtsp://cam/x#ice_servers=visible3", &[]),
];

#[test]
fn a_pulled_source_shows_none_of_its_secrets() {
    for (raw, listed, secrets) in CORPUS {
        let spec = SourceSpec::parse(raw).unwrap();
        assert_eq!(spec.redacted(), listed, "{raw}");
        let shown = format!("{spec} {spec:?}");
        for secret in secrets {
            assert!(!shown.contains(secret), "{secret} in {shown}");
            assert!(!redact(&format!("pull of {raw} failed")).contains(secret), "{secret} in a message");
        }
        assert_eq!(redact(&spec.redacted()), spec.redacted(), "redacting twice changes nothing: {raw}");
    }
}

#[test]
fn a_message_that_repeats_a_secret_alone_is_scrubbed() {
    let spec = SourceSpec::parse(CORPUS[3].0).unwrap();
    let said = scrub("the server rejected signature deadbeef01 for tok123456", &spec);
    assert!(!said.contains("deadbeef01") && !said.contains("tok123456"), "{said}");
    let spec = SourceSpec::parse(CORPUS[1].0).unwrap();
    assert!(!scrub("bad bearer abcdef123456", &spec).contains("abcdef123456"));
}

#[test]
fn the_schemes_are_found_at_the_start_of_a_word_in_any_case() {
    for text in
        ["webrtc:ws://x", "WEBRTC:ws://x", "pull whep://x failed", "a wheps://x", "(webrtc:http://x)", "x=\"whep:"]
    {
        assert!(!extra_secret_keys(text).is_empty(), "{text}");
    }
    for text in ["", "http://x", "rtsp://x", "xwebrtc:ws://x", "mywhep://x", "webrtc", "webrtcs:ws://x"] {
        assert!(extra_secret_keys(text).is_empty(), "{text}");
    }
}
