//! `pull_source` on stable, under proptest: random bytes, and options close
//! enough to valid ones to reach past the first refusal.

use proptest::prelude::*;

use super::*;

fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// One `key=value` of the grammar, its value valid, near valid or wild.
fn fragment() -> impl Strategy<Value = String> {
    let keys = prop::sample::select(vec![
        "format",
        "token",
        "header",
        "timeout",
        "insecure",
        "fingerprint",
        "dtls_fingerprint",
        "stun_timeout",
        "handshake_timeout",
        "tracks_timeout",
        "trickle",
        "ice",
        "candidates",
        "media",
        "codecs",
        "ice_servers",
        "client_id",
        "nonsense",
    ]);
    let values = prop_oneof![
        Just(String::new()),
        Just("0".to_owned()),
        Just("1".to_owned()),
        Just("120".to_owned()),
        Just("121".to_owned()),
        Just("3601".to_owned()),
        Just("auto".to_owned()),
        Just("relay".to_owned()),
        Just("any".to_owned()),
        Just("video,audio".to_owned()),
        Just("h264,opus".to_owned()),
        Just("milestone".to_owned()),
        Just("kinesis".to_owned()),
        Just("Authorization: Bearer abc".to_owned()),
        Just("sha256:".to_owned() + &"ab".repeat(32)),
        Just("[{\"urls\":\"stun:s.example.net\"}]".to_owned()),
        Just("{\"urls\":[\"turn:t\"],\"username\":\"u\",\"credential\":\"c\"}".to_owned()),
        "[ -~]{0,40}".prop_map(|text| text.replace('#', "")),
    ];
    (keys, values).prop_map(|(key, value)| if value.is_empty() { key.to_owned() } else { format!("{key}={value}") })
}

fn spelled() -> impl Strategy<Value = String> {
    let heads = prop::sample::select(vec![
        "webrtc:http://cam.example/api/webrtc?src=a",
        "webrtc:https://u:p@cam.example:8443/x",
        "webrtc:ws://cam.example/api/ws?src=a",
        "webrtc:wss://cam.example/?X-Amz-Signature=zz",
        "whep://cam.example:8889/a/whep",
        "wheps://127.0.0.1/a/whep",
        "webrtc:rtsp://cam.example/x",
        "whep://",
    ]);
    (heads, prop::collection::vec(fragment(), 0..8))
        .prop_map(|(head, fragments)| fragments.iter().fold(head.to_owned(), |text, f| format!("{text}#{f}")))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_grammars_invariants(data in prop::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(pull_source(&data), Ok(()));
    }

    #[test]
    fn any_text_keeps_them(text in "[ -~\u{e9}\u{4e2d}]{0,200}") {
        prop_assert_eq!(pull_source(text.as_bytes()), Ok(()));
    }

    #[test]
    fn options_near_valid_keep_them(text in spelled()) {
        prop_assert_eq!(pull_source(text.as_bytes()), Ok(()));
    }
}

/// Every seed of `fuzz/seeds/source_spec/` through the harness.
#[test]
fn pull_source_seeds_pass() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/source_spec");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(pull_source(&data), Ok(()), "{}", path.display());
        replayed += 1;
    }
    assert!(replayed >= 6, "only {replayed} seeds found under {}", seeds.display());
}

/// The harness reaches what it checks: a spelling the grammar accepts is
/// read, and a credential placed in the text itself is not what it blames.
#[test]
fn a_valid_source_is_read_and_a_credential_of_the_text_is_not_the_harnesss_to_hide() {
    for text in ["#token=abc#media=video#timeout=20", "#format=milestone", "#ice_servers={\"urls\":\"stun:s\"}"] {
        assert_eq!(pull_source(text.as_bytes()), Ok(()), "{text}");
    }
    let spelled = crate::source::spec::parse(
        &SourceSpec::parse("whep://cam.example/a/whep#token=abc#media=video#timeout=20").unwrap(),
        &DialectRegistry::standard(),
    )
    .unwrap();
    assert!(held(&spelled.options).is_ok());
}
