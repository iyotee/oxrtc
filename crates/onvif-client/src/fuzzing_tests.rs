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
        Just("host"),
        Just("token"),
        Just("profiles"),
    ];
    let value = prop_oneof![
        Just(String::new()),
        Just("main".to_owned()),
        Just("sub".to_owned()),
        Just("1".to_owned()),
        Just("once".to_owned()),
        Just("connect".to_owned()),
        Just("30".to_owned()),
        Just("keep".to_owned()),
        Just("all".to_owned()),
        Just("encoder.lan".to_owned()),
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

    #[test]
    fn any_stream_address_obeys_the_host_policy(text in "[ -~]{0,120}") {
        prop_assert_eq!(stream_uri(text.as_bytes()), Ok(()));
    }

    #[test]
    fn any_bytes_as_a_stream_address_obey_the_host_policy(data in proptest::collection::vec(any::<u8>(), 0..200)) {
        prop_assert_eq!(stream_uri(&data), Ok(()));
    }

    #[test]
    fn a_stream_address_that_looks_like_an_address_obeys_the_host_policy(
        host in "(10\\.0\\.0\\.9|127\\.0\\.0\\.1|169\\.254\\.169\\.254|\\[::1\\]|\\[::ffff:10\\.0\\.0\\.9\\]|camera\\.example|encoder\\.lan|[a-z0-9.:@-]{0,20})",
        tail in "(:[0-9]{1,5})?(/[ -~]{0,30})?",
    ) {
        prop_assert_eq!(stream_uri(format!("{host}{tail}").as_bytes()), Ok(()));
    }
}
