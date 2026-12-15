// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

/// The options a source may carry, as a generator draws them.
fn fragment() -> impl Strategy<Value = String> {
    let name = prop_oneof![
        Just("profile"),
        Just("resolve"),
        Just("timeout"),
        Just("verify"),
        Just("insecure"),
        Just("backchannel"),
        Just("media"),
    ];
    let value = prop_oneof![
        Just(String::new()),
        Just("main".to_owned()),
        Just("sub".to_owned()),
        Just("1".to_owned()),
        Just("once".to_owned()),
        Just("connect".to_owned()),
        Just("30".to_owned()),
        "[ -~]{0,24}",
    ];
    (name, value).prop_map(|(name, value)| format!("{name}={value}"))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 5_000, ..ProptestConfig::default() })]

    #[test]
    fn any_bytes_are_a_device_address_or_a_bounded_refusal(data in proptest::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(onvif_source(&data), Ok(()));
    }

    #[test]
    fn any_text_is_a_device_address_or_a_bounded_refusal(text in "[ -~]{0,200}") {
        prop_assert_eq!(onvif_source(text.as_bytes()), Ok(()));
    }

    #[test]
    fn options_as_written_are_read_or_refused(fragments in proptest::collection::vec(fragment(), 0..6)) {
        prop_assert_eq!(onvif_source(fragments.join("#").as_bytes()), Ok(()));
    }

    #[test]
    fn what_a_camera_answers_never_moves_the_connection_off_the_device(
        host in "[a-zA-Z0-9.:\\[\\]@%-]{0,30}",
        path in "[ -~]{0,60}",
        scheme in prop_oneof![Just("rtsp"), Just("rtsps"), Just("http"), Just("https"), Just("file"), Just("exec")],
    ) {
        let answered = format!("{scheme}://{host}/{path}");
        prop_assert_eq!(onvif_source(answered.as_bytes()), Ok(()));
    }
}
