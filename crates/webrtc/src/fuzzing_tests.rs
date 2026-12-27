//! The fuzz targets' harnesses on stable, under proptest: random bytes, and
//! inputs close enough to valid ones to reach past the first check.

use proptest::prelude::*;

use super::*;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000`.
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// A STUN header (any class and method of the TURN set) and attributes of
/// the kinds this client reads, with lengths that may lie.
fn stunlike() -> impl Strategy<Value = Vec<u8>> {
    let kinds = prop::sample::select(vec![
        attr::XOR_MAPPED_ADDRESS,
        attr::XOR_RELAYED_ADDRESS,
        attr::XOR_PEER_ADDRESS,
        attr::LIFETIME,
        attr::DATA,
        attr::CHANNEL_NUMBER,
        attr::ERROR_CODE,
        attr::REALM,
        attr::NONCE,
        attr::MESSAGE_INTEGRITY,
        attr::FINGERPRINT,
        0x7777,
    ]);
    let attribute = (kinds, prop::collection::vec(any::<u8>(), 0..40), prop::option::of(any::<u16>()));
    (
        prop::sample::select(vec![0x0001u16, 0x0101, 0x0103, 0x0113, 0x0104, 0x0108, 0x0109, 0x0017, 0x0119]),
        any::<[u8; 12]>(),
        prop::collection::vec(attribute, 0..12),
        any::<bool>(),
    )
        .prop_map(|(kind, id, attrs, lie)| {
            let mut out = kind.to_be_bytes().to_vec();
            out.extend_from_slice(&[0, 0, 0x21, 0x12, 0xA4, 0x42]);
            out.extend_from_slice(&id);
            for (t, value, length) in attrs {
                out.extend_from_slice(&t.to_be_bytes());
                let declared = length.filter(|_| lie).unwrap_or(value.len() as u16);
                out.extend_from_slice(&declared.to_be_bytes());
                out.extend_from_slice(&value);
                out.resize(out.len().div_ceil(4) * 4, 0);
            }
            let length = (out.len() - 20) as u16;
            out[2..4].copy_from_slice(&length.to_be_bytes());
            out
        })
}

/// A page's packets as [`mic_rtp`] reads them: a codec byte, a spacing of
/// 20 ms mostly, a step of one packet's ticks mostly, a payload that is an
/// Opus or G.711 packet.
fn packets() -> impl Strategy<Value = Vec<u8>> {
    let packet = (
        0u8..3,
        prop_oneof![Just(5u8), Just(5), 0..=255u8],
        prop_oneof![Just(160u16), Just(960), any::<u16>()],
        0u8..16,
        1u16..400,
    )
        .prop_map(|(codec, spacing, step, rebase, len)| {
            let mut out = vec![codec, spacing];
            out.extend_from_slice(&step.to_le_bytes());
            out.push(rebase);
            out.extend_from_slice(&len.to_le_bytes());
            out.extend((0..len).map(|n| if n == 0 { 0xf8 } else { 0xd5 }));
            out
        });
    prop::collection::vec(packet, 1..60).prop_map(|packets| {
        let mut out = vec![7];
        out.extend(packets.concat());
        out
    })
}

/// An offer with sending lines of every kind and direction in any order.
fn sending_offer() -> impl Strategy<Value = String> {
    use crate::mic_offer::tests::{CHROME_AUDIO, H264, offer, section};
    let line = (
        prop::sample::select(vec!["audio", "video"]),
        prop::sample::select(vec!["sendonly", "recvonly", "sendrecv", "inactive"]),
    );
    prop::collection::vec(line, 1..6).prop_map(|lines| {
        let sections: Vec<String> = lines
            .iter()
            .enumerate()
            .map(|(n, (kind, direction))| {
                let codecs: &[&str] = if *kind == "audio" { &CHROME_AUDIO } else { &H264 };
                section(kind, &n.to_string(), direction, codecs)
            })
            .collect();
        offer(&sections)
    })
}

/// A harness script of steps (see [`turn_datagrams`]) whose datagrams are
/// STUN-like.
fn script() -> impl Strategy<Value = Vec<u8>> {
    let step = prop_oneof![
        (0u8..2, stunlike()).prop_map(|(mode, datagram)| {
            let len = datagram.len().min(1023);
            let mut step = vec![mode, (len / 4) as u8, (len % 4) as u8];
            step.extend_from_slice(&datagram[..len]);
            step
        }),
        prop::collection::vec(any::<u8>(), 1..8).prop_map(|mut rest| {
            rest.insert(0, 2);
            rest
        }),
        (any::<u8>(), any::<u8>()).prop_map(|(a, b)| vec![3, a, b]),
        any::<u8>().prop_map(|t| vec![4, t]),
    ];
    (any::<u8>(), prop::collection::vec(step, 0..24)).prop_map(|(first, steps)| {
        let mut out = vec![first];
        steps.into_iter().for_each(|s| out.extend(s));
        out
    })
}

/// A TURN stream: a mode byte and messages back to back, STUN-like ones and
/// padded ChannelData, the last one possibly cut short or followed by junk.
fn stream() -> impl Strategy<Value = Vec<u8>> {
    let channel = (0x4000u16..0x5000, prop::collection::vec(any::<u8>(), 0..70)).prop_map(|(number, data)| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        out.extend_from_slice(&data);
        out.resize(out.len().div_ceil(4) * 4, 0);
        out
    });
    // Longer than the framer holds: read past once the server has spoken.
    let long = (0x4000u16..0x5000, 16_381usize..20_000).prop_map(|(number, size)| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend_from_slice(&(size as u16).to_be_bytes());
        out.resize((4 + size).div_ceil(4) * 4, 0);
        out
    });
    let message = prop_oneof![8 => stunlike(), 8 => channel, 1 => long];
    (any::<u8>(), prop::collection::vec(message, 0..8), prop::collection::vec(any::<u8>(), 0..8), 0usize..40).prop_map(
        |(mode, messages, junk, cut)| {
            let mut out = vec![mode];
            messages.into_iter().for_each(|m| out.extend(m));
            out.truncate(out.len().saturating_sub(cut % 3 * 5));
            out.extend(junk.into_iter().take(cut % 4));
            out
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_through_the_stun_parser(data in prop::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(stun_datagram(&data), Ok(()));
    }

    #[test]
    fn stunlike_datagrams_through_the_parser(data in stunlike()) {
        prop_assert_eq!(stun_datagram(&data), Ok(()));
    }

    #[test]
    fn any_script_through_an_allocation(data in prop::collection::vec(any::<u8>(), 0..800)) {
        prop_assert_eq!(turn_datagrams(&data), Ok(()));
    }

    #[test]
    fn stunlike_scripts_through_an_allocation(data in script()) {
        prop_assert_eq!(turn_datagrams(&data), Ok(()));
    }

    #[test]
    fn any_bytes_as_a_turn_stream(data in prop::collection::vec(any::<u8>(), 0..3000)) {
        prop_assert_eq!(turn_stream(&data), Ok(()));
    }

    #[test]
    fn turn_messages_back_to_back_as_a_stream(data in stream()) {
        prop_assert_eq!(turn_stream(&data), Ok(()));
    }

    #[test]
    fn ice_urls_print_as_they_parse(text in "(stun|turn|turns|TURN):(\\[[0-9a-f:]{2,12}\\]|[a-z0-9.-]{1,20}|[0-9.]{7,15})(:[0-9]{1,6})?(\\?transport=(udp|tcp|x))?") {
        prop_assert_eq!(ice_url(text.as_bytes()), Ok(()));
    }

    #[test]
    fn any_text_as_a_trickle_fragment(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(sdp_fragment(&data), Ok(()));
    }

    #[test]
    fn fragments_close_to_a_browsers(text in "(a=ice-ufrag:[a-zA-Z0-9+/]{0,8}\\r?\\n|a=ice-pwd:[a-z0-9]{0,24}\\n|m=audio 9 RTP/AVP 0\\n|a=mid:[0-9]\\n|a=end-of-candidates\\n|a=candidate:[0-9] 1 (udp|tcp) [0-9]{1,10} ([0-9]{1,3}\\.){3}[0-9]{1,3} [0-9]{1,5} typ (host|srflx|relay|x)( raddr [0-9.]{3,15} rport [0-9]{1,5})?\\n|a=candidate:[ -~]{0,30}\\n){0,40}") {
        prop_assert_eq!(sdp_fragment(text.as_bytes()), Ok(()));
    }

    #[test]
    fn any_packets_keep_the_microphones_bounds(data in prop::collection::vec(any::<u8>(), 0..6000)) {
        prop_assert_eq!(mic_rtp(&data), Ok(()));
    }

    #[test]
    fn packets_close_to_a_browsers(data in packets()) {
        prop_assert_eq!(mic_rtp(&data), Ok(()));
    }

    #[test]
    fn any_text_as_a_whep_offer(data in prop::collection::vec(any::<u8>(), 0..1500)) {
        prop_assert_eq!(whep_offer(&data), Ok(()));
    }

    #[test]
    fn offers_with_sending_lines_keep_the_refusals_invariants(text in sending_offer()) {
        prop_assert_eq!(whep_offer(text.as_bytes()), Ok(()));
    }

    #[test]
    fn any_text_as_a_candidate(data in prop::collection::vec(any::<u8>(), 0..80)) {
        prop_assert_eq!(candidate_text(&data), Ok(()));
    }

    #[test]
    fn candidate_shapes_are_classified(text in "([0-9.]{1,15}|\\[[0-9a-f:]{2,12}\\]|[a-z0-9._-]{1,30}|stun)(:[0-9]{1,6})?") {
        prop_assert_eq!(candidate_text(text.as_bytes()), Ok(()));
    }

    #[test]
    fn any_text_as_an_ice_url(data in prop::collection::vec(any::<u8>(), 0..80)) {
        prop_assert_eq!(ice_url(&data), Ok(()));
    }
}

proptest! {
    // Each case is a DTLS handshake between two sessions, so far fewer than
    // the default 256 (the fuzz target runs the millions).
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn any_script_keeps_a_pulled_sessions_steps_bounded(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(pull_datagrams(&data), Ok(()));
    }
}

/// Candidate lines of every shape against a signalling address of every class.
fn candidate_lines() -> impl Strategy<Value = String> {
    let address = prop_oneof![
        Just("127.0.0.1".to_owned()),
        Just("::1".to_owned()),
        Just("::ffff:127.0.0.1".to_owned()),
        Just("169.254.169.254".to_owned()),
        Just("fe80::1".to_owned()),
        Just("0.0.0.0".to_owned()),
        Just("224.0.0.251".to_owned()),
        Just("abc.local".to_owned()),
        "(10|172|192|100|93)\\.[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}",
        "[0-9a-f:]{2,20}",
    ];
    let signalling = prop_oneof![
        Just(String::new()),
        Just("127.0.0.1".to_owned()),
        Just("192.168.1.9".to_owned()),
        Just("93.184.216.34".to_owned()),
        Just("fd00::1".to_owned())
    ];
    (
        signalling,
        address,
        0u32..70000,
        prop::sample::select(vec!["host", "srflx", "relay", "prflx"]),
        prop::sample::select(vec!["UDP", "TCP", "udp"]),
    )
        .prop_map(|(signalling, address, port, kind, transport)| {
            format!("{signalling}\0candidate:1 1 {transport} 2130706431 {address} {port} typ {kind}")
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn any_bytes_keep_the_candidate_admission_invariants(data in prop::collection::vec(any::<u8>(), 0..160)) {
        prop_assert_eq!(ice_candidate_line(&data), Ok(()));
    }

    #[test]
    fn candidate_lines_near_real_ones_keep_the_admission_invariants(text in candidate_lines()) {
        prop_assert_eq!(ice_candidate_line(text.as_bytes()), Ok(()));
    }
}

/// Every seed of `fuzz/seeds/<target>/` through its harness.
#[test]
fn fuzz_seeds_replay() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    type Harness = fn(&[u8]) -> Result<(), String>;
    let harnesses: [(&str, Harness); 10] = [
        ("candidate_text", candidate_text),
        ("turn_datagrams", turn_datagrams),
        ("turn_stream", turn_stream),
        ("ice_url", ice_url),
        ("sdp_fragment", sdp_fragment),
        ("answer_streams", answer_streams),
        ("whep_offer", whep_offer),
        ("mic_rtp", mic_rtp),
        ("pull_datagrams", pull_datagrams),
        ("ice_candidate_line", ice_candidate_line),
    ];
    let mut replayed = 0;
    for (target, harness) in harnesses {
        for entry in std::fs::read_dir(seeds.join(target)).unwrap() {
            let path = entry.unwrap().path();
            let data = std::fs::read(&path).unwrap();
            assert_eq!(harness(&data), Ok(()), "{}", path.display());
            replayed += 1;
        }
    }
    assert!(replayed >= 8, "only {replayed} seeds found under {}", seeds.display());
}

/// The relaying seed reaches the relay: its Data indication is delivered.
#[test]
fn the_data_seed_is_relayed() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    let seed = std::fs::read(seeds.join("turn_datagrams/data_indication")).unwrap();
    let mut allocation = allocation(Instant::now(), true, false);
    let datagram = &seed[4..];
    assert!(matches!(allocation.handle(Instant::now(), datagram), Incoming::Relayed { data: b"hello", .. }));
}
