#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

//! The property twins of the fuzz targets `whep_link` and `whep_response_head`,
//! and the seeds of both through their harness.

use proptest::prelude::*;

use super::{whep_link, whep_response_head};

fn link_shaped() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just("<stun:s.example:3478>".to_owned()),
            Just("<turn:t.example>".to_owned()),
            Just("; rel=\"ice-server\"".to_owned()),
            Just("; username=\"u\\\"ser\"".to_owned()),
            Just("; credential=\"hunter2hunter2\"".to_owned()),
            Just("; credential-type=\"password\"".to_owned()),
            Just(", ".to_owned()),
            Just("\n".to_owned()),
            "[ -~]{0,12}",
        ],
        0..40,
    )
    .prop_map(|parts| parts.concat())
}

fn response_shaped() -> impl Strategy<Value = String> {
    (
        prop_oneof![Just("201"), Just("200"), Just("401"), Just("404"), Just("429"), Just("503"), Just("307"), Just("x")],
        prop_oneof![Just("application/sdp"), Just("Application/SDP; charset=utf-8"), Just("text/html"), Just("")],
        prop_oneof![
            Just("/hall/whep/abc"),
            Just("http://cam.example:8889/x"),
            Just("http://evil.example/x"),
            Just("//evil.example/x"),
            Just("http://u:p@cam.example:8889/x"),
            Just("")
        ],
        prop_oneof![Just("\"tag\""), Just("candidate:1 1 udp 1 203.0.113.1 5000 typ host"), Just("")],
        "(v=0\r\n|m=video 9 X 96\r\n|a=mid:0\r\n|a=ice-ufrag:u\r\n|a=ice-pwd:p\r\n|a=candidate:1 1 udp 1 192.0.2.1 5 typ host\r\n|[ -~]{0,8}\r\n){0,12}",
    )
        .prop_map(|(status, content_type, location, etag, body)| {
            format!("{status}\n{content_type}\n{location}\n{etag}\nhttp://cam.example:8889/hall/whep\n{body}")
        })
}

proptest! {
    #[test]
    fn any_bytes_are_link_headers_or_nothing(data in proptest::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(whep_link(&data), Ok(()));
    }

    #[test]
    fn text_shaped_like_links_keeps_every_bound(text in link_shaped()) {
        prop_assert_eq!(whep_link(text.as_bytes()), Ok(()));
    }

    #[test]
    fn any_bytes_are_an_answer_or_a_refusal(data in proptest::collection::vec(any::<u8>(), 0..800)) {
        prop_assert_eq!(whep_response_head(&data), Ok(()));
    }

    #[test]
    fn answers_near_a_real_one_keep_their_invariants(text in response_shaped()) {
        prop_assert_eq!(whep_response_head(text.as_bytes()), Ok(()));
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
    replay("whep_link", whep_link, 4);
    replay("whep_response_head", whep_response_head, 5);
}
