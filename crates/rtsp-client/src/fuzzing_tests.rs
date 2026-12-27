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

/// Attribute lines of a speaker's SDP, as a generator draws them.
fn sdp_line() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("m=audio 0 RTP/AVP 0 8 96\r\n".to_owned()),
        Just("m=audio 0 RTP/AVP 97\r\n".to_owned()),
        Just("m=video 0 RTP/AVP 96\r\n".to_owned()),
        Just("a=sendonly\r\n".to_owned()),
        Just("a=recvonly\r\n".to_owned()),
        Just("a=control:trackID=2\r\n".to_owned()),
        Just("a=rtpmap:0 PCMU/8000\r\n".to_owned()),
        Just("a=rtpmap:96 opus/48000/2\r\n".to_owned()),
        Just("a=rtpmap:97 G726-32/8000\r\n".to_owned()),
        Just("a=rtpmap:97 mpeg4-generic/16000/1\r\n".to_owned()),
        Just("a=fmtp:97 streamtype=5;mode=AAC-hbr;config=1408\r\n".to_owned()),
        Just("a=rtpmap:96 PCMA/8000/200\r\n".to_owned()),
        Just("a=rtpmap:96 PCMA/0\r\n".to_owned()),
        Just("a=rtpmap:96 PCMA/4294967295\r\n".to_owned()),
        "a=fmtp:97 [ -~]{0,600}\r\n",
        "a=[a-z]{1,8}:[ -~]{0,40}\r\n",
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, ..ProptestConfig::default() })]

    #[test]
    fn any_bytes_are_a_descriptions_speaker_lines_or_a_refusal(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(talk_sdp(&data), Ok(()));
    }

    #[test]
    fn attribute_lines_after_a_valid_audio_line_are_read_within_the_bounds(
        lines in proptest::collection::vec(sdp_line(), 0..24),
    ) {
        let mut data = vec![1u8];
        data.extend(lines.concat().into_bytes());
        prop_assert_eq!(talk_sdp(&data), Ok(()));
    }
}

#[test]
fn a_camera_with_many_speaker_lines_is_read_up_to_the_cap() {
    let mut body = vec![0u8];
    body.extend_from_slice(b"v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n");
    for index in 0..40 {
        body.extend_from_slice(
            format!("m=audio 0 RTP/AVP 8\r\na=rtpmap:8 PCMA/8000\r\na=control:trackID={index}\r\na=sendonly\r\n")
                .as_bytes(),
        );
    }
    assert_eq!(talk_sdp(&body), Ok(()));
    let lines = describe_lines(&body[1..]).unwrap();
    assert_eq!(lines.len(), crate::talk::MAX_LINES, "forty lines are cut to the cap");
}
