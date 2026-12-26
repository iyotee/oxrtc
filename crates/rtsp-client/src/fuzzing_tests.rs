// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

/// The fragments a source may carry, as a generator draws them.
fn fragment() -> impl Strategy<Value = String> {
    let name = prop_oneof![
        Just("transport"),
        Just("media"),
        Just("backchannel"),
        Just("verify"),
        Just("insecure"),
        Just("timeout"),
        Just("any_port"),
        Just("raw"),
    ];
    let value = prop_oneof![
        Just(String::new()),
        Just("tcp".to_owned()),
        Just("udp".to_owned()),
        Just("multicast".to_owned()),
        Just("auto".to_owned()),
        Just("ws://host/p?token=abc".to_owned()),
        Just("wss://user:pw@host:8443/".to_owned()),
        Just("video,audio".to_owned()),
        Just("audio".to_owned()),
        Just("0".to_owned()),
        Just("1".to_owned()),
        "[ -~]{0,24}",
    ];
    (name, value).prop_map(|(name, value)| format!("{name}={value}"))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 5_000, ..ProptestConfig::default() })]

    #[test]
    fn any_bytes_are_a_camera_a_relay_or_a_bounded_refusal(data in proptest::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(camera_source(&data), Ok(()));
    }

    #[test]
    fn any_printable_text_is_one_too(text in "[ -~]{0,300}") {
        prop_assert_eq!(camera_source(text.as_bytes()), Ok(()));
    }

    #[test]
    fn the_fragments_that_name_options_keep_the_invariants(
        fragments in proptest::collection::vec(fragment(), 0..6),
    ) {
        prop_assert_eq!(camera_source(fragments.join("#").as_bytes()), Ok(()));
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 5_000, ..ProptestConfig::default() })]

    #[test]
    fn any_datagrams_keep_the_reorder_buffer_bounded_and_in_order(
        data in proptest::collection::vec(any::<u8>(), 0..600),
    ) {
        prop_assert_eq!(udp_stream(&data), Ok(()));
    }

    /// Sequence numbers that stay close, as a network's do, exercise the
    /// putting back in order more than random ones do.
    #[test]
    fn nearby_sequence_numbers_are_put_in_order(
        seqs in proptest::collection::vec((0u16..40, 0u8..40, 0u8..4), 1..200),
        head in (0u8..201, 0u8..64, 0u8..80),
    ) {
        let mut data = vec![head.0, head.1, head.2];
        for (seq, dt, len) in seqs {
            data.extend_from_slice(&(65_520u16.wrapping_add(seq)).to_be_bytes());
            data.extend_from_slice(&[dt, len]);
        }
        prop_assert_eq!(udp_stream(&data), Ok(()));
    }
}

#[test]
fn the_options_that_are_done_are_read_and_the_others_are_refused() {
    assert_eq!(camera_source(b"transport=tcp#media=video,audio#backchannel=0#timeout=5"), Ok(()));
    assert_eq!(camera_source(b"transport=udp"), Ok(()));
    assert_eq!(camera_source(b"transport=ws://h/p?token=abc"), Ok(()));
    assert_eq!(camera_source(b"verify#insecure"), Ok(()));
}
